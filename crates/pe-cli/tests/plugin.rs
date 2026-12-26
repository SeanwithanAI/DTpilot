//! The darktable plugin (`plugins/darktable/dtpilot.lua`) run by Lua against a stand-in for darktable's
//! API: with a fake dtpilot for its own logic, and with the real one on a copy of a test RAW.

// The panel and its installer are for Linux only so far.
#![cfg(target_os = "linux")]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use pe_testkit::reference_file;

/// Writes the sidecar of each `--only` photo except DNGs, or fails or hangs if asked to.
/// What the panel needs to start it (`dtpilot job` and so on) the real dtpilot does.
const FAKE: &str = r#"#!/bin/sh
here=$(dirname "$0")
case "$1" in job|looks|make-folder|key-file) exec "$here/real-dtpilot" "$@";; esac
[ -f "$here/fail" ] && { echo "error: it broke" >&2; exit 1; }
[ -f "$here/refuse" ] && {
  stat -c %a "$HOME/.local/share/dtpilot/hermes-key" > "$here/mode"; cat "$HOME/.local/share/dtpilot/hermes-key" > "$here/key"
  echo "error: Hermes: the key was not accepted by x" >&2; exit 1; }
[ -f "$here/hang" ] && { sleep 30 & echo $! > "$here/child"; wait; }
[ "$1" = relearn ] && { echo "$*" > "$here/args"; echo 'not reachable now: /x'; echo 'result: closer now'; exit 0; }
shift 2; out=$2; mkdir -p "$out"
for a in "$@"; do case "$a" in --only=*.ARW) echo x > "$out/${a#--only=}.xmp";; esac; done
"#;

/// A taste learned from nothing: darktable's defaults, no styles.
const TASTE: &str = r#"{"photos": 0, "edited": 0, "exposure": null, "styles": [], "modules": [], "records": [],
  "white_balance": {"samples": 0, "kept": 0, "median_shift_mired": 0.0, "spread_mired": 0.0}}"#;

fn scratch() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    for name in ["in", "in it's", "looks", "styles"] {
        fs::create_dir(dir.path().join(name)).unwrap();
    }
    fs::write(dir.path().join("looks/a ref.jpg"), "x").unwrap();
    fs::write(dir.path().join("taste.json"), "{}").unwrap();
    let fake = dir.path().join("fake-dtpilot");
    fs::write(&fake, FAKE).unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    let real = env!("CARGO_BIN_EXE_dtpilot");
    std::os::unix::fs::symlink(real, dir.path().join("real-dtpilot")).unwrap();
    (dir, fake)
}

fn lua(scenario: &str, scratch: &Path, program: &Path) {
    // The real dtpilot needs the real darktable config (read only); the others get a home of
    // their own.
    let home = match scenario {
        "real" => PathBuf::from(std::env::var_os("HOME").unwrap()),
        _ => scratch.to_path_buf(),
    };
    let plugin = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/darktable");
    let run = Command::new("lua")
        .arg(plugin.join("test.lua"))
        .args([&plugin, Path::new(scenario), scratch, program])
        .env("HOME", home)
        .output()
        .expect("lua (a dependency of darktable) is needed");
    assert!(
        run.status.success(),
        "{scenario}: {}{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
}

#[test]
fn the_panel_refuses_other_versions_says_what_uses_ai_and_checks_its_settings() {
    for scenario in ["unsupported", "options", "missing"] {
        let (dir, fake) = scratch();
        lua(scenario, dir.path(), &fake);
        assert!(
            !dir.path().join("runs dir").exists(),
            "{scenario} ran dtpilot"
        );
    }
}

#[test]
fn results_go_on_duplicates_and_a_failed_run_makes_none() {
    let (dir, fake) = scratch();
    lua("run", dir.path(), &fake);
    let (dir, fake) = scratch();
    fs::write(dir.path().join("fail"), "").unwrap();
    lua("fail", dir.path(), &fake);
}

/// Only how commands are written for Windows; nothing is started.
#[test]
fn commands_survive_the_windows_shell() {
    let (dir, fake) = scratch();
    fs::write(dir.path().join("taste.json"), TASTE).unwrap();
    lua("windows", dir.path(), &fake);
}

#[test]
fn picked_versions_go_on_duplicates() {
    let (dir, fake) = scratch();
    lua("suggest", dir.path(), &fake);
}

#[test]
fn a_typed_feeling_reaches_dtpilot_word_for_word() {
    let (dir, fake) = scratch();
    lua("feeling", dir.path(), &fake);
    assert!(!dir.path().join("x").exists() && !Path::new("x").exists());
}

#[test]
fn the_learn_button_learns_from_every_folder_and_goes_back() {
    let (dir, fake) = scratch();
    lua("learn", dir.path(), &fake);
}

#[test]
fn the_setup_windows_choices_are_taken_over_once() {
    let (dir, fake) = scratch();
    let data = dir.path().join(".local/share/dtpilot");
    fs::create_dir_all(&data).unwrap();
    // `program` is not one of them.
    let text = "dtpilot settings 1\nsaved=1-2\nai=claude\nphotos=/nas;/more\nprogram=/bad\n";
    fs::write(data.join("setup-settings"), text).unwrap();
    lua("setup", dir.path(), &fake);
}

#[test]
fn keys_are_asked_for_and_kept_private() {
    let (dir, fake) = scratch();
    fs::write(dir.path().join("refuse"), "").unwrap();
    lua("hermes", dir.path(), &fake);
    let read = |name: &str| fs::read_to_string(dir.path().join(name)).unwrap();
    assert_eq!(read("mode").trim(), "600");
    assert_eq!(read("key").trim(), "s3cret");
    let data = dir.path().join(".local/share/dtpilot");
    assert!(!data.join("hermes-key").exists());
    let openai = data.join("openai-key");
    assert_eq!(fs::read_to_string(&openai).unwrap().trim(), "for openai");
    assert_eq!(
        fs::metadata(openai).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

#[test]
fn cancelling_stops_dtpilot_and_what_it_started() {
    let (dir, fake) = scratch();
    fs::write(dir.path().join("hang"), "").unwrap();
    lua("cancel", dir.path(), &fake);
    let child = fs::read_to_string(dir.path().join("child")).unwrap();
    let stat = fs::read_to_string(format!("/proc/{}/stat", child.trim())).unwrap_or_default();
    assert!(
        stat.is_empty() || stat.contains(") Z "),
        "still running: {stat}"
    );
}

#[test]
fn the_real_dtpilot_accepts_the_plugins_command() {
    let Some(raw) = reference_file("test-raws/photo-20.ARW") else {
        return;
    };
    let (dir, _) = scratch();
    let copy = dir.path().join("in/a.ARW");
    fs::copy(&raw, &copy).unwrap();
    fs::write(dir.path().join("in/other.ARW"), "not selected, not a RAW").unwrap();
    fs::write(dir.path().join("taste.json"), TASTE).unwrap();
    lua("real", dir.path(), Path::new(env!("CARGO_BIN_EXE_dtpilot")));
    assert_eq!(fs::read(&raw).unwrap(), fs::read(&copy).unwrap());
    assert_eq!(fs::read_dir(dir.path().join("in")).unwrap().count(), 2);
}
