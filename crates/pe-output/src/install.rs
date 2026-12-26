//! Putting dtpilot's panel into darktable and taking it out again (`dtpilot install`), on Linux, macOS and Windows. With `dtpilot apply`, the only code that writes outside
//! an output folder, and like it only on the owner's explicit request ([`Plan::carry_out`]).
//!
//! It changes: dtpilot's two programs in their folder, dtpilot's own data folder, and in darktable's config
//! folder `lua/dtpilot.lua` and one line of `luarc`. A changed `luarc` or panel is copied beside
//! itself first.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::{Context, Result, ensure};

use crate::{KEY_AIS, SETUP_FILE_NAME, key_file_name, stamp_utc};

/// The line of `luarc` that starts the panel.
pub const LUARC_LINE: &str = "require \"dtpilot\"";

/// The folders an installation is about.
#[derive(Clone, Debug)]
pub struct InstallPlaces {
    /// darktable's config folder.
    pub config: PathBuf,
    pub data: PathBuf,
    pub programs: PathBuf,
}

#[derive(Debug)]
enum Step {
    Folder(PathBuf),
    /// Copy this program there.
    Program(PathBuf, PathBuf),
    /// Write this text there, with a copy of what it replaces.
    Text(PathBuf, String),
    Remove(PathBuf),
}

/// What an installation or removal would do.
#[derive(Debug)]
pub struct Plan {
    steps: Vec<Step>,
}

/// The names of dtpilot's programs on this system.
pub fn program_names() -> [String; 2] {
    ["dtpilot", "dtpilot-window"].map(|n| format!("{n}{}", std::env::consts::EXE_SUFFIX))
}

fn read_text(path: &Path) -> Result<Option<String>> {
    match fs::symlink_metadata(path) {
        Err(_) => Ok(None),
        Ok(_) => fs::read_to_string(path)
            .map(Some)
            .with_context(|| format!("cannot read {}", path.display())),
    }
}

impl Plan {
    /// Installs the programs in the folder `from` and the panel `panel`.
    pub fn install(places: &InstallPlaces, from: &Path, panel: &str) -> Result<Self> {
        ensure!(
            places.config.is_dir(),
            "darktable has no settings at {} yet: start darktable once, close it, and try again",
            places.config.display()
        );
        let mut steps = vec![
            Step::Folder(places.programs.clone()),
            Step::Folder(places.data.join("looks")),
            Step::Folder(places.config.join("lua")),
        ];
        steps.retain(|s| !matches!(s, Step::Folder(f) if f.is_dir()));
        for name in program_names() {
            let (source, target) = (from.join(&name), places.programs.join(&name));
            ensure!(source.is_file(), "{} is missing", source.display());
            if fs::read(&source)? != fs::read(&target).unwrap_or_default() {
                steps.push(Step::Program(source, target));
            }
        }
        let panel_file = places.config.join("lua").join("dtpilot.lua");
        if read_text(&panel_file)?.as_deref() != Some(panel) {
            steps.push(Step::Text(panel_file, panel.to_owned()));
        }
        let luarc = places.config.join("luarc");
        let mut text = read_text(&luarc)?.unwrap_or_default();
        if !text.lines().any(|line| line == LUARC_LINE) {
            // A last line without its line break must not swallow ours.
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            text += LUARC_LINE;
            text.push('\n');
            steps.push(Step::Text(luarc, text));
        }
        steps.extend(old_window(places));
        Ok(Self { steps })
    }

    /// Removes the programs, the panel, its line in `luarc` and a saved key. Runs, looks and the
    /// learned style stay.
    pub fn uninstall(places: &InstallPlaces) -> Result<Self> {
        let mut steps = Vec::new();
        let luarc = places.config.join("luarc");
        if let Some(text) = read_text(&luarc)?
            && text.lines().any(|line| line == LUARC_LINE)
        {
            let rest = text
                .split_inclusive('\n')
                .filter(|line| line.trim_end_matches(['\r', '\n']) != LUARC_LINE)
                .collect();
            steps.push(Step::Text(luarc, rest));
        }
        let mut files = vec![
            places.config.join("lua").join("dtpilot.lua"),
            places.data.join(SETUP_FILE_NAME),
        ];
        files.extend(KEY_AIS.map(|ai| places.data.join(key_file_name(ai))));
        files.extend(program_names().map(|n| places.programs.join(n)));
        files.retain(|f| fs::symlink_metadata(f).is_ok());
        steps.extend(files.into_iter().map(Step::Remove));
        steps.extend(old_window(places));
        Ok(Self { steps })
    }

    /// Whether there is nothing to do.
    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }

    /// The steps in words.
    pub fn describe(&self) -> Vec<String> {
        let step = |step: &Step| match step {
            Step::Folder(path) => format!("make the folder {}", path.display()),
            Step::Program(_, to) => format!("copy the program {}", to.display()),
            Step::Text(path, _) if path.exists() => {
                format!("change {} (a copy of it stays beside it)", path.display())
            }
            Step::Text(path, _) => format!("write {}", path.display()),
            Step::Remove(path) => format!("remove {}", path.display()),
        };
        self.steps.iter().map(step).collect()
    }

    /// Does it.
    pub fn carry_out(&self) -> Result<()> {
        let stamp = stamp_utc(SystemTime::now());
        for step in &self.steps {
            match step {
                Step::Folder(path) => fs::create_dir_all(path)
                    .with_context(|| format!("cannot make {}", path.display()))?,
                Step::Program(from, to) => replace(to, |new| {
                    // With the permission to run it.
                    fs::copy(from, new).map(|_| ())
                })
                .with_context(|| {
                    format!("cannot replace {}; close darktable first", to.display())
                })?,
                Step::Text(path, text) => {
                    if path.exists() {
                        let copy = beside(path, &format!(".backup-{stamp}"));
                        fs::copy(path, &copy)
                            .with_context(|| format!("cannot write {}", copy.display()))?;
                    }
                    // A luarc that is a link to the owner's dotfiles stays one.
                    let target = pe_core::places::resolve(path).unwrap_or_else(|_| path.clone());
                    replace(&target, |new| fs::write(new, text))
                        .with_context(|| format!("cannot write {}", path.display()))?;
                }
                Step::Remove(path) => fs::remove_file(path)
                    .with_context(|| format!("cannot remove {}", path.display()))?,
            }
        }
        Ok(())
    }
}

/// The versions window was a Python program beside the panel until December 2026.
fn old_window(places: &InstallPlaces) -> Option<Step> {
    let file = places.config.join("lua").join("dtpilot_versions.py");
    file.is_file().then_some(Step::Remove(file))
}

fn beside(path: &Path, ending: &str) -> PathBuf {
    let mut name = OsString::from(path);
    name.push(ending);
    name.into()
}

/// Writes a new file and only then puts it in the place of `path`, so that none is ever half
/// written.
pub(crate) fn replace(
    path: &Path,
    write: impl Fn(&Path) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let new = beside(path, ".dtpilot-new");
    let done = write(&new).and_then(|()| fs::rename(&new, path));
    if done.is_err() {
        fs::remove_file(&new).ok();
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    fn places(root: &Path) -> (InstallPlaces, PathBuf) {
        let from = root.join("download");
        fs::create_dir(&from).unwrap();
        for name in program_names() {
            fs::write(from.join(name), "a program").unwrap();
        }
        let places = InstallPlaces {
            config: root.join("darktable"),
            data: root.join("data"),
            programs: root.join("programs"),
        };
        (places, from)
    }

    #[test]
    fn install_twice_and_uninstall_leave_the_owners_luarc_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let (places, from) = places(dir.path());
        let error = Plan::install(&places, &from, "panel").unwrap_err();
        assert!(error.to_string().contains("start darktable once"));
        fs::create_dir_all(places.config.join("lua")).unwrap();
        fs::write(places.config.join("lua/dtpilot_versions.py"), "old").unwrap();
        let luarc = places.config.join("luarc");
        let own = "-- mine\nrequire \"other\"";
        fs::write(&luarc, own).unwrap();

        // Only looking changes nothing.
        let plan = Plan::install(&places, &from, "panel").unwrap();
        assert_eq!(plan.describe().len(), 7, "{:#?}", plan.describe());
        assert!(!places.programs.exists() && !places.data.exists());
        assert_eq!(fs::read_to_string(&luarc).unwrap(), own);

        plan.carry_out().unwrap();
        assert!(Plan::install(&places, &from, "panel").unwrap().is_empty());
        assert_eq!(
            fs::read_to_string(&luarc).unwrap(),
            format!("{own}\n{LUARC_LINE}\n")
        );
        assert!(places.data.join("looks").is_dir());
        assert!(places.programs.join(&program_names()[1]).is_file());
        assert!(!places.config.join("lua/dtpilot_versions.py").exists());
        let copies = || {
            let files = fs::read_dir(&places.config).unwrap();
            files
                .map(|e| e.unwrap().path())
                .filter(|p| p.to_string_lossy().contains("luarc.backup-"))
                .collect::<Vec<_>>()
        };
        assert_eq!(fs::read_to_string(&copies()[0]).unwrap(), own);

        // A new panel replaces the old one and leaves the rest alone.
        let update = Plan::install(&places, &from, "a newer panel").unwrap();
        assert_eq!(update.describe().len(), 1);
        update.carry_out().unwrap();

        for ai in KEY_AIS {
            fs::write(places.data.join(key_file_name(ai)), "key").unwrap();
        }
        fs::write(places.data.join("taste.json"), "{}").unwrap();
        Plan::uninstall(&places).unwrap().carry_out().unwrap();
        assert_eq!(fs::read_to_string(&luarc).unwrap(), format!("{own}\n"));
        assert!(!places.config.join("lua/dtpilot.lua").exists());
        assert!(
            KEY_AIS
                .iter()
                .all(|ai| !places.data.join(key_file_name(ai)).exists())
        );
        assert!(places.data.join("taste.json").is_file());
        assert_eq!(fs::read_dir(&places.programs).unwrap().count(), 0);
        assert!(Plan::uninstall(&places).unwrap().is_empty());
    }
}
