//! The files beside a run started from darktable's panel (`dtpilot job`): for the run
//! `<runs>/NAME`, what it prints goes into `<runs>/NAME.log`, and the panel asks it to stop with
//! `<runs>/NAME.stop`.

use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use pe_core::places::resolve;

use crate::{WORK_DIR, darktable_config_dir, resolve_planned};

/// Creates the folder `path` for the panel if needed, and returns it resolved. Refuses darktable's
/// config folder.
pub fn make_folder(path: &Path) -> Result<PathBuf> {
    ensure!(
        path.is_absolute(),
        "the folder must be absolute: {}",
        path.display()
    );
    let folder = resolve_planned(path)?;
    if let Some(config) = darktable_config_dir().and_then(|d| resolve(&d).ok()) {
        ensure!(
            !folder.starts_with(&config),
            "the results folder {} is inside darktable's config folder",
            folder.display()
        );
    }
    fs::create_dir_all(&folder).with_context(|| format!("cannot create {}", folder.display()))?;
    Ok(folder)
}

/// The files of one run of the panel.
pub struct JobFiles {
    out: PathBuf,
}

impl JobFiles {
    /// For the run `out` (`<runs>/NAME`, absolute): creates the folder `<runs>` if needed and an
    /// empty log. Refuses darktable's config folder and anything there that is not a plain file.
    pub fn open(out: &Path) -> Result<(Self, File)> {
        ensure!(
            out.is_absolute(),
            "the run's folder must be absolute: {}",
            out.display()
        );
        let name = out.file_name().context("the run has no name")?;
        let runs = make_folder(out.parent().context("the run has no folder")?)?;
        let files = Self {
            out: runs.join(name),
        };
        // A request to stop that is already there counts: the panel may be quicker.
        files.remove(".log")?;
        let log = files.beside(".log");
        let log = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&log)
            .with_context(|| format!("cannot create {}", log.display()))?;
        Ok((files, log))
    }

    fn beside(&self, ending: &str) -> PathBuf {
        let mut path = OsString::from(&self.out);
        path.push(ending);
        path.into()
    }

    fn remove(&self, ending: &str) -> Result<()> {
        let path = self.beside(ending);
        if let Ok(meta) = fs::symlink_metadata(&path) {
            ensure!(meta.is_file(), "{} is not a plain file", path.display());
            fs::remove_file(&path).with_context(|| format!("cannot remove {}", path.display()))?;
        }
        Ok(())
    }

    /// Whether the panel asked the run to stop.
    pub fn stop_asked(&self) -> bool {
        self.beside(".stop").exists()
    }

    /// Removes the request to stop, and the working files a stopped run left behind.
    pub fn finish(&self) -> Result<()> {
        self.remove(".stop")?;
        let work = self.out.join(WORK_DIR);
        let plain = |path: &Path| fs::symlink_metadata(path).is_ok_and(|m| m.is_dir());
        if plain(&self.out) && plain(&work) {
            // Links inside are removed themselves, never what they point to.
            // A program that was just ended may still hold a file for a moment.
            let mut tries = 0;
            while let Err(error) = fs::remove_dir_all(&work) {
                tries += 1;
                if tries == 20 {
                    return Err(error).with_context(|| format!("cannot remove {}", work.display()));
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        }
        Ok(())
    }
}

/// The AIs that need a key from the owner, by their `--ai` name.
pub const KEY_AIS: [&str; 3] = ["hermes", "openai", "gemini"];

/// The file in dtpilot's data folder with the key for this AI. No key file has another name.
pub fn key_file_name(ai: &str) -> String {
    format!("{ai}-key")
}

/// Makes `path` an empty file that only its owner can read, for the panel to put a key in, and
/// replaces the one there. On Windows the user's own folders are private already.
pub fn new_key_file(path: &Path) -> Result<()> {
    ensure!(
        path.is_absolute()
            && path
                .file_name()
                .is_some_and(|n| KEY_AIS.iter().any(|ai| n == key_file_name(ai).as_str())),
        "{} is not the name of a key file",
        path.display()
    );
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)
            .with_context(|| format!("cannot create {}", folder.display()))?;
    }
    if let Ok(meta) = fs::symlink_metadata(path) {
        ensure!(!meta.is_dir(), "{} is a folder", path.display());
        fs::remove_file(path).with_context(|| format!("cannot replace {}", path.display()))?;
    }
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
        .open(path)
        .with_context(|| format!("cannot create {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_job_leaves_its_log_and_nothing_it_worked_with() {
        let dir = tempfile::tempdir().unwrap();
        let out = resolve(dir.path()).unwrap().join("new runs").join("1");
        let (files, _log) = JobFiles::open(&out).unwrap();
        assert!(!files.stop_asked());
        fs::write(out.with_extension("stop"), "").unwrap();
        assert!(files.stop_asked());
        fs::create_dir_all(out.join(WORK_DIR).join("deep")).unwrap();
        fs::write(out.join(WORK_DIR).join("deep").join("a"), "x").unwrap();
        fs::write(out.join("a.xmp"), "kept").unwrap();
        files.finish().unwrap();
        assert!(!files.stop_asked());
        assert!(!out.join(WORK_DIR).exists());
        assert!(out.join("a.xmp").is_file() && out.with_extension("log").is_file());
        assert!(JobFiles::open(Path::new("runs/1")).is_err());
    }

    #[test]
    fn a_key_file_is_new_and_private() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dtpilot").join(key_file_name("openai"));
        new_key_file(&path).unwrap();
        fs::write(&path, "old").unwrap();
        new_key_file(&path).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"");
        #[cfg(unix)]
        assert_eq!(
            std::os::unix::fs::PermissionsExt::mode(&fs::metadata(&path).unwrap().permissions())
                & 0o777,
            0o600
        );
        assert!(new_key_file(&dir.path().join("photo.ARW")).is_err());
        assert!(new_key_file(&dir.path().join("other-key")).is_err());
    }
}
