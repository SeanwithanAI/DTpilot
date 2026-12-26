//! The fine-tuning loop: autopilot, apply, the owner changes one photo in darktable (simulated by
//! one more history entry, as darktable appends), then `dtpilot learn`: the changed photo is
//! learned from, the unchanged one is not, and `dtpilot taste` skips dtpilot's sidecars.

use std::path::Path;
use std::process::Command;

use pe_darktable::{HistoryItem, Sidecar, Value, layouts};
use pe_testkit::reference_file;

fn dtpilot(args: &[&str]) -> (bool, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_dtpilot"))
        .args(args)
        .output()
        .unwrap();
    (
        o.status.success(),
        String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr),
    )
}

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

/// The owner's fine-tune: exposure set to `ev` by one more history entry.
fn fine_tune(sidecar: &Path, ev: f32) {
    let text = std::fs::read_to_string(sidecar).unwrap();
    let parsed = Sidecar::parse(&text).unwrap();
    let exposure = parsed
        .modules()
        .into_iter()
        .find(|m| m.operation == "exposure" && m.multi_priority == 0)
        .unwrap();
    let mut fields = exposure.decode().unwrap();
    fields
        .0
        .iter_mut()
        .find(|(n, _)| n == "exposure")
        .unwrap()
        .1 = Value::Float(ev);
    let entry = HistoryItem {
        params: layouts()
            .encode_params_onto(
                "exposure",
                exposure.version,
                Some(&exposure.params),
                &fields,
            )
            .unwrap(),
        ..exposure
    };
    let mut document = pe_darktable::xmpdoc::Document::parse(&text).unwrap();
    pe_darktable::write::append_history(&mut document, &[entry]).unwrap();
    std::fs::write(sidecar, document.to_xml()).unwrap();
}

#[test]
fn only_the_photos_the_owner_changed_are_learned_from() {
    let (Some(fuji), Some(dsc), Some(example)) = (
        reference_file("test-raws/photo-20.ARW"),
        reference_file("test-raws/photo-07.ARW"),
        reference_file("edited-examples/photo-22.ARW"),
    ) else {
        return;
    };
    let examples = example.parent().unwrap();
    let before = listing(examples);
    let scratch = tempfile::tempdir().unwrap();
    let root = pe_core::places::resolve(scratch.path()).unwrap();
    let photos = root.join("photos");
    std::fs::create_dir_all(&photos).unwrap();
    std::fs::copy(&fuji, photos.join("Fuji.ARW")).unwrap();
    std::fs::copy(&dsc, photos.join("Street.ARW")).unwrap();
    let (run, learned) = (root.join("run"), root.join("learned"));
    let s = |p: &Path| p.to_str().unwrap().to_owned();

    let (ok, text) = dtpilot(&["autopilot", &s(&photos), "--out", &s(&run)]);
    assert!(ok, "{text}");
    let (ok, text) = dtpilot(&["apply", "--out", &s(&run), "--confirm"]);
    assert!(ok, "{text}");
    fine_tune(&photos.join("Fuji.ARW.xmp"), -0.5);

    // `taste` on the photos skips dtpilot's sidecars, so it has nothing to learn from.
    let (ok, text) = dtpilot(&["taste", &s(&photos), "--out", &s(&root.join("t"))]);
    assert!(ok, "{text}");
    assert!(text.contains("skipped 2 sidecars dtpilot wrote"), "{text}");

    let (ok, text) = dtpilot(&[
        "learn",
        &s(&run),
        "--taste-from",
        &s(examples),
        "--out",
        &s(&learned),
    ]);
    assert!(ok, "{text}");
    assert!(text.contains("Fuji.ARW: changed: learned from"), "{text}");
    assert!(text.contains("exposure: exposure "), "{text}");
    assert!(
        text.contains("Street.ARW: unchanged: not learned from"),
        "{text}"
    );
    assert!(
        text.contains("taste learned from 6 of your edits")
            && text.contains("and 1 photos you changed"),
        "{text}"
    );
    let taste: serde_json::Value =
        serde_json::from_slice(&std::fs::read(learned.join("taste.json")).unwrap()).unwrap();
    assert_eq!(taste["photos"], 7);
    let sidecars: Vec<&str> = taste["records"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["sidecar"].as_str().unwrap())
        .collect();
    assert!(sidecars.contains(&"Fuji.ARW.xmp"), "{sidecars:?}");
    assert!(!sidecars.contains(&"Street.ARW.xmp"), "{sidecars:?}");
    let page = std::fs::read_to_string(learned.join("learn.html")).unwrap();
    assert!(page.contains("Fuji.ARW") && page.contains("Street.ARW"));
    let log = std::fs::read_to_string(learned.join("dtpilot-log.jsonl")).unwrap();
    for f in ["taste.json", "learn.json", "learn.html"] {
        assert!(log.contains(f), "{f} not logged");
    }
    assert_eq!(listing(examples), before);
}
