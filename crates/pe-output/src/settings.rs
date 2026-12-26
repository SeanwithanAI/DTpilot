//! The panel's settings as the setup window sees and changes them (`dtpilot settings`). They live in darktable's own preferences, which dtpilot only reads. A change is
//! left in dtpilot's data folder, and the panel takes it over once, when darktable starts.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::time::SystemTime;

use anyhow::{Context, Result, ensure};

use crate::{KEY_AIS, key_file_name, new_key_file, stamp_utc};

/// The file in dtpilot's data folder that the panel reads.
pub const SETUP_FILE_NAME: &str = "setup-settings";
const HEADER: &str = "dtpilot settings 1";
/// How darktable names the panel's preferences in `darktablerc`.
const PREFIX: &str = "lua/dtpilot/";

/// What the setup window can set, by the names of the panel's preferences.
pub const SETTINGS: [&str; 4] = ["photos", "looks", "ai", "hermes_url"];
/// The AIs of the panel, by their `--ai` name; the first, AI off, is what it starts with.
pub const PANEL_AIS: [&str; 7] = [
    "none",
    "ollama",
    "claude-code",
    "claude",
    "hermes",
    "openai",
    "gemini",
];

fn lines(text: &str) -> BTreeMap<&str, &str> {
    text.lines().filter_map(|l| l.split_once('=')).collect()
}

/// The settings now: the owner's in darktable (folder `config`), and before them what waits in
/// `data` for darktable to start. One that was never set is missing.
pub fn read_settings(config: &Path, data: &Path) -> BTreeMap<String, String> {
    both(config, data).0
}

/// All settings, and those of them that wait.
fn both(config: &Path, data: &Path) -> (BTreeMap<String, String>, BTreeMap<String, String>) {
    let rc = fs::read(config.join("darktablerc")).unwrap_or_default();
    let rc = String::from_utf8_lossy(&rc);
    let rc = lines(&rc);
    let darktable = |name: &str| rc.get(format!("{PREFIX}{name}").as_str()).copied();
    let file = fs::read_to_string(data.join(SETUP_FILE_NAME)).unwrap_or_default();
    let mut waiting = lines(&file);
    if darktable("setup_applied") == waiting.get("saved").copied() {
        waiting.clear();
    }
    let pick = |value: &dyn Fn(&str) -> Option<String>| -> BTreeMap<String, String> {
        SETTINGS
            .iter()
            .filter_map(|&name| Some((name.to_owned(), value(name)?)))
            .collect()
    };
    let waiting = pick(&|name| waiting.get(name).map(|&v| v.to_owned()));
    let mut all = pick(&|name| darktable(name).map(str::to_owned));
    all.extend(waiting.clone());
    (all, waiting)
}

fn check(name: &str, value: &str) -> Result<String> {
    ensure!(SETTINGS.contains(&name), "there is no setting {name}");
    ensure!(!value.contains(['\r', '\n']), "{name} has a line break");
    let value = value.trim();
    Ok(match name {
        "ai" => {
            ensure!(PANEL_AIS.contains(&value), "there is no AI {value}");
            value.to_owned()
        }
        "hermes_url" => {
            ensure!(
                value.starts_with("http://") || value.starts_with("https://"),
                "the Hermes address must start with http:// or https://"
            );
            value.to_owned()
        }
        // The panel writes all paths with slashes.
        _ => {
            let value = if cfg!(windows) {
                value.replace('\\', "/")
            } else {
                value.to_owned()
            };
            let folders: Vec<&str> = value
                .split(';')
                .map(str::trim)
                .filter(|f| !f.is_empty())
                .collect();
            ensure!(!folders.is_empty(), "choose a folder for {name}");
            ensure!(
                name == "photos" || folders.len() == 1,
                "choose one folder for {name}"
            );
            for folder in &folders {
                // It need not be there now: an archive may be offline.
                ensure!(
                    Path::new(folder).is_absolute() || folder.starts_with("~/"),
                    "not the full path of a folder: {folder}"
                );
            }
            folders.join(";")
        }
    })
}

/// Leaves these settings for the panel, together with what waits already, and no others: the owner may
/// change those in darktable meanwhile.
pub fn save_settings(config: &Path, data: &Path, changes: &[(String, String)]) -> Result<()> {
    let (_, mut settings) = both(config, data);
    for (name, value) in changes {
        settings.insert(name.clone(), check(name, value)?);
    }
    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let mut text = format!("{HEADER}\nsaved={}-{nanos}\n", stamp_utc(SystemTime::now()));
    for (name, value) in &settings {
        text += &format!("{name}={value}\n");
    }
    fs::create_dir_all(data).with_context(|| format!("cannot create {}", data.display()))?;
    let file = data.join(SETUP_FILE_NAME);
    crate::install::replace(&file, |new| fs::write(new, &text))
        .with_context(|| format!("cannot write {}", file.display()))
}

/// Saves the owner's key for this AI in its private file.
pub fn save_key(data: &Path, ai: &str, key: &str) -> Result<()> {
    ensure!(KEY_AIS.contains(&ai), "{ai} takes no key");
    let key = key.trim();
    ensure!(
        !key.is_empty() && !key.contains(['\r', '\n']),
        "the key is empty or has a line break"
    );
    let path = data.join(key_file_name(ai));
    new_key_file(&path)?;
    let mut file = fs::OpenOptions::new().write(true).open(&path)?;
    writeln!(file, "{key}").with_context(|| format!("cannot write {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(name: &str, value: &str) -> (String, String) {
        (name.to_owned(), value.to_owned())
    }

    #[test]
    fn a_change_waits_until_the_panel_has_taken_it_and_darktables_file_is_only_read() {
        let dir = tempfile::tempdir().unwrap();
        let (config, data) = (dir.path().join("config"), dir.path().join("data"));
        fs::create_dir(&config).unwrap();
        assert!(read_settings(&config, &data).is_empty());
        let rc = config.join("darktablerc");
        let own = "ui/x=1\nlua/dtpilot/looks=~/looks\nlua/dtpilot/photos=~/a;~/b\n";
        fs::write(&rc, own).unwrap();
        assert_eq!(read_settings(&config, &data)["photos"], "~/a;~/b");

        save_settings(
            &config,
            &data,
            &[set("looks", " ~/new "), set("ai", "claude")],
        )
        .unwrap();
        save_settings(&config, &data, &[set("photos", "~/a; ~/c ;")]).unwrap();
        let now = read_settings(&config, &data);
        assert_eq!(
            (&*now["looks"], &*now["photos"], &*now["ai"]),
            ("~/new", "~/a;~/c", "claude")
        );
        assert_eq!(fs::read_to_string(&rc).unwrap(), own);

        // Taken over; since then darktable's preferences count.
        let text = fs::read_to_string(data.join(SETUP_FILE_NAME)).unwrap();
        let saved = lines(&text)["saved"];
        fs::write(&rc, format!("{own}lua/dtpilot/setup_applied={saved}\n")).unwrap();
        assert_eq!(read_settings(&config, &data)["looks"], "~/looks");
        save_settings(&config, &data, &[set("ai", "ollama")]).unwrap();
        let text = fs::read_to_string(data.join(SETUP_FILE_NAME)).unwrap();
        assert!(!text.contains("looks="), "{text}");
    }

    #[test]
    fn what_the_panel_could_not_use_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        for (name, value) in [
            ("photos", ""),
            ("photos", "Pictures"),
            ("looks", "~/a;~/b"),
            ("looks", "~/a\nprogram=/bad"),
            ("ai", "other"),
            ("hermes_url", "localhost:8642"),
            ("program", "/bin/sh"),
        ] {
            assert!(
                save_settings(dir.path(), dir.path(), &[set(name, value)]).is_err(),
                "{name}={value}"
            );
        }
        assert!(!dir.path().join(SETUP_FILE_NAME).exists());
        save_key(dir.path(), "gemini", " secret\n").unwrap();
        let key = dir.path().join("gemini-key");
        assert_eq!(fs::read_to_string(&key).unwrap(), "secret\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&key).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        assert!(save_key(dir.path(), "openai", " ").is_err());
        assert!(save_key(dir.path(), "claude", "secret").is_err());
    }
}
