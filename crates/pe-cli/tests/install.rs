//! `install.sh` in a home folder of its own, with this build of dtpilot.

// The panel and its installer are for Linux only so far.
#![cfg(target_os = "linux")]

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

fn install(home: &Path, args: &[&str]) -> Output {
    Command::new(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../install.sh"))
        .args(args)
        .env("HOME", home)
        .env("DTPILOT_SKIP_RUNNING_CHECK", "1")
        .output()
        .unwrap()
}

#[test]
fn install_twice_and_uninstall_leave_the_owners_luarc_as_it_was() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    let config = home.join(".config/darktable");
    // This build of dtpilot, a stand-in for the window beside it, and the window of earlier versions.
    let built = tempfile::tempdir().unwrap();
    let program = built.path().join("dtpilot");
    fs::copy(env!("CARGO_BIN_EXE_dtpilot"), &program).unwrap();
    let given = ["--program", program.to_str().unwrap()];
    assert!(!install(home, &given).status.success());
    fs::write(built.path().join("dtpilot-window"), "a window").unwrap();
    fs::create_dir_all(config.join("lua")).unwrap();
    fs::write(config.join("lua/dtpilot_versions.py"), "old").unwrap();
    let own = "-- mine\nrequire \"other\"";
    fs::write(config.join("luarc"), own).unwrap();
    for _ in 0..2 {
        let run = install(home, &given);
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        assert_eq!(
            fs::read_to_string(config.join("luarc")).unwrap(),
            format!("{own}\nrequire \"dtpilot\"\n")
        );
    }
    assert!(home.join(".cargo/bin/dtpilot").is_file());
    assert!(config.join("lua/dtpilot.lua").is_file());
    assert!(home.join(".cargo/bin/dtpilot-window").is_file());
    assert!(!config.join("lua/dtpilot_versions.py").exists());
    assert!(home.join(".local/share/dtpilot/looks").is_dir());
    let backup = fs::read_dir(&config)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.to_string_lossy().contains("luarc.backup-"))
        .unwrap();
    assert_eq!(fs::read_to_string(backup).unwrap(), own);

    assert!(install(home, &["--uninstall"]).status.success());
    assert_eq!(
        fs::read_to_string(config.join("luarc")).unwrap(),
        format!("{own}\n")
    );
    assert!(!config.join("lua/dtpilot.lua").exists());
    assert!(!home.join(".cargo/bin/dtpilot-window").exists());
    assert!(!home.join(".cargo/bin/dtpilot").exists());
    assert!(!install(home, &["--what"]).status.success());
}
