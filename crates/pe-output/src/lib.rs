//! The only code in dtpilot that writes files.
//!
//! An [`Output`] is opened on the folder given with `--out`. From then on:
//!
//! - **Deliverables** ([`Output::write`]) may only be darktable sidecars (`.xmp`), styles (`.dtstyle`),
//!   LUTs (`.cube`), preview images (`.jpg`, `.jpeg`, `.png`), the report (`.html`) and report data
//!   (`.json`), at a plain relative path inside the folder.
//! - **Working files** (the scratch darktable config, measurement renders and caches) live in the hidden
//!   `.work/` subfolder ([`Output::work_dir`]), and are logged with [`Output::record_work`] after a tool
//!   such as darktable-cli has written them.
//! - A file that already exists is first moved into `backup-<date-time>/`, then replaced.
//! - Every write, backup and removal is appended to `dtpilot-log.jsonl` in the folder.
//! - Paths are checked component by component: no absolute paths, no `..`, and no symbolic link
//!   anywhere between the folder and the file, so nothing can be written outside it.
//! - The folder may not overlap a protected folder (the photos' folders, darktable's config).
//!
//! The single exception, made only on the owner's explicit request (`dtpilot apply --confirm`):
//! [`Output::place_sidecar`] copies a sidecar from the folder next to its photo, keeping a different
//! sidecar already there unless asked to replace it, and then backing it up into the folder first.
//!
//! Around that, [`JobFiles`], [`make_folder`] and [`new_key_file`] write the few files of a run started from darktable's
//! panel: its log and the file for the owner's Hermes key. [`Plan`] installs dtpilot and removes it.
//!
//! [`InputSnapshot`] records the inputs of a run (size, modification time, SHA-256) so the run can prove
//! at its end that none of them changed.

mod inputs;
mod install;
mod job;
mod place;
mod settings;
mod time;

use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

pub use inputs::InputSnapshot;
pub use install::{InstallPlaces, Plan, program_names};
pub use job::{JobFiles, KEY_FILE_NAME, make_folder, new_key_file};
pub use place::{Placement, REPLACED_DIR, sidecar_path_for};
pub use settings::{
    PANEL_AIS, SETTINGS, SETUP_FILE_NAME, read_settings, save_hermes_key, save_settings,
};
pub use time::{iso_utc, stamp_utc};

/// Name of the append-only log in the output folder.
pub const LOG_NAME: &str = "dtpilot-log.jsonl";
/// Name of the working-files subfolder.
pub const WORK_DIR: &str = ".work";
/// Prefix of the dated backup folders.
pub const BACKUP_PREFIX: &str = "backup-";

/// File extensions [`Output::write`] accepts (compared case-insensitively).
pub const DELIVERABLE_EXTENSIONS: [&str; 8] = [
    "xmp", "dtstyle", "cube", "jpg", "jpeg", "png", "html", "json",
];

/// SHA-256 of a file as lowercase hex.
pub fn sha256_file(path: &Path) -> Result<String> {
    let mut file = File::open(path).with_context(|| format!("cannot open {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }
    Ok(hex(&hasher.finalize()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The darktable configuration folder dtpilot must never write into.
pub use pe_core::places::darktable_config_dir;
use pe_core::places::resolve;

/// An output folder opened for writing. See the crate documentation for the rules.
pub struct Output {
    root: PathBuf,
    /// Date and time of this session, used for the backup folder name.
    session: String,
    log: Mutex<File>,
}

impl Output {
    /// Opens (creating if needed) the output folder `root`. Refuses a folder that is, contains or lies
    /// inside one of `protected` (for example the photos' folders) or darktable's config folder.
    pub fn open(root: &Path, protected: &[PathBuf]) -> Result<Self> {
        let mut guarded: Vec<PathBuf> = protected.to_vec();
        guarded.extend(darktable_config_dir());
        Self::open_guarded(root, &guarded)
    }

    /// [`Output::open`] with the complete list of protected folders.
    fn open_guarded(root: &Path, guarded: &[PathBuf]) -> Result<Self> {
        ensure!(
            !root.as_os_str().is_empty(),
            "the output folder must not be empty"
        );
        // Check where the folder would be before creating anything.
        let planned = resolve_planned(root)?;
        for dir in guarded {
            // A protected folder that does not exist cannot be written into either way.
            let Ok(dir) = resolve(dir) else {
                continue;
            };
            ensure!(
                !planned.starts_with(&dir) && !dir.starts_with(&planned),
                "the output folder {} overlaps the protected folder {}; choose a separate folder",
                planned.display(),
                dir.display()
            );
        }
        if let Ok(meta) = fs::symlink_metadata(root) {
            ensure!(
                meta.is_dir() && !meta.file_type().is_symlink(),
                "the output folder {} is not a plain folder (a file or a symbolic link)",
                root.display()
            );
        } else {
            fs::create_dir_all(&planned)
                .with_context(|| format!("cannot create the output folder {}", root.display()))?;
        }
        let root = resolve(root).with_context(|| format!("cannot resolve {}", root.display()))?;
        ensure!(
            root == planned,
            "the output folder {} moved while it was opened",
            root.display()
        );

        let log_path = root.join(LOG_NAME);
        if let Ok(meta) = fs::symlink_metadata(&log_path) {
            ensure!(meta.is_file(), "{} is not a plain file", log_path.display());
        }
        let log = OpenOptions::new()
            .append(true)
            .create(true)
            .open(&log_path)
            .with_context(|| format!("cannot open the log {}", log_path.display()))?;
        let output = Self {
            root,
            session: stamp_utc(SystemTime::now()),
            log: Mutex::new(log),
        };
        output.log_entry(json!({ "action": "open", "path": "." }))?;
        Ok(output)
    }

    /// The output folder, resolved.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The backup folder of this session (created when the first backup is made).
    pub fn backup_dir(&self) -> PathBuf {
        self.root.join(format!("{BACKUP_PREFIX}{}", self.session))
    }

    /// Writes a deliverable at `relative` inside the folder and returns its full path. An existing file
    /// there is moved into the backup folder first.
    pub fn write(&self, relative: impl AsRef<Path>, bytes: &[u8]) -> Result<PathBuf> {
        let relative = relative.as_ref();
        check_deliverable(relative)?;
        let target = self.prepare(relative)?;
        let temporary = target.with_file_name(format!(
            ".{}.dtpilot-partial",
            target.file_name().unwrap_or_default().to_string_lossy()
        ));
        if fs::symlink_metadata(&temporary).is_ok() {
            fs::remove_file(&temporary)
                .with_context(|| format!("cannot remove {}", temporary.display()))?;
        }
        {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temporary)
                .with_context(|| format!("cannot create {}", temporary.display()))?;
            file.write_all(bytes)?;
            file.sync_all()?;
        }
        fs::rename(&temporary, &target)
            .with_context(|| format!("cannot write {}", target.display()))?;
        self.log_entry(json!({
            "action": "write",
            "path": relative.to_string_lossy(),
            "bytes": bytes.len(),
            "sha256": hex(&Sha256::digest(bytes)),
        }))?;
        Ok(target)
    }

    /// Reserves `relative` for a deliverable another program (darktable-cli) will write: checks the
    /// path, creates its folders and moves an existing file into the backup folder. Call
    /// [`Output::record`] once the file is written.
    pub fn reserve(&self, relative: impl AsRef<Path>) -> Result<PathBuf> {
        let relative = relative.as_ref();
        check_deliverable(relative)?;
        self.prepare(relative)
    }

    /// Logs a deliverable another program wrote at a path from [`Output::reserve`].
    pub fn record(&self, relative: impl AsRef<Path>) -> Result<()> {
        let relative = relative.as_ref();
        check_deliverable(relative)?;
        let path = self.root.join(relative);
        let meta = fs::symlink_metadata(&path)
            .with_context(|| format!("{} was not written", path.display()))?;
        ensure!(meta.is_file(), "{} is not a plain file", path.display());
        self.log_entry(json!({
            "action": "write",
            "path": relative.to_string_lossy(),
            "bytes": meta.len(),
            "sha256": sha256_file(&path)?,
            "by": "darktable-cli",
        }))
    }

    /// The working folder `.work/<name>` (created if needed), for files of any type that tools such
    /// as darktable-cli write. Log what was written with [`Output::record_work`].
    pub fn work_dir(&self, name: impl AsRef<Path>) -> Result<PathBuf> {
        let name = name.as_ref();
        check_relative(name)?;
        let relative = Path::new(WORK_DIR).join(name);
        self.make_dirs(&relative)?;
        Ok(self.root.join(relative))
    }

    /// Writes a working file of any type at `.work/<relative>` (for example a cache entry), replacing
    /// an older one, and logs it.
    pub fn write_work(&self, relative: impl AsRef<Path>, bytes: &[u8]) -> Result<PathBuf> {
        let relative = Path::new(WORK_DIR).join(relative.as_ref());
        check_relative(&relative)?;
        if let Some(parent) = relative.parent() {
            self.make_dirs(parent)?;
        }
        let target = self.root.join(&relative);
        if let Ok(meta) = fs::symlink_metadata(&target) {
            ensure!(meta.is_file(), "{} is not a plain file", target.display());
            fs::remove_file(&target)?;
        }
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
            .with_context(|| format!("cannot create {}", target.display()))?;
        file.write_all(bytes)?;
        self.log_entry(json!({
            "action": "write",
            "path": relative.to_string_lossy(),
            "bytes": bytes.len(),
            "work": true,
        }))?;
        Ok(target)
    }

    /// Logs every file now under the working folder `.work/<name>`, with its size, and returns how
    /// many there are. Call it after a tool has written there. Symbolic links inside are refused.
    pub fn record_work(&self, name: impl AsRef<Path>) -> Result<usize> {
        let name = name.as_ref();
        check_relative(name)?;
        let dir = self.root.join(WORK_DIR).join(name);
        let mut count = 0;
        for path in files_under(&dir)? {
            let meta = fs::symlink_metadata(&path)?;
            let relative = path.strip_prefix(&self.root)?;
            self.log_entry(json!({
                "action": "write",
                "path": relative.to_string_lossy(),
                "bytes": meta.len(),
                "work": true,
            }))?;
            count += 1;
        }
        Ok(count)
    }

    /// Deletes the working folder `.work/<name>` and logs every file removed.
    pub fn remove_work(&self, name: impl AsRef<Path>) -> Result<()> {
        let name = name.as_ref();
        check_relative(name)?;
        let dir = self.root.join(WORK_DIR).join(name);
        if fs::symlink_metadata(&dir).is_err() {
            return Ok(());
        }
        for path in files_under(&dir)? {
            let relative = path.strip_prefix(&self.root)?.to_path_buf();
            fs::remove_file(&path).with_context(|| format!("cannot remove {}", path.display()))?;
            self.log_entry(json!({ "action": "remove", "path": relative.to_string_lossy() }))?;
        }
        fs::remove_dir_all(&dir).with_context(|| format!("cannot remove {}", dir.display()))?;
        Ok(())
    }

    /// Checks `relative`, creates its parent folders, and moves an existing file into the backup
    /// folder. Returns the full target path, which then does not exist.
    fn prepare(&self, relative: &Path) -> Result<PathBuf> {
        if let Some(parent) = relative.parent() {
            self.make_dirs(parent)?;
        }
        let target = self.root.join(relative);
        if let Ok(meta) = fs::symlink_metadata(&target) {
            ensure!(
                meta.is_file(),
                "refusing to replace {}: it is not a plain file",
                target.display()
            );
            let backup_relative =
                Path::new(&format!("{BACKUP_PREFIX}{}", self.session)).join(relative);
            if let Some(parent) = backup_relative.parent() {
                self.make_dirs(parent)?;
            }
            let backup = self.root.join(&backup_relative);
            ensure!(
                fs::symlink_metadata(&backup).is_err(),
                "{} was already backed up in this session",
                relative.display()
            );
            fs::rename(&target, &backup)
                .with_context(|| format!("cannot back up {}", target.display()))?;
            self.log_entry(json!({
                "action": "backup",
                "path": relative.to_string_lossy(),
                "to": backup_relative.to_string_lossy(),
            }))?;
        }
        Ok(target)
    }

    /// Creates the folders of `relative` one by one inside the root, refusing symbolic links and
    /// non-folders on the way.
    fn make_dirs(&self, relative: &Path) -> Result<()> {
        let mut current = self.root.clone();
        for component in relative.components() {
            let Component::Normal(name) = component else {
                bail!("not a plain relative path: {}", relative.display());
            };
            current.push(name);
            match fs::symlink_metadata(&current) {
                Ok(meta) if meta.file_type().is_symlink() => {
                    bail!(
                        "refusing to write through the symbolic link {}",
                        current.display()
                    )
                }
                Ok(meta) if meta.is_dir() => {}
                Ok(_) => bail!("{} is not a folder", current.display()),
                Err(_) => {
                    fs::create_dir(&current)
                        .with_context(|| format!("cannot create {}", current.display()))?;
                    self.log_entry(json!({
                        "action": "mkdir",
                        "path": current.strip_prefix(&self.root)?.to_string_lossy(),
                    }))?;
                }
            }
        }
        Ok(())
    }

    fn log_entry(&self, mut entry: Value) -> Result<()> {
        entry["time"] = Value::String(iso_utc(SystemTime::now()));
        let mut line = serde_json::to_string(&entry)?;
        line.push('\n');
        let mut log = self.log.lock().expect("log lock poisoned");
        log.write_all(line.as_bytes())
            .context("cannot append to the dtpilot log")?;
        log.flush()?;
        Ok(())
    }
}

/// Where `path` is or would be once created: its nearest existing ancestor resolved (symbolic links
/// followed), followed by the components that do not exist yet, which must be plain names.
fn resolve_planned(path: &Path) -> Result<PathBuf> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    let mut existing = absolute.as_path();
    let mut missing = Vec::new();
    while fs::symlink_metadata(existing).is_err() {
        let name = existing
            .file_name()
            .with_context(|| format!("cannot resolve {}", path.display()))?;
        missing.push(name.to_owned());
        existing = existing
            .parent()
            .with_context(|| format!("cannot resolve {}", path.display()))?;
    }
    let mut resolved =
        resolve(existing).with_context(|| format!("cannot resolve {}", existing.display()))?;
    for name in missing.into_iter().rev() {
        ensure!(
            name != ".." && name != ".",
            "not a plain output folder path: {}",
            path.display()
        );
        resolved.push(name);
    }
    Ok(resolved)
}

/// Every plain file under `dir`, recursively, in sorted order. Refuses symbolic links.
fn files_under(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut out = BTreeSet::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(current) = pending.pop() {
        for entry in
            fs::read_dir(&current).with_context(|| format!("cannot read {}", current.display()))?
        {
            let path = entry?.path();
            let meta = fs::symlink_metadata(&path)?;
            if meta.file_type().is_symlink() {
                bail!("unexpected symbolic link {}", path.display());
            } else if meta.is_dir() {
                pending.push(path);
            } else {
                out.insert(path);
            }
        }
    }
    Ok(out.into_iter().collect())
}

/// A plain relative path: only normal components, at least one.
fn check_relative(relative: &Path) -> Result<()> {
    ensure!(relative.components().next().is_some(), "empty path");
    for component in relative.components() {
        ensure!(
            matches!(component, Component::Normal(_)),
            "not a plain relative path inside the output folder: {}",
            relative.display()
        );
    }
    Ok(())
}

/// A deliverable path: plain, an allowed extension, and not in the log, work or backup areas.
fn check_deliverable(relative: &Path) -> Result<()> {
    check_relative(relative)?;
    let first = relative
        .components()
        .next()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .unwrap_or_default();
    ensure!(
        first != WORK_DIR && !first.starts_with(BACKUP_PREFIX) && first != LOG_NAME,
        "{} is reserved for dtpilot's own files",
        relative.display()
    );
    let extension = relative
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    ensure!(
        DELIVERABLE_EXTENSIONS.contains(&extension.as_str()),
        "dtpilot does not write .{extension} files ({}); allowed: {}",
        relative.display(),
        DELIVERABLE_EXTENSIONS.join(", ")
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_inside_a_protected_one_is_refused_before_anything_is_created() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("darktable");
        fs::create_dir(&config).unwrap();
        for root in [
            config.join("dtpilot/out"),
            config.clone(),
            dir.path().to_path_buf(),
        ] {
            let error = Output::open_guarded(&root, std::slice::from_ref(&config))
                .err()
                .expect("expected a refusal");
            assert!(format!("{error:#}").contains("overlaps the protected folder"));
        }
        assert_eq!(
            fs::read_dir(&config).unwrap().count(),
            0,
            "a folder was created"
        );
        // Through a symbolic link to the protected folder, too.
        #[cfg(unix)]
        {
            let link = dir.path().join("link");
            std::os::unix::fs::symlink(&config, &link).unwrap();
            assert!(
                Output::open_guarded(&link.join("out"), std::slice::from_ref(&config)).is_err()
            );
            assert_eq!(
                fs::read_dir(&config).unwrap().count(),
                0,
                "a folder was created"
            );
        }
    }
}
