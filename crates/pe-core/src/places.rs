//! Where darktable and its settings are on Linux, macOS and Windows, and resolving paths so that
//! other programs understand them. This only looks; it never writes.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

/// darktable's configuration folder: `$DARKTABLE_CONFIG` if set, else `%LOCALAPPDATA%\\darktable` on
/// Windows and `~/.config/darktable` on Linux and macOS.
pub fn darktable_config_dir() -> Option<PathBuf> {
    config_dir(cfg!(windows), |name| std::env::var_os(name))
}

fn config_dir(windows: bool, var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let var = |name| var(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    var("DARKTABLE_CONFIG").or_else(|| {
        if windows {
            var("LOCALAPPDATA").map(|d| d.join("darktable"))
        } else {
            var("HOME").map(|d| d.join(".config").join("darktable"))
        }
    })
}

/// darktable's own styles folder, if there is one.
pub fn darktable_styles_dir() -> Option<PathBuf> {
    darktable_config_dir()
        .map(|d| d.join("styles"))
        .filter(|d| d.is_dir())
}

/// Where dtpilot keeps its own files (looks, learned style, runs): `%LOCALAPPDATA%\\dtpilot` on
/// Windows, `~/.local/share/dtpilot` elsewhere. The panel (`dtpilot.lua`) uses the same.
pub fn data_dir() -> Option<PathBuf> {
    if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(|d| Path::new(&d).join("dtpilot"))
    } else {
        std::env::var_os("HOME").map(|d| Path::new(&d).join(".local/share/dtpilot"))
    }
}

/// Where dtpilot's programs are installed: `~/.cargo/bin` on Linux, else [`data_dir`]. The panel uses
/// the same.
pub fn programs_dir() -> Option<PathBuf> {
    if cfg!(target_os = "linux") {
        std::env::var_os("HOME").map(|d| Path::new(&d).join(".cargo/bin"))
    } else {
        data_dir()
    }
}

/// The `darktable-cli` to start: `$DARKTABLE_CLI` if set, else the one in `PATH`, else where darktable's
/// installer puts it on macOS and Windows. Plain `darktable-cli` if none is found, so that
/// starting it says what is missing.
pub fn darktable_cli() -> PathBuf {
    if let Some(program) = std::env::var_os("DARKTABLE_CLI").filter(|v| !v.is_empty()) {
        return program.into();
    }
    let name = format!("darktable-cli{}", std::env::consts::EXE_SUFFIX);
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut places: Vec<PathBuf> = std::env::split_paths(&path)
        .filter(|d| d.is_absolute())
        .collect();
    if cfg!(target_os = "macos") {
        let app = "Applications/darktable.app/Contents/MacOS";
        places.push(Path::new("/").join(app));
        places.extend(std::env::var_os("HOME").map(|home| Path::new(&home).join(app)));
    }
    if cfg!(windows) {
        places.extend(
            std::env::var_os("ProgramFiles").map(|p| Path::new(&p).join("darktable").join("bin")),
        );
    }
    places
        .into_iter()
        .map(|dir| dir.join(&name))
        .find(|program| program.is_file())
        .unwrap_or_else(|| name.into())
}

/// `path` with symbolic links resolved. On Windows without the `\\\\?\\` in front that
/// [`std::fs::canonicalize`] adds, which other programs such as darktable-cli may not understand.
pub fn resolve(path: &Path) -> io::Result<PathBuf> {
    dunce::canonicalize(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_config_folder_follows_the_system_unless_it_is_named() {
        let vars = |name: &str| match name {
            "HOME" => Some(OsString::from("home")),
            "LOCALAPPDATA" => Some(OsString::from("local")),
            _ => None,
        };
        let at = |parts: &[&str]| Some(parts.iter().collect::<PathBuf>());
        assert_eq!(
            config_dir(false, vars),
            at(&["home", ".config", "darktable"])
        );
        assert_eq!(config_dir(true, vars), at(&["local", "darktable"]));
        let named = |name: &str| (name == "DARKTABLE_CONFIG").then(|| OsString::from("mine"));
        assert_eq!(config_dir(true, named), at(&["mine"]));
        let empty = |_: &str| Some(OsString::new());
        assert_eq!(config_dir(false, empty), None);
    }

    #[test]
    fn a_resolved_path_is_one_other_programs_understand() {
        let here = resolve(Path::new(".")).unwrap();
        assert!(here.is_absolute());
        assert!(!here.to_string_lossy().starts_with(r"\\?\"));
    }
}
