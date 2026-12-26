//! Runs `darktable-cli` without any chance of touching the user's darktable setup or photos.
//!
//! Every render:
//! 1. records size, modification time and SHA-256 of every file in the real config directory,
//! 2. copies that directory to a temporary scratch directory,
//! 3. runs `darktable-cli` with `--configdir <scratch> --library :memory:` and sidecar writing off,
//! 4. records the real config again and fails if anything differs,
//! 5. checks that the input RAW and XMP are unchanged and no file appeared next to them.
//!
//! This is the only place in the project allowed to start darktable.

use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

use anyhow::{Context, Result, bail, ensure};
use pe_core::places;
use sha2::{Digest, Sha256};

/// SHA-256 of a file as lowercase hex.
pub fn sha256_file(path: &Path) -> Result<String> {
    let mut file =
        fs::File::open(path).with_context(|| format!("cannot open {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct FileState {
    len: u64,
    modified: SystemTime,
    sha256: String,
}

/// The exact state of every file under a directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirSnapshot {
    files: BTreeMap<PathBuf, FileState>,
}

impl DirSnapshot {
    /// Records every file under `dir`, recursively. Paths are stored relative to `dir`.
    pub fn take(dir: &Path) -> Result<Self> {
        let mut files = BTreeMap::new();
        let mut pending = vec![dir.to_path_buf()];
        while let Some(current) = pending.pop() {
            for entry in fs::read_dir(&current)
                .with_context(|| format!("cannot read directory {}", current.display()))?
            {
                let path = entry?.path();
                let meta = fs::metadata(&path)?;
                if meta.is_dir() {
                    pending.push(path);
                } else {
                    let state = FileState {
                        len: meta.len(),
                        modified: meta.modified()?,
                        sha256: sha256_file(&path)?,
                    };
                    files.insert(path.strip_prefix(dir)?.to_path_buf(), state);
                }
            }
        }
        Ok(Self { files })
    }

    /// Number of files recorded.
    pub fn len(&self) -> usize {
        self.files.len()
    }

    /// True if no files were recorded.
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// Human-readable list of differences from `self` (before) to `after`. Empty if identical.
    pub fn differences(&self, after: &Self) -> Vec<String> {
        let mut out = Vec::new();
        for (path, before) in &self.files {
            match after.files.get(path) {
                None => out.push(format!("deleted: {}", path.display())),
                Some(now) if now.sha256 != before.sha256 || now.len != before.len => {
                    out.push(format!("content changed: {}", path.display()));
                }
                Some(now) if now.modified != before.modified => {
                    out.push(format!("timestamp changed: {}", path.display()));
                }
                Some(_) => {}
            }
        }
        for path in after.files.keys() {
            if !self.files.contains_key(path) {
                out.push(format!("created: {}", path.display()));
            }
        }
        out
    }
}

/// Files in the darktable config directory that a render does not need: darktable's own database
/// backups and snapshots, the photo library (replaced by `--library :memory:`) and lock files.
fn skip_in_scratch_copy(name: &str) -> bool {
    name.contains("-snp-")
        || name.contains("-pre-")
        || name.starts_with("library.db")
        || name.ends_with(".lock")
}

/// Copies a darktable config directory into `scratch`, leaving out what a render does not need.
pub fn copy_config(real: &Path, scratch: &Path) -> Result<()> {
    fs::create_dir_all(scratch)?;
    for entry in fs::read_dir(real).with_context(|| format!("cannot read {}", real.display()))? {
        let entry = entry?;
        let name = entry.file_name();
        let source = entry.path();
        let target = scratch.join(&name);
        if fs::metadata(&source)?.is_dir() {
            copy_config(&source, &target)?;
        } else if !skip_in_scratch_copy(&name.to_string_lossy()) {
            fs::copy(&source, &target)
                .with_context(|| format!("cannot copy {}", source.display()))?;
        }
    }
    Ok(())
}

/// One darktable render.
#[derive(Clone, Debug)]
pub struct RenderRequest {
    /// The RAW file. Never written to.
    pub raw: PathBuf,
    /// Optional XMP sidecar with the edit history to apply.
    pub xmp: Option<PathBuf>,
    /// Optional style name, looked up in the (scratch copy of the) darktable style database.
    pub style: Option<String>,
    /// Output file. Must not exist yet. The extension selects the format.
    pub output: PathBuf,
    /// Longest edge in pixels, or `None` for full size.
    pub max_edge: Option<u32>,
    /// Whether darktable processes the whole photo and shrinks it last (`--hq`). `false` shrinks first:
    /// much faster, for measuring trial edits, not for pictures to look at.
    pub full_quality: bool,
    /// JPEG quality, 1 to 100.
    pub jpeg_quality: u8,
    /// Output color profile by darktable name, for example `LIN_REC2020`. `None` keeps
    /// darktable's default (sRGB).
    pub icc_type: Option<String>,
    /// Whether the user's auto-applied presets take part. Must be `true` when a style is used:
    /// without them darktable does not load its style database.
    pub apply_custom_presets: bool,
    /// Extra `--conf key=value` settings for this run only.
    pub extra_conf: Vec<(String, String)>,
}

impl RenderRequest {
    /// A full-size sRGB render with the user's presets, JPEG quality 95.
    pub fn new(raw: impl Into<PathBuf>, output: impl Into<PathBuf>) -> Self {
        Self {
            raw: raw.into(),
            xmp: None,
            style: None,
            output: output.into(),
            max_edge: None,
            full_quality: true,
            jpeg_quality: 95,
            icc_type: None,
            apply_custom_presets: true,
            extra_conf: Vec::new(),
        }
    }
}

/// What a guarded render verified.
#[derive(Clone, Debug)]
pub struct RenderReport {
    /// Number of files in the real config directory that were checked before and after.
    pub config_files_checked: usize,
    /// Text darktable-cli printed.
    pub log: String,
}

/// Guarded access to `darktable-cli`.
#[derive(Clone, Debug)]
pub struct Darktable {
    cli: PathBuf,
    real_config: PathBuf,
    /// Where the scratch copies of the config are made; the system temp folder if `None`.
    scratch_root: Option<PathBuf>,
    /// The owner has darktable open: it writes sidecars next to the photos by itself.
    beside_darktable: bool,
}

/// The real config while the owner has darktable open ([`Darktable::beside_open_darktable`]).
pub struct OpenConfig {
    real: PathBuf,
    before: DirSnapshot,
}

/// Files darktable itself saves in its config folder while it is open; `user.css` and the shortcuts
/// from its preferences.
fn darktable_saves(name: &str) -> bool {
    [
        "darktablerc",
        "data.db",
        "library.db",
        "user.css",
        "shortcutsrc",
    ]
    .iter()
    .any(|own| name.starts_with(own))
}

impl OpenConfig {
    /// Fails if anything in the real config changed except the files darktable itself saves.
    pub fn verify(&self) -> Result<()> {
        let mut changes = self.before.differences(&DirSnapshot::take(&self.real)?);
        changes.retain(|c| !c.split_once(": ").is_some_and(|(_, f)| darktable_saves(f)));
        ensure!(
            changes.is_empty(),
            "the real darktable config changed during the run:\n  {}",
            changes.join("\n  ")
        );
        Ok(())
    }
}

impl Darktable {
    /// Uses the installed `darktable-cli` and darktable's config folder ([`pe_core::places`]).
    pub fn from_environment() -> Result<Self> {
        let config = places::darktable_config_dir()
            .context("cannot tell where darktable's config folder is")?;
        Self::new(places::darktable_cli(), config)
    }

    /// Uses an explicit executable and config directory.
    pub fn new(cli: impl Into<PathBuf>, real_config: impl Into<PathBuf>) -> Result<Self> {
        let real_config = real_config.into();
        ensure!(
            real_config.is_dir(),
            "darktable config directory not found: {}",
            real_config.display()
        );
        Ok(Self {
            cli: cli.into(),
            real_config,
            scratch_root: None,
            beside_darktable: false,
        })
    }

    /// Makes the scratch copies of the config inside `dir` (for dtpilot: the output folder's work
    /// area) instead of the system temp folder. Each copy is deleted after its render.
    pub fn with_scratch_root(mut self, dir: impl Into<PathBuf>) -> Self {
        self.scratch_root = Some(dir.into());
        self
    }

    /// For a run while the owner has darktable open (the button in darktable), which saves its own
    /// config meanwhile: copies the real config into `frozen` once and works from that copy, so no
    /// render reads or guards files that darktable is changing. Check the real config with
    /// [`OpenConfig::verify`] at the end.
    pub fn beside_open_darktable(mut self, frozen: &Path) -> Result<(Self, OpenConfig)> {
        let open = OpenConfig {
            before: DirSnapshot::take(&self.real_config)?,
            real: self.real_config,
        };
        copy_config(&open.real, frozen)?;
        self.real_config = frozen.to_path_buf();
        self.beside_darktable = true;
        Ok((self, open))
    }

    /// The installed darktable's version, from `darktable-cli --version`, e.g. "5.6.2".
    pub fn version(&self) -> Result<String> {
        let output = Command::new(&self.cli)
            .arg("--version")
            .output()
            .with_context(|| format!("cannot start {}", self.cli.display()))?;
        let text = String::from_utf8_lossy(&output.stdout);
        text.split_whitespace()
            .find(|word| {
                word.chars().next().is_some_and(|c| c.is_ascii_digit()) && word.contains('.')
            })
            .map(|word| {
                word.trim_end_matches(|c: char| !c.is_ascii_digit())
                    .to_owned()
            })
            .with_context(|| format!("cannot read darktable's version from: {text}"))
    }

    /// Renders one image and proves afterwards that nothing of the user's was modified.
    pub fn render(&self, request: &RenderRequest) -> Result<RenderReport> {
        self.render_with(request, None)
    }

    /// darktable's own sidecar for a freshly imported photo: the history darktable writes at import
    /// (its per-photo defaults and the user's auto-applied presets), as XMP text.
    ///
    /// The RAW is copied into `work` (which must not be the RAW's folder) and darktable-cli imports
    /// the copy with sidecar writing on, so the only sidecar darktable writes is the copy's. The copy,
    /// its sidecar and the small render are deleted afterwards; the original is checked unchanged.
    pub fn import_sidecar(&self, raw: &Path, work: &Path) -> Result<String> {
        let original_hash = sha256_file(raw)?;
        let name = raw.file_name().context("RAW path has no file name")?;
        fs::create_dir_all(work)?;
        let work = places::resolve(work)?;
        ensure!(
            raw.parent()
                .and_then(|p| places::resolve(p).ok())
                .as_deref()
                != Some(&work),
            "the work folder must not be the RAW's folder"
        );
        let copies = work.join("import-copy");
        let renders = work.join("import-render");
        for dir in [&copies, &renders] {
            if dir.exists() {
                fs::remove_dir_all(dir)?;
            }
            fs::create_dir(dir)?;
        }
        let copy = copies.join(name);
        fs::copy(raw, &copy).with_context(|| format!("cannot copy {}", raw.display()))?;
        let sidecar = copies.join(format!("{}.xmp", name.to_string_lossy()));

        let mut request = RenderRequest::new(&copy, renders.join("import.jpg"));
        request.max_edge = Some(64);
        let result = self.render_with(&request, Some(&sidecar)).and_then(|_| {
            fs::read_to_string(&sidecar).with_context(|| {
                format!(
                    "darktable wrote no sidecar for the imported copy ({})",
                    sidecar.display()
                )
            })
        });
        fs::remove_dir_all(&copies).ok();
        fs::remove_dir_all(&renders).ok();
        ensure!(
            sha256_file(raw)? == original_hash,
            "the original RAW changed: {}",
            raw.display()
        );
        result
    }

    /// [`Darktable::render`]; with `import_sidecar`, darktable may write exactly that sidecar next to
    /// the (copied) RAW, and nothing else.
    fn render_with(
        &self,
        request: &RenderRequest,
        import_sidecar: Option<&Path>,
    ) -> Result<RenderReport> {
        ensure!(
            request.raw.is_file(),
            "RAW not found: {}",
            request.raw.display()
        );
        ensure!(
            !request.output.exists(),
            "output already exists (darktable would write a renamed file instead): {}",
            request.output.display()
        );
        ensure!(
            request.style.is_none() || request.apply_custom_presets,
            "a style needs apply_custom_presets: darktable does not load its style database without it"
        );
        if request.style.is_some() {
            ensure!(
                request.xmp.is_none(),
                "give either a style or an XMP, not both"
            );
        }
        let raw_dir = request
            .raw
            .parent()
            .context("RAW path has no parent directory")?;
        ensure!(
            request.output.parent() != Some(raw_dir),
            "output must not be written into the RAW's directory"
        );

        let config_before = DirSnapshot::take(&self.real_config)?;
        let inputs_before = InputState::take(request, raw_dir)?;

        let scratch = match &self.scratch_root {
            Some(root) => {
                fs::create_dir_all(root)?;
                tempfile::Builder::new()
                    .prefix("darktable-config-")
                    .tempdir_in(root)
            }
            None => tempfile::tempdir(),
        }
        .context("cannot create scratch directory")?;
        let scratch_config = scratch.path().join("config");
        copy_config(&self.real_config, &scratch_config)?;

        let mut command = Command::new(&self.cli);
        command.arg(&request.raw);
        if let Some(xmp) = &request.xmp {
            ensure!(xmp.is_file(), "XMP not found: {}", xmp.display());
            command.arg(xmp);
        }
        command.arg(&request.output);
        if let Some(edge) = request.max_edge {
            command.args(["--width", &edge.to_string(), "--height", &edge.to_string()]);
        }
        command.args([
            "--hq",
            if request.full_quality {
                "true"
            } else {
                "false"
            },
        ]);
        if let Some(style) = &request.style {
            command.args(["--style", style]);
        }
        if let Some(icc) = &request.icc_type {
            command.args(["--icc-type", icc]);
        }
        if !request.apply_custom_presets {
            // Keeps darktable from loading data.db, so it is refused above together with a style.
            command.args(["--apply-custom-presets", "false"]);
        }
        command.args(["--core", "--library", ":memory:", "--configdir"]);
        command.arg(&scratch_config);
        command.args([
            "--conf",
            &format!(
                "plugins/imageio/format/jpeg/quality={}",
                request.jpeg_quality
            ),
            "--conf",
            if import_sidecar.is_some() {
                "write_sidecar_files=on import"
            } else {
                "write_sidecar_files=never"
            },
        ]);
        for (key, value) in &request.extra_conf {
            ensure!(
                key != "write_sidecar_files",
                "write_sidecar_files is set by the runner"
            );
            command.args(["--conf", &format!("{key}={value}")]);
        }

        let output = command
            .output()
            .with_context(|| format!("cannot start {}", self.cli.display()))?;
        let log = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );

        // Check the user's files before looking at whether the render worked: a violation here
        // matters more than a failed render.
        let config_changes = config_before.differences(&DirSnapshot::take(&self.real_config)?);
        if !config_changes.is_empty() {
            bail!(
                "the real darktable config changed during the render:\n  {}",
                config_changes.join("\n  ")
            );
        }
        let mut input_changes = inputs_before.differences(&InputState::take(request, raw_dir)?);
        if self.beside_darktable {
            input_changes.retain(|change| {
                change.starts_with("content changed: ") || !change.ends_with(".xmp")
            });
        }
        if let Some(sidecar) = import_sidecar {
            let allowed = format!("created: {}", sidecar.display());
            input_changes.retain(|change| *change != allowed);
        }
        if !input_changes.is_empty() {
            bail!(
                "input files changed during the render:\n  {}",
                input_changes.join("\n  ")
            );
        }

        ensure!(
            output.status.success(),
            "darktable-cli failed ({}):\n{log}",
            output.status
        );
        ensure!(
            request.output.is_file(),
            "darktable-cli reported success but wrote no file at {}:\n{log}",
            request.output.display()
        );
        Ok(RenderReport {
            config_files_checked: config_before.len(),
            log,
        })
    }
}

/// State of the render inputs: content hashes of the RAW and XMP, and the names of all files in
/// the RAW's directory (so a sidecar written next to it would be noticed).
#[derive(PartialEq, Eq)]
struct InputState {
    hashes: BTreeMap<PathBuf, String>,
    siblings: Vec<PathBuf>,
}

impl InputState {
    fn take(request: &RenderRequest, raw_dir: &Path) -> Result<Self> {
        let mut hashes = BTreeMap::new();
        hashes.insert(request.raw.clone(), sha256_file(&request.raw)?);
        if let Some(xmp) = &request.xmp {
            hashes.insert(xmp.clone(), sha256_file(xmp)?);
        }
        let mut siblings: Vec<PathBuf> = fs::read_dir(raw_dir)?
            .map(|e| e.map(|e| e.path()))
            .collect::<std::io::Result<_>>()?;
        siblings.sort();
        Ok(Self { hashes, siblings })
    }

    fn differences(&self, after: &Self) -> Vec<String> {
        let mut out = Vec::new();
        for (path, hash) in &self.hashes {
            if after.hashes.get(path) != Some(hash) {
                out.push(format!("content changed: {}", path.display()));
            }
        }
        for path in &after.siblings {
            if !self.siblings.contains(path) {
                out.push(format!("created: {}", path.display()));
            }
        }
        for path in &self.siblings {
            if !after.siblings.contains(path) {
                out.push(format!("deleted: {}", path.display()));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    #[test]
    fn sha256_matches_a_known_digest() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("abc");
        write(&file, "abc");
        assert_eq!(
            sha256_file(&file).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn snapshot_reports_every_kind_of_change() {
        let dir = tempfile::tempdir().unwrap();
        write(&dir.path().join("darktablerc"), "a=1");
        write(&dir.path().join("data.db"), "database");
        write(&dir.path().join("styles/one.dtstyle"), "style");
        let before = DirSnapshot::take(dir.path()).unwrap();
        assert_eq!(before.len(), 3);
        assert!(
            before
                .differences(&DirSnapshot::take(dir.path()).unwrap())
                .is_empty()
        );

        write(&dir.path().join("darktablerc"), "a=2");
        fs::remove_file(dir.path().join("data.db")).unwrap();
        write(&dir.path().join("styles/two.dtstyle"), "new");
        let changes = before.differences(&DirSnapshot::take(dir.path()).unwrap());
        assert_eq!(
            changes,
            [
                "content changed: darktablerc",
                "deleted: data.db",
                &format!(
                    "created: {}",
                    Path::new("styles").join("two.dtstyle").display()
                )
            ]
        );
    }

    #[test]
    fn snapshot_notices_a_rewrite_with_identical_content() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("darktablerc");
        write(&file, "same");
        let before = DirSnapshot::take(dir.path()).unwrap();
        let later = SystemTime::now() + std::time::Duration::from_secs(60);
        fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(later)
            .unwrap();
        let changes = before.differences(&DirSnapshot::take(dir.path()).unwrap());
        assert_eq!(changes, ["timestamp changed: darktablerc"]);
    }

    #[test]
    fn beside_an_open_darktable_only_its_own_saves_may_change() {
        let real = tempfile::tempdir().unwrap();
        for name in ["darktablerc", "data.db", "library.db", "styles/a.dtstyle"] {
            write(&real.path().join(name), "1");
        }
        let work = tempfile::tempdir().unwrap();
        let frozen = work.path().join("config");
        let (darktable, open) = Darktable::new("darktable-cli", real.path())
            .unwrap()
            .beside_open_darktable(&frozen)
            .unwrap();
        assert_eq!(darktable.real_config, frozen);
        assert!(frozen.join("styles/a.dtstyle").is_file());
        assert!(!frozen.join("library.db").exists());
        for name in [
            "darktablerc",
            "data.db",
            "library.db",
            "library.db-wal",
            "user.css",
            "shortcutsrc",
        ] {
            write(&real.path().join(name), "2");
        }
        open.verify().unwrap();
        write(&real.path().join("styles/a.dtstyle"), "2");
        assert!(open.verify().is_err());
    }

    #[test]
    fn scratch_copy_leaves_out_backups_library_and_locks() {
        let real = tempfile::tempdir().unwrap();
        for name in [
            "darktablerc",
            "data.db",
            "data.db-snp-20261211130738",
            "data.db-pre-5.6.2",
            "library.db",
            "library.db-snp-20261211130738",
            "data.db.lock",
            "Luts/Amber-Night.cube",
            "styles/a.dtstyle",
        ] {
            write(&real.path().join(name), name);
        }
        let scratch = tempfile::tempdir().unwrap();
        copy_config(real.path(), scratch.path()).unwrap();
        let copied = DirSnapshot::take(scratch.path()).unwrap();
        let names: Vec<String> = copied
            .files
            .keys()
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .collect();
        assert_eq!(
            names,
            [
                "Luts/Amber-Night.cube",
                "darktablerc",
                "data.db",
                "styles/a.dtstyle"
            ]
        );
    }

    /// Writes an executable shell script standing in for darktable-cli.
    #[cfg(unix)]
    fn fake_cli(dir: &Path, body: &str) -> PathBuf {
        let path = dir.join("fake-darktable-cli");
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[cfg(unix)]
    struct Fixture {
        _root: tempfile::TempDir,
        config: PathBuf,
        request: RenderRequest,
        bin: PathBuf,
    }

    #[cfg(unix)]
    fn fixture() -> Fixture {
        let root = tempfile::tempdir().unwrap();
        let config = root.path().join("config");
        write(&config.join("darktablerc"), "a=1");
        write(&config.join("data.db"), "database");
        let raw = root.path().join("photos/IMG.ARW");
        write(&raw, "raw data");
        let bin = root.path().join("bin");
        fs::create_dir_all(&bin).unwrap();
        fs::create_dir_all(root.path().join("out")).unwrap();
        let mut request = RenderRequest::new(raw, root.path().join("out/render.jpg"));
        request.max_edge = Some(2048);
        Fixture {
            _root: root,
            config,
            request,
            bin,
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_fast_render_lets_darktable_shrink_first() {
        let mut f = fixture();
        f.request.full_quality = false;
        let cli = fake_cli(&f.bin, r#"echo "$@" > "$2""#);
        let darktable = Darktable::new(cli, &f.config).unwrap();
        darktable.render(&f.request).unwrap();
        let args = fs::read_to_string(&f.request.output).unwrap();
        assert!(args.contains("--hq false"), "{args}");
    }

    #[cfg(unix)]
    #[test]
    fn render_passes_the_safe_arguments_and_reports_checked_files() {
        let f = fixture();
        // $1 = raw, $2 = output. Record the arguments in the output file.
        let cli = fake_cli(&f.bin, r#"echo "$@" > "$2""#);
        let report = Darktable::new(cli, &f.config)
            .unwrap()
            .render(&f.request)
            .unwrap();
        assert_eq!(report.config_files_checked, 2);

        let args = fs::read_to_string(&f.request.output).unwrap();
        assert!(args.contains("--library :memory:"), "{args}");
        assert!(args.contains("write_sidecar_files=never"), "{args}");
        assert!(args.contains("--width 2048 --height 2048"), "{args}");
        assert!(args.contains("--hq true"), "{args}");
        assert!(args.contains("quality=95"), "{args}");
        assert!(!args.contains("--apply-custom-presets"), "{args}");
        let configdir = args
            .split("--configdir ")
            .nth(1)
            .unwrap()
            .split(' ')
            .next()
            .unwrap();
        assert_ne!(
            Path::new(configdir),
            f.config,
            "must run against the scratch copy"
        );
    }

    #[cfg(unix)]
    #[test]
    fn render_passes_profile_and_extra_settings_and_refuses_style_without_presets() {
        let f = fixture();
        let cli = fake_cli(&f.bin, r#"echo "$@" > "$2""#);
        let dt = Darktable::new(cli, &f.config).unwrap();

        let mut request = f.request.clone();
        request.icc_type = Some("LIN_REC2020".into());
        request.apply_custom_presets = false;
        request.extra_conf = vec![("plugins/darkroom/workflow".into(), "none".into())];
        dt.render(&request).unwrap();
        let args = fs::read_to_string(&request.output).unwrap();
        assert!(args.contains("--icc-type LIN_REC2020"), "{args}");
        assert!(args.contains("--apply-custom-presets false"), "{args}");
        assert!(
            args.contains("--conf plugins/darkroom/workflow=none"),
            "{args}"
        );

        let mut styled = f.request.clone();
        styled.output = f.request.output.with_file_name("styled.jpg");
        styled.style = Some("Chrome It!".into());
        styled.apply_custom_presets = false;
        let error = dt.render(&styled).unwrap_err();
        assert!(format!("{error:#}").contains("style database"), "{error:#}");
    }

    #[cfg(unix)]
    #[test]
    fn render_fails_if_the_real_config_is_modified() {
        let f = fixture();
        let script = format!(
            r#"echo ok > "$2"; echo changed >> "{}""#,
            f.config.join("darktablerc").display()
        );
        let cli = fake_cli(&f.bin, &script);
        let error = Darktable::new(cli, &f.config)
            .unwrap()
            .render(&f.request)
            .unwrap_err();
        let message = format!("{error:#}");
        assert!(
            message.contains("real darktable config changed"),
            "{message}"
        );
        assert!(
            message.contains("content changed: darktablerc"),
            "{message}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn render_fails_if_a_sidecar_appears_next_to_the_raw() {
        let f = fixture();
        let cli = fake_cli(&f.bin, r#"echo ok > "$2"; echo xmp > "$1.xmp""#);
        let error = Darktable::new(cli, &f.config)
            .unwrap()
            .render(&f.request)
            .unwrap_err();
        let message = format!("{error:#}");
        assert!(message.contains("input files changed"), "{message}");
        assert!(message.contains("IMG.ARW.xmp"), "{message}");
    }

    #[cfg(unix)]
    #[test]
    fn render_fails_if_the_raw_is_modified() {
        let f = fixture();
        let cli = fake_cli(&f.bin, r#"echo ok > "$2"; echo more >> "$1""#);
        let error = Darktable::new(cli, &f.config)
            .unwrap()
            .render(&f.request)
            .unwrap_err();
        assert!(
            format!("{error:#}").contains("content changed"),
            "{error:#}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn render_reports_a_failed_or_empty_run() {
        let f = fixture();
        let failing = fake_cli(&f.bin, "echo boom >&2; exit 3");
        let error = Darktable::new(failing, &f.config)
            .unwrap()
            .render(&f.request)
            .unwrap_err();
        assert!(format!("{error:#}").contains("boom"), "{error:#}");

        let silent = fake_cli(&f.bin, "exit 0");
        let error = Darktable::new(silent, &f.config)
            .unwrap()
            .render(&f.request)
            .unwrap_err();
        assert!(format!("{error:#}").contains("wrote no file"), "{error:#}");
    }

    #[cfg(unix)]
    #[test]
    fn render_refuses_an_existing_output_or_output_beside_the_raw() {
        let f = fixture();
        let cli = fake_cli(&f.bin, r#"echo ok > "$2""#);
        let dt = Darktable::new(cli, &f.config).unwrap();

        let mut beside = f.request.clone();
        beside.output = f.request.raw.with_extension("jpg");
        assert!(dt.render(&beside).is_err());

        fs::write(&f.request.output, "already here").unwrap();
        assert!(dt.render(&f.request).is_err());
        assert_eq!(
            fs::read_to_string(&f.request.output).unwrap(),
            "already here"
        );
    }
}
