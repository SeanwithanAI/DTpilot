//! Proof that a run left its inputs alone.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::{Context, Result, bail};

use crate::sha256_file;

#[derive(Clone, Debug, PartialEq, Eq)]
struct State {
    len: u64,
    modified: SystemTime,
    sha256: String,
}

/// Size, modification time and SHA-256 of a set of input files, and of the list of files in each
/// folder that holds them (so a file appearing next to an input is noticed too).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputSnapshot {
    files: BTreeMap<PathBuf, State>,
    folders: BTreeMap<PathBuf, Vec<PathBuf>>,
}

const DELETED: &str = "deleted: ";
const APPEARED: &str = "file appeared next to the inputs: ";
const DISAPPEARED: &str = "file disappeared next to the inputs: ";

impl InputSnapshot {
    /// Records the given files and the contents of their folders.
    pub fn take(files: &[PathBuf]) -> Result<Self> {
        let mut snapshot = Self {
            files: BTreeMap::new(),
            folders: BTreeMap::new(),
        };
        for file in files {
            let meta =
                fs::metadata(file).with_context(|| format!("cannot read {}", file.display()))?;
            snapshot.files.insert(
                file.clone(),
                State {
                    len: meta.len(),
                    modified: meta.modified()?,
                    sha256: sha256_file(file)?,
                },
            );
            let folder = file.parent().unwrap_or(Path::new(".")).to_path_buf();
            if let std::collections::btree_map::Entry::Vacant(slot) =
                snapshot.folders.entry(folder.clone())
            {
                slot.insert(listing(&folder)?);
            }
        }
        Ok(snapshot)
    }

    /// [`InputSnapshot::take`] without the files that are gone by the time it reads them: the owner
    /// may move photos during a long run.
    pub fn take_present(files: &[PathBuf]) -> Result<Self> {
        let mut snapshot = Self {
            files: BTreeMap::new(),
            folders: BTreeMap::new(),
        };
        for file in files {
            match Self::take(std::slice::from_ref(file)) {
                Ok(one) => {
                    snapshot.files.extend(one.files);
                    for (folder, listing) in one.folders {
                        snapshot.folders.entry(folder).or_insert(listing);
                    }
                }
                Err(_) if !file.exists() => {}
                Err(error) => return Err(error),
            }
        }
        Ok(snapshot)
    }

    /// The files recorded.
    pub fn files(&self) -> impl Iterator<Item = &Path> {
        self.files.keys().map(PathBuf::as_path)
    }

    /// The SHA-256 recorded for a file.
    pub fn sha256(&self, file: &Path) -> Option<&str> {
        self.files.get(file).map(|s| s.sha256.as_str())
    }

    /// Every difference between the recorded state and now. Empty if nothing changed.
    pub fn differences(&self) -> Result<Vec<String>> {
        let mut out = Vec::new();
        for (file, before) in &self.files {
            let Ok(meta) = fs::metadata(file) else {
                out.push(format!("{DELETED}{}", file.display()));
                continue;
            };
            if meta.len() != before.len || sha256_file(file)? != before.sha256 {
                out.push(format!("content changed: {}", file.display()));
            } else if meta.modified()? != before.modified {
                out.push(format!("modification time changed: {}", file.display()));
            }
        }
        for (folder, before) in &self.folders {
            let now = if folder.exists() {
                listing(folder)?
            } else {
                vec![]
            };
            for path in now.iter().filter(|p| !before.contains(p)) {
                out.push(format!("{APPEARED}{}", path.display()));
            }
            for path in before.iter().filter(|p| !now.contains(p)) {
                out.push(format!("{DISAPPEARED}{}", path.display()));
            }
        }
        Ok(out)
    }

    /// Fails with the list of differences if any input changed.
    pub fn verify(&self) -> Result<()> {
        self.verify_allowing(&[])
    }

    /// [`InputSnapshot::verify`] while the owner has darktable open: darktable writes sidecars next
    /// to the photos by itself, so those may appear or disappear. The inputs themselves may not
    /// change.
    pub fn verify_beside_darktable(&self) -> Result<()> {
        self.verify_where(|d| {
            (d.starts_with(APPEARED) || d.starts_with(DISAPPEARED)) && d.ends_with(".xmp")
        })
    }

    /// [`InputSnapshot::verify_beside_darktable`] for learning, which reads whole photo folders for
    /// minutes: the owner may move, add or remove photos meanwhile. dtpilot has no code that moves or
    /// deletes a photo. A photo that is still there may not have changed.
    pub fn verify_photos_unchanged(&self) -> Result<()> {
        self.verify_where(|d| {
            [APPEARED, DISAPPEARED, DELETED]
                .iter()
                .any(|kind| d.starts_with(kind))
        })
    }

    /// [`InputSnapshot::verify`], except that the files in `placed` (sidecars `dtpilot apply`
    /// placed next to the photos on the owner's request) may have appeared.
    pub fn verify_allowing(&self, placed: &[PathBuf]) -> Result<()> {
        self.verify_where(|d| {
            placed
                .iter()
                .any(|p| *d == format!("{APPEARED}{}", p.display()))
        })
    }

    fn verify_where(&self, allowed: impl Fn(&str) -> bool) -> Result<()> {
        let mut differences = self.differences()?;
        differences.retain(|d| !allowed(d));
        if !differences.is_empty() {
            bail!(
                "inputs changed during the run (this is a dtpilot bug; please report it):\n  {}",
                differences.join("\n  ")
            );
        }
        Ok(())
    }
}

fn listing(folder: &Path) -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    for entry in
        fs::read_dir(folder).with_context(|| format!("cannot read {}", folder.display()))?
    {
        out.push(entry?.path());
    }
    out.sort();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn while_learning_photos_may_move_but_not_change() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("trip");
        fs::create_dir(&folder).unwrap();
        let [a, b] = ["a.ARW", "b.ARW"].map(|n| folder.join(n));
        fs::write(&a, "a").unwrap();
        fs::write(&b, "b").unwrap();
        let gone = folder.join("gone.ARW");
        let snapshot = InputSnapshot::take_present(&[a.clone(), gone.clone(), b.clone()]).unwrap();
        assert_eq!(snapshot.sha256(&gone), None);
        assert!(snapshot.sha256(&b).is_some());
        fs::rename(&a, dir.path().join("renamed.ARW")).unwrap();
        assert!(snapshot.verify().is_err() && snapshot.verify_beside_darktable().is_err());
        snapshot.verify_photos_unchanged().unwrap();
        fs::write(&b, "changed").unwrap();
        assert!(snapshot.verify_photos_unchanged().is_err());
        fs::remove_dir_all(&folder).unwrap();
        snapshot.verify_photos_unchanged().unwrap();
    }

    #[test]
    fn beside_an_open_darktable_only_sidecars_may_come_and_go() {
        let dir = tempfile::tempdir().unwrap();
        let raw = dir.path().join("a.ARW");
        fs::write(&raw, "raw").unwrap();
        let snapshot = InputSnapshot::take(std::slice::from_ref(&raw)).unwrap();
        fs::write(dir.path().join("a_01.ARW.xmp"), "x").unwrap();
        assert!(snapshot.verify().is_err());
        snapshot.verify_beside_darktable().unwrap();
        fs::write(dir.path().join("b.jpg"), "x").unwrap();
        assert!(snapshot.verify_beside_darktable().is_err());
        fs::remove_file(dir.path().join("b.jpg")).unwrap();
        fs::write(&raw, "changed").unwrap();
        assert!(snapshot.verify_beside_darktable().is_err());
    }
}
