//! `dtpilot taste` on the six edited examples under reference/edited-examples (RAW + sidecar),
//! with darktable doing the measurement renders.

use std::path::Path;
use std::process::Command;

use pe_testkit::reference_file;

fn listing(dir: &Path) -> Vec<(String, u64, std::time::SystemTime)> {
    let mut out: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| {
            let e = e.unwrap();
            let m = e.metadata().unwrap();
            (
                e.file_name().to_string_lossy().into_owned(),
                m.len(),
                m.modified().unwrap(),
            )
        })
        .collect();
    out.sort();
    out
}

#[test]
fn taste_is_learned_from_the_edited_examples_without_touching_them() {
    // Needs the RAWs (ignored by git); skips loudly without them, fails under the author's full checks.
    let Some(raw) = reference_file("edited-examples/photo-63.ARW") else {
        return;
    };
    let folder = raw.parent().unwrap();
    let before = listing(folder);
    let scratch = tempfile::tempdir().unwrap();
    let out = scratch.path().join("out");

    let run = |out: &Path| {
        Command::new(env!("CARGO_BIN_EXE_dtpilot"))
            .args([
                "taste",
                folder.to_str().unwrap(),
                "--out",
                out.to_str().unwrap(),
            ])
            .output()
            .unwrap()
    };
    let first = run(&out);
    let text = String::from_utf8_lossy(&first.stdout).into_owned()
        + &String::from_utf8_lossy(&first.stderr);
    assert!(first.status.success(), "{text}");
    assert!(text.contains("6 sidecars, 6 edited"), "{text}");
    assert!(
        text.contains("film emulation|Kodak Elite color 400"),
        "{text}"
    );

    let taste: serde_json::Value =
        serde_json::from_slice(&std::fs::read(out.join("taste.json")).unwrap()).unwrap();
    assert_eq!(taste["photos"], 6);
    assert_eq!(taste["exposure"]["samples"], 6);
    let log = std::fs::read_to_string(out.join("dtpilot-log.jsonl")).unwrap();
    assert!(
        log.lines().any(|l| l.contains("\"path\":\"taste.json\"")),
        "{log}"
    );
    // Six cached analyses and nothing else in the work area.
    let cache = out.join(".work/analysis");
    assert_eq!(std::fs::read_dir(&cache).unwrap().count(), 6);
    assert_eq!(
        listing(&out.join(".work"))
            .iter()
            .map(|e| e.0.clone())
            .collect::<Vec<_>>(),
        ["analysis"]
    );

    // A rerun reads the cache and backs up the old taste.json before replacing it.
    let second = run(&out);
    assert!(second.status.success());
    let backups: Vec<_> = std::fs::read_dir(&out)
        .unwrap()
        .filter_map(|e| {
            let name = e.unwrap().file_name().to_string_lossy().into_owned();
            name.starts_with("backup-").then_some(name)
        })
        .collect();
    assert_eq!(backups.len(), 1, "{backups:?}");
    assert!(out.join(&backups[0]).join("taste.json").is_file());

    // The examples folder is exactly as it was: same files, sizes and times.
    assert_eq!(listing(folder), before);
}

#[test]
fn taste_refuses_an_output_folder_inside_the_photos() {
    let Some(raw) = reference_file("edited-examples/photo-63.ARW") else {
        return;
    };
    let folder = raw.parent().unwrap();
    let inside = folder.join("dtpilot-out");
    let output = Command::new(env!("CARGO_BIN_EXE_dtpilot"))
        .args([
            "taste",
            folder.to_str().unwrap(),
            "--out",
            inside.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(!inside.exists());
}
