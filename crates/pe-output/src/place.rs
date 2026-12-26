//! The one write dtpilot makes outside its output folder, and only on the owner's explicit request
//! (`dtpilot apply --confirm`): a sidecar from the output folder copied next to its photo.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use serde_json::json;

use crate::{BACKUP_PREFIX, Output, check_deliverable, darktable_config_dir, sha256_file};

/// Subfolder of the session's backup folder for sidecars replaced next to the photos.
pub const REPLACED_DIR: &str = "replaced-next-to-photos";

/// What [`Output::place_sidecar`] found and did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Placement {
    /// Written where there was no sidecar.
    Placed,
    /// An existing sidecar was backed up (to the path given, inside the output folder) and
    /// replaced.
    Replaced { backup: PathBuf },
    /// The photo already has this exact sidecar.
    AlreadyThere,
    /// The photo has a different sidecar, and replacing was not asked for. Nothing written.
    KeptExisting,
}

/// The path of the sidecar darktable reads for `raw`: `<file name>.xmp` in the same folder.
pub fn sidecar_path_for(raw: &Path) -> Result<PathBuf> {
    let name = raw
        .file_name()
        .context("the photo's path has no file name")?;
    Ok(raw.with_file_name(format!("{}.xmp", name.to_string_lossy())))
}

impl Output {
    /// Copies the sidecar `sidecar` (a `.xmp` deliverable, relative to the output folder) next to
    /// the photo `raw` (an absolute path without symbolic links), as darktable names it.
    ///
    /// A different sidecar already there is kept unless `replace_existing`; then it is first copied
    /// into `backup-<date-time>/replaced-next-to-photos/<backup_name>.xmp` in the output folder.
    /// The new file is written beside the target and renamed over it, so the photo never has a
    /// half-written sidecar. Every action is logged. The photo itself is only read.
    pub fn place_sidecar(
        &self,
        sidecar: &Path,
        raw: &Path,
        backup_name: &Path,
        replace_existing: bool,
    ) -> Result<Placement> {
        check_deliverable(sidecar)?;
        ensure!(
            sidecar
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("xmp")),
            "only sidecars (.xmp) are placed next to photos, not {}",
            sidecar.display()
        );
        let source = self.plain_file(sidecar)?;
        ensure!(
            raw.is_absolute(),
            "the photo's path must be absolute: {}",
            raw.display()
        );
        let resolved = pe_core::places::resolve(raw)
            .with_context(|| format!("photo not found: {}", raw.display()))?;
        ensure!(
            resolved == raw,
            "refusing to place a sidecar through a symbolic link: {}",
            raw.display()
        );
        ensure!(
            fs::symlink_metadata(raw)?.is_file(),
            "{} is not a plain file",
            raw.display()
        );
        let target = sidecar_path_for(raw)?;
        ensure!(
            !target.starts_with(&self.root),
            "the photo {} is inside the output folder",
            raw.display()
        );
        if let Some(config) = darktable_config_dir().and_then(|d| pe_core::places::resolve(&d).ok())
        {
            ensure!(
                !target.starts_with(&config),
                "refusing to write into darktable's config folder: {}",
                target.display()
            );
        }
        let bytes = fs::read(&source)?;

        let mut placement = Placement::Placed;
        if let Ok(meta) = fs::symlink_metadata(&target) {
            ensure!(
                meta.is_file(),
                "refusing to replace {}: it is not a plain file",
                target.display()
            );
            if fs::read(&target)? == bytes {
                return Ok(Placement::AlreadyThere);
            }
            if !replace_existing {
                return Ok(Placement::KeptExisting);
            }
            placement = Placement::Replaced {
                backup: self.back_up_from_outside(&target, backup_name)?,
            };
        }

        let temporary = target.with_file_name(format!(
            ".{}.dtpilot-partial",
            target.file_name().unwrap_or_default().to_string_lossy()
        ));
        ensure!(
            fs::symlink_metadata(&temporary).is_err(),
            "{} exists (left by an interrupted run?); remove it and retry",
            temporary.display()
        );
        let written = (|| -> Result<()> {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temporary)
                .with_context(|| format!("cannot create {}", temporary.display()))?;
            file.write_all(&bytes)?;
            file.sync_all()?;
            fs::rename(&temporary, &target)
                .with_context(|| format!("cannot write {}", target.display()))
        })();
        if written.is_err() {
            fs::remove_file(&temporary).ok();
        }
        written?;
        self.log_entry(json!({
            "action": "place",
            "path": target.to_string_lossy(),
            "from": sidecar.to_string_lossy(),
            "sha256": sha256_file(&target)?,
            "replaced": matches!(placement, Placement::Replaced { .. }),
        }))?;
        Ok(placement)
    }

    /// Copies a file from outside the output folder into this session's backup folder, under
    /// `REPLACED_DIR/<backup_name>.xmp`, and logs it. Returns the backup's relative path.
    fn back_up_from_outside(&self, file: &Path, backup_name: &Path) -> Result<PathBuf> {
        let relative = Path::new(&format!("{BACKUP_PREFIX}{}", self.session))
            .join(REPLACED_DIR)
            .join(format!("{}.xmp", backup_name.display()));
        let Some(parent) = relative.parent() else {
            bail!("no backup folder for {}", backup_name.display());
        };
        self.make_dirs(parent)?;
        let backup = self.root.join(&relative);
        ensure!(
            fs::symlink_metadata(&backup).is_err(),
            "{} was already backed up in this session",
            file.display()
        );
        fs::copy(file, &backup).with_context(|| format!("cannot back up {}", file.display()))?;
        self.log_entry(json!({
            "action": "backup",
            "path": file.to_string_lossy(),
            "to": relative.to_string_lossy(),
            "sha256": sha256_file(&backup)?,
        }))?;
        Ok(relative)
    }

    /// The full path of an existing plain file at `relative` inside the folder, refusing symbolic
    /// links anywhere on the way.
    fn plain_file(&self, relative: &Path) -> Result<PathBuf> {
        let mut current = self.root.clone();
        for component in relative.components() {
            let Component::Normal(name) = component else {
                bail!("not a plain relative path: {}", relative.display());
            };
            current.push(name);
            let meta = fs::symlink_metadata(&current)
                .with_context(|| format!("{} not found", current.display()))?;
            ensure!(
                !meta.file_type().is_symlink(),
                "refusing to read through the symbolic link {}",
                current.display()
            );
        }
        ensure!(current.is_file(), "{} is not a file", current.display());
        Ok(current)
    }
}
