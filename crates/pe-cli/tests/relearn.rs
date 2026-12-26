//! The panel's "learn from my changes" from start to end, on copies: the owner's own edits, a
//! fine-tuned duplicate of a dtpilot result, an untouched one, a photo that went away, and undo.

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
fn it_learns_from_edits_and_changed_duplicates_and_remembers_photos_that_went_away() {
    let (Some(fuji), Some(street), Some(example)) = (
        reference_file("test-raws/photo-69.ARW"),
        reference_file("test-raws/photo-70.ARW"),
        reference_file("edited-examples/photo-63.ARW"),
    ) else {
        return;
    };
    let scratch = tempfile::tempdir().unwrap();
    let root = pe_core::places::resolve(scratch.path()).unwrap();
    let [photos, archive, runs, out] = ["photos", "archive", "runs", "data"].map(|d| root.join(d));
    for dir in [&photos, &archive, &runs] {
        std::fs::create_dir(dir).unwrap();
    }
    // Three of the owner's edits, two of them in the archive.
    let mut edits: Vec<_> = std::fs::read_dir(example.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "ARW"))
        .collect();
    edits.sort();
    for (i, raw) in edits.iter().take(3).enumerate() {
        let to = if i == 0 { &photos } else { &archive };
        for file in [raw.clone(), raw.with_extension("ARW.xmp")] {
            std::fs::copy(&file, to.join(file.file_name().unwrap())).unwrap();
        }
    }
    let s = |p: &Path| p.to_str().unwrap().to_owned();
    // As the panel does it: the used styles are inside the output folder.
    let styles = out.join("runs/used-styles");
    std::fs::create_dir_all(&styles).unwrap();
    let relearn = || {
        dtpilot(&[
            "relearn",
            "--from",
            &s(&photos),
            "--from",
            &s(&archive),
            "--runs",
            &s(&runs),
            "--out",
            &s(&out),
            "--styles",
            &s(&styles),
        ])
    };
    let taste = || std::fs::read(out.join("taste.json")).unwrap();

    let before = (listing(&photos), listing(&archive));
    let (ok, text) = relearn();
    assert!(ok, "{text}");
    assert!(
        text.contains("result: learned your style from 3 photos"),
        "{text}"
    );
    let (ok, text) = relearn();
    assert!(ok && text.contains("result: nothing new"), "{text}");
    assert_eq!((listing(&photos), listing(&archive)), before);
    let first = taste();

    // Two results of the panel on duplicates: one fine-tuned, one left as it was.
    std::fs::copy(&fuji, photos.join("Fuji.ARW")).unwrap();
    std::fs::copy(&street, photos.join("Street.ARW")).unwrap();
    let run = runs.join("1");
    let (ok, text) = dtpilot(&[
        "autopilot",
        &s(&photos),
        "--only=Fuji.ARW",
        "--only=Street.ARW",
        "--out",
        &s(&run),
    ]);
    assert!(ok, "{text}");
    for name in ["Fuji", "Street"] {
        let to = photos.join(format!("{name}_01.ARW.xmp"));
        std::fs::copy(run.join(format!("{name}.ARW.xmp")), to).unwrap();
    }
    fine_tune(&photos.join("Fuji_01.ARW.xmp"), -0.5);
    // The archive is offline: an empty mount point.
    let away = root.join("offline");
    std::fs::rename(&archive, &away).unwrap();
    std::fs::create_dir(&archive).unwrap();

    let before = (listing(&photos), listing(&runs.join("1")));
    let (ok, text) = relearn();
    assert!(ok, "{text}");
    assert!(
        text.contains("new: Fuji_01.ARW.xmp: exposure: exposure "),
        "{text}"
    );
    assert!(!text.contains("Street"), "{text}");
    assert!(
        text.contains("no edits in ") && text.contains("2 photos were not found now"),
        "{text}"
    );
    let page = std::fs::read_to_string(out.join("learned.html")).unwrap();
    assert!(
        page.contains("4 photos you graded") && page.contains("Fuji_01.ARW.xmp (new)"),
        "{page}"
    );
    // The style changes only when it is closer, and then the old one is kept.
    let changed = text.contains("is now in use");
    assert!(changed || text.contains("the old one stays"), "{text}");
    assert!(text.contains("result: read 4 edits, 1 new: "), "{text}");
    assert_eq!(taste() != first, changed);
    assert_eq!((listing(&photos), listing(&runs.join("1"))), before);

    let undo = || dtpilot(&["relearn", "--undo", "--out", &s(&out)]);
    if changed {
        let second = taste();
        let (ok, text) = undo();
        assert!(
            ok && text.contains("earlier style is in use again"),
            "{text}"
        );
        assert_eq!(taste(), first);
        std::thread::sleep(std::time::Duration::from_millis(1100));
        assert!(undo().0);
        assert_eq!(taste(), second);
    } else {
        let (ok, text) = undo();
        assert!(!ok && text.contains("no earlier style"), "{text}");
    }
}

/// The owner tidies up while it learns: a photo and its sidecar get another name and folder.
#[test]
fn a_photo_moved_while_it_learns_does_not_stop_it() {
    let Some(example) = reference_file("edited-examples/photo-63.ARW") else {
        return;
    };
    let scratch = tempfile::tempdir().unwrap();
    let root = pe_core::places::resolve(scratch.path()).unwrap();
    let [photos, done, out] = ["photos", "done", "data"].map(|d| root.join(d));
    for dir in [&photos, &done] {
        std::fs::create_dir(dir).unwrap();
    }
    let mut edits: Vec<_> = std::fs::read_dir(example.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "ARW"))
        .collect();
    edits.sort();
    let mut copies = Vec::new();
    for raw in edits.iter().take(3) {
        for file in [raw.clone(), raw.with_extension("ARW.xmp")] {
            std::fs::copy(&file, photos.join(file.file_name().unwrap())).unwrap();
        }
        let copy = photos.join(raw.file_name().unwrap());
        copies.push((pe_output::sha256_file(&copy).unwrap(), copy));
    }
    // Measured in this order: the first is moved while the others still wait.
    copies.sort();
    let (sha, first) = copies[0].clone();
    let mut child = Command::new(env!("CARGO_BIN_EXE_dtpilot"))
        .args(["relearn", "--beside-darktable", "--from"])
        .arg(&photos)
        .arg("--from")
        .arg(&done)
        .arg("--out")
        .arg(&out)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let measured = out.join(format!(".work/analysis/{sha}.json"));
    while !measured.exists() && child.try_wait().unwrap().is_none() {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    for ending in ["ARW", "ARW.xmp"] {
        let to = done.join(format!("Finished.{ending}"));
        std::fs::rename(first.with_extension(ending), to).unwrap();
    }
    let run = child.wait_with_output().unwrap();
    let text =
        String::from_utf8_lossy(&run.stdout).into_owned() + &String::from_utf8_lossy(&run.stderr);
    assert!(run.status.success(), "{text}");
    assert!(
        text.contains("1 photos were moved or removed during the run"),
        "{text}"
    );
    assert!(
        text.contains("result: learned your style from 3 photos"),
        "{text}"
    );

    // Found again under its new name, and not taken for a new edit.
    let (ok, text) = dtpilot(&[
        "relearn",
        "--beside-darktable",
        "--from",
        photos.to_str().unwrap(),
        "--from",
        done.to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
    ]);
    assert!(ok && text.contains("result: nothing new"), "{text}");
    assert!(!text.contains("not found now"), "{text}");
}
