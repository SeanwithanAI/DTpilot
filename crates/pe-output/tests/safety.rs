//! The output folder rules: nothing is written outside it, only allowed file types, existing files are
//! backed up first, and everything is logged.

use std::fs;
#[cfg(unix)]
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use pe_output::{InputSnapshot, LOG_NAME, Output, Placement};
use serde_json::Value;

fn log_entries(out: &Output) -> Vec<Value> {
    fs::read_to_string(out.root().join(LOG_NAME))
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn error_text<T>(result: anyhow::Result<T>) -> String {
    match result {
        Ok(_) => panic!("expected a refusal"),
        Err(error) => format!("{error:#}"),
    }
}

/// Every file under a folder, relative to it.
fn tree(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(current) = pending.pop() {
        for entry in fs::read_dir(&current).unwrap() {
            let path = entry.unwrap().path();
            if fs::symlink_metadata(&path).unwrap().is_dir() {
                pending.push(path);
            } else {
                out.push(path.strip_prefix(dir).unwrap().to_path_buf());
            }
        }
    }
    out.sort();
    out
}

#[test]
fn deliverables_are_written_and_logged_with_their_checksum() {
    let dir = tempfile::tempdir().unwrap();
    let out = Output::open(&dir.path().join("out"), &[]).unwrap();
    let path = out.write("DSC0001.ARW.xmp", b"<x:xmpmeta/>").unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"<x:xmpmeta/>");
    out.write("previews/DSC0001.jpg", b"jpeg").unwrap();

    let log = log_entries(&out);
    let writes: Vec<&Value> = log.iter().filter(|e| e["action"] == "write").collect();
    assert_eq!(writes.len(), 2);
    assert_eq!(writes[0]["path"], "DSC0001.ARW.xmp");
    assert_eq!(writes[0]["bytes"], 12);
    assert_eq!(writes[0]["sha256"].as_str().unwrap().len(), 64);
    assert!(
        log.iter()
            .any(|e| e["action"] == "mkdir" && e["path"] == "previews")
    );
    assert!(
        log.iter()
            .all(|e| e["time"].as_str().unwrap().ends_with('Z'))
    );
    // No temporary files are left behind.
    assert_eq!(
        tree(out.root()),
        [
            PathBuf::from("DSC0001.ARW.xmp"),
            PathBuf::from(LOG_NAME),
            PathBuf::from("previews/DSC0001.jpg")
        ]
    );
}

#[test]
fn paths_that_leave_the_folder_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let out = Output::open(&dir.path().join("out"), &[]).unwrap();
    let outside = dir.path().join("outside.xmp");
    for bad in [
        "../outside.xmp",
        "a/../../outside.xmp",
        "./a.xmp",
        "",
        outside.to_str().unwrap(),
    ] {
        let text = error_text(out.write(bad, b"x"));
        assert!(
            text.contains("plain relative path") || text.contains("empty path"),
            "{bad}: {text}"
        );
    }
    assert!(!outside.exists());
}

#[cfg(unix)]
#[test]
fn symbolic_links_are_never_followed() {
    let dir = tempfile::tempdir().unwrap();
    let photos = dir.path().join("photos");
    fs::create_dir(&photos).unwrap();
    let root = dir.path().join("out");
    let out = Output::open(&root, &[]).unwrap();

    // A link to a folder outside, used as a subfolder.
    symlink(&photos, root.join("linked")).unwrap();
    let text = error_text(out.write("linked/DSC0001.ARW.xmp", b"x"));
    assert!(text.contains("symbolic link"), "{text}");

    // A link where the file itself would go.
    symlink(photos.join("DSC0002.ARW.xmp"), root.join("DSC0002.ARW.xmp")).unwrap();
    let text = error_text(out.write("DSC0002.ARW.xmp", b"x"));
    assert!(text.contains("not a plain file"), "{text}");

    assert_eq!(fs::read_dir(&photos).unwrap().count(), 0);

    // The output folder itself may not be a link.
    let linked_root = dir.path().join("out-link");
    symlink(&photos, &linked_root).unwrap();
    let text = error_text(Output::open(&linked_root, &[]));
    assert!(text.contains("symbolic link"), "{text}");
}

#[test]
fn only_allowed_file_types_are_written() {
    let dir = tempfile::tempdir().unwrap();
    let out = Output::open(&dir.path().join("out"), &[]).unwrap();
    for ok in [
        "a.ARW.xmp",
        "Look.dtstyle",
        "look.cube",
        "p.jpg",
        "p.JPEG",
        "p.png",
        "report.html",
        "report.json",
    ] {
        out.write(ok, b"x")
            .unwrap_or_else(|e| panic!("{ok}: {e:#}"));
    }
    for bad in [
        "photo.ARW",
        "photo.DNG",
        "p.tif",
        "script.sh",
        "noextension",
        "data.db",
    ] {
        let text = error_text(out.write(bad, b"x"));
        assert!(text.contains("does not write"), "{bad}: {text}");
    }
    for reserved in [LOG_NAME, ".work/x.json", "backup-20260101-000000/a.xmp"] {
        let text = error_text(out.write(reserved, b"x"));
        assert!(
            text.contains("reserved") || text.contains("does not write"),
            "{reserved}: {text}"
        );
    }
}

#[test]
fn an_existing_file_is_backed_up_before_it_is_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("out");
    let out = Output::open(&root, &[]).unwrap();
    out.write("sub/DSC0001.ARW.xmp", b"first").unwrap();
    out.write("sub/DSC0001.ARW.xmp", b"second").unwrap();
    assert_eq!(
        fs::read(root.join("sub/DSC0001.ARW.xmp")).unwrap(),
        b"second"
    );
    let backup = out.backup_dir().join("sub/DSC0001.ARW.xmp");
    assert_eq!(fs::read(&backup).unwrap(), b"first");
    let log = log_entries(&out);
    let entry = log.iter().find(|e| e["action"] == "backup").unwrap();
    assert_eq!(entry["path"], "sub/DSC0001.ARW.xmp");
    assert!(entry["to"].as_str().unwrap().starts_with("backup-"));

    // A file put there by someone else is backed up the same way, and the log only grows.
    fs::write(root.join("mine.xmp"), b"owner's").unwrap();
    let before = fs::read_to_string(root.join(LOG_NAME)).unwrap();
    let out = Output::open(&root, &[]).unwrap();
    out.write("mine.xmp", b"new").unwrap();
    let after = fs::read_to_string(root.join(LOG_NAME)).unwrap();
    assert!(after.starts_with(&before), "the log was rewritten");
    assert_eq!(
        fs::read(out.backup_dir().join("mine.xmp")).unwrap(),
        b"owner's"
    );
}

#[test]
fn the_output_folder_may_not_overlap_the_photos_or_darktables_config() {
    let dir = tempfile::tempdir().unwrap();
    let photos = dir.path().join("photos");
    fs::create_dir_all(photos.join("2026")).unwrap();
    for root in [
        photos.clone(),
        photos.join("2026"),
        photos.join("new-out"),
        dir.path().to_path_buf(),
    ] {
        let text = error_text(Output::open(&root, std::slice::from_ref(&photos)));
        assert!(
            text.contains("overlaps the protected folder"),
            "{root:?}: {text}"
        );
    }
    assert!(
        !photos.join("new-out").exists()
            || fs::read_dir(photos.join("new-out")).unwrap().count() == 0
    );
    Output::open(&dir.path().join("out"), std::slice::from_ref(&photos)).unwrap();
}

#[test]
fn work_files_stay_in_the_work_folder_and_are_logged() {
    let dir = tempfile::tempdir().unwrap();
    let out = Output::open(&dir.path().join("out"), &[]).unwrap();
    let work = out.work_dir("darktable-config").unwrap();
    assert!(work.starts_with(out.root().join(".work")));
    fs::write(work.join("darktablerc"), b"a=b").unwrap();
    fs::create_dir(work.join("styles")).unwrap();
    fs::write(work.join("styles/x.dtstyle"), b"s").unwrap();
    assert_eq!(out.record_work("darktable-config").unwrap(), 2);
    out.remove_work("darktable-config").unwrap();
    assert!(!work.exists());
    let log = log_entries(&out);
    let removed: Vec<String> = log
        .iter()
        .filter(|e| e["action"] == "remove")
        .map(|e| e["path"].as_str().unwrap().replace('\\', "/"))
        .collect();
    assert_eq!(
        removed,
        [
            ".work/darktable-config/darktablerc",
            ".work/darktable-config/styles/x.dtstyle"
        ]
    );
    assert!(error_text(out.work_dir("../escape")).contains("plain relative path"));

    // Working files of any type, replaced in place and logged.
    let cache = out.write_work("analysis/abc.json", b"{}").unwrap();
    out.write_work("analysis/abc.json", b"{\"a\":1}").unwrap();
    assert_eq!(fs::read(&cache).unwrap(), b"{\"a\":1}");
    assert!(cache.starts_with(out.root().join(".work")));
    assert!(error_text(out.write_work("../../escape.json", b"x")).contains("plain relative path"));
}

#[test]
fn reserved_paths_for_darktable_renders_are_checked_and_recorded() {
    let dir = tempfile::tempdir().unwrap();
    let out = Output::open(&dir.path().join("out"), &[]).unwrap();
    let path = out.reserve("previews/a_after.jpg").unwrap();
    assert!(!path.exists());
    fs::write(&path, b"jpeg from darktable").unwrap();
    out.record("previews/a_after.jpg").unwrap();
    assert!(error_text(out.reserve("previews/a.tif")).contains("does not write"));
    let log = log_entries(&out);
    assert!(
        log.iter()
            .any(|e| e["path"] == "previews/a_after.jpg" && e["by"] == "darktable-cli")
    );
}

#[test]
fn an_input_snapshot_notices_changes_and_new_files_next_to_inputs() {
    let dir = tempfile::tempdir().unwrap();
    let raw = dir.path().join("DSC0001.ARW");
    fs::write(&raw, b"raw bytes").unwrap();
    let snapshot = InputSnapshot::take(std::slice::from_ref(&raw)).unwrap();
    snapshot.verify().unwrap();

    fs::write(dir.path().join("DSC0001.ARW.xmp"), b"x").unwrap();
    let text = error_text(snapshot.verify());
    assert!(text.contains("file appeared next to the inputs"), "{text}");
    fs::remove_file(dir.path().join("DSC0001.ARW.xmp")).unwrap();

    fs::write(&raw, b"raw bytez").unwrap();
    let text = error_text(snapshot.verify());
    assert!(
        text.contains("content changed") || text.contains("modification time changed"),
        "{text}"
    );

    // Same bytes, new modification time.
    fs::write(&raw, b"raw bytes").unwrap();
    let file = fs::File::options().write(true).open(&raw).unwrap();
    file.set_modified(std::time::SystemTime::UNIX_EPOCH)
        .unwrap();
    let text = error_text(snapshot.verify());
    assert!(text.contains("modification time changed"), "{text}");
}

/// A photo folder with one RAW, and an output folder holding a sidecar for it.
fn placing_setup() -> (tempfile::TempDir, PathBuf, Output) {
    let dir = tempfile::tempdir().unwrap();
    let photos = pe_core::places::resolve(dir.path()).unwrap().join("photos");
    fs::create_dir_all(photos.join("trip")).unwrap();
    let raw = photos.join("trip/DSC0001.ARW");
    fs::write(&raw, b"raw bytes").unwrap();
    let out = Output::open(&dir.path().join("out"), std::slice::from_ref(&photos)).unwrap();
    out.write("trip/DSC0001.ARW.xmp", b"dtpilot's sidecar")
        .unwrap();
    (dir, raw, out)
}

#[test]
fn a_sidecar_is_placed_next_to_its_photo_and_an_existing_one_kept_unless_asked() {
    let (_dir, raw, out) = placing_setup();
    let sidecar = Path::new("trip/DSC0001.ARW.xmp");
    let name = Path::new("trip/DSC0001.ARW");
    let target = raw.with_file_name("DSC0001.ARW.xmp");
    let snapshot = InputSnapshot::take(std::slice::from_ref(&raw)).unwrap();

    // The owner's own sidecar is kept by default.
    fs::write(&target, b"owner's edit").unwrap();
    assert_eq!(
        out.place_sidecar(sidecar, &raw, name, false).unwrap(),
        Placement::KeptExisting
    );
    assert_eq!(fs::read(&target).unwrap(), b"owner's edit");

    // Asked to replace: backed up into the output folder first.
    let Placement::Replaced { backup } = out.place_sidecar(sidecar, &raw, name, true).unwrap()
    else {
        panic!("expected a replacement");
    };
    assert_eq!(fs::read(&target).unwrap(), b"dtpilot's sidecar");
    assert!(backup.ends_with("replaced-next-to-photos/trip/DSC0001.ARW.xmp"));
    assert_eq!(fs::read(out.root().join(&backup)).unwrap(), b"owner's edit");
    assert_eq!(
        out.place_sidecar(sidecar, &raw, name, true).unwrap(),
        Placement::AlreadyThere
    );

    // Nothing else appeared next to the photo, the photo is unchanged, everything is logged.
    let listing: Vec<_> = fs::read_dir(raw.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    assert_eq!(listing, ["DSC0001.ARW", "DSC0001.ARW.xmp"]);
    assert!(error_text(snapshot.verify()).contains("file appeared"));
    snapshot
        .verify_allowing(std::slice::from_ref(&target))
        .unwrap();
    let log = log_entries(&out);
    assert!(
        log.iter()
            .any(|e| e["action"] == "backup" && e["path"] == target.to_string_lossy().as_ref())
    );
    assert!(log.iter().any(|e| e["action"] == "place"
        && e["path"] == target.to_string_lossy().as_ref()
        && e["replaced"] == true));

    // A fresh photo gets the sidecar written.
    fs::remove_file(&target).unwrap();
    assert_eq!(
        out.place_sidecar(sidecar, &raw, name, false).unwrap(),
        Placement::Placed
    );
}

#[test]
fn placing_refuses_other_files_and_relative_photos() {
    let (_dir, raw, out) = placing_setup();
    let name = Path::new("trip/DSC0001.ARW");
    out.write("decisions.json", b"{}").unwrap();
    assert!(
        error_text(out.place_sidecar(Path::new("decisions.json"), &raw, name, false))
            .contains("only sidecars")
    );
    assert!(
        error_text(out.place_sidecar(Path::new("../x.xmp"), &raw, name, false)).contains("plain")
    );
    let sidecar = Path::new("trip/DSC0001.ARW.xmp");
    assert!(
        error_text(out.place_sidecar(sidecar, Path::new("photos/trip/DSC0001.ARW"), name, false))
            .contains("absolute")
    );
}

#[cfg(unix)]
#[test]
fn placing_never_goes_through_a_link() {
    let (dir, raw, out) = placing_setup();
    let name = Path::new("trip/DSC0001.ARW");
    let sidecar = Path::new("trip/DSC0001.ARW.xmp");
    // A photo reached through a symbolic link.
    let link = pe_core::places::resolve(dir.path()).unwrap().join("link");
    symlink(raw.parent().unwrap(), &link).unwrap();
    assert!(
        error_text(out.place_sidecar(sidecar, &link.join("DSC0001.ARW"), name, false))
            .contains("symbolic link")
    );
    // A symbolic link where the sidecar would go is never written through.
    let target = raw.with_file_name("DSC0001.ARW.xmp");
    let elsewhere = dir.path().join("elsewhere.xmp");
    fs::write(&elsewhere, b"not a sidecar").unwrap();
    symlink(&elsewhere, &target).unwrap();
    assert!(error_text(out.place_sidecar(sidecar, &raw, name, true)).contains("not a plain file"));
    assert_eq!(fs::read(&elsewhere).unwrap(), b"not a sidecar");
    // A sidecar in the output folder reached through a symbolic link.
    symlink(out.root().join("trip"), out.root().join("via")).unwrap();
    fs::remove_file(&target).unwrap();
    assert!(
        error_text(out.place_sidecar(Path::new("via/DSC0001.ARW.xmp"), &raw, name, false))
            .contains("symbolic link")
    );
    assert!(!target.exists());
}
