//! `dtpilot mimic` end to end on a short search: a style that reads back as written and scores
//! as the search found (Phase 3's check), previews and pages in the log, inputs untouched.

use std::process::Command;

use pe_testkit::reference_file;

#[test]
fn a_style_is_fitted_written_and_its_score_reproduced() {
    let (Some(reference), Some(raw)) = (
        reference_file("look-references/photo-13.jpg"),
        reference_file("test-raws/photo-07.ARW"),
    ) else {
        return;
    };
    let before = [
        std::fs::read(&reference).unwrap(),
        std::fs::read(&raw).unwrap(),
    ];
    let scratch = tempfile::tempdir().unwrap();
    let out = scratch.path().join("out");
    let run = Command::new(env!("CARGO_BIN_EXE_dtpilot"))
        .arg("mimic")
        .arg(&reference)
        .arg("--raw")
        .arg(&raw)
        .args([
            "--name",
            "Night Alley | test",
            "--max-renders",
            "12",
            "--out",
        ])
        .arg(&out)
        .output()
        .unwrap();
    let text =
        String::from_utf8_lossy(&run.stdout).into_owned() + &String::from_utf8_lossy(&run.stderr);
    assert!(run.status.success(), "{text}");

    let style_path = out.join("Night Alley _ test.dtstyle");
    let style = pe_darktable::Style::load(&style_path).unwrap();
    assert_eq!(style.name, "Night Alley | test");
    let ops: Vec<&str> = style.items.iter().map(|i| i.operation.as_str()).collect();
    // The masked exposure only when it darkens, the color equalizer only when a hue node moved
    // from 1, vignette and grain only when not neutral; in this order.
    let order = ["exposure", "colorequal", "vignette", "grain"];
    let rest: Vec<usize> = ops[2..]
        .iter()
        .map(|op| order.iter().position(|o| o == op).expect(op))
        .collect();
    assert!(
        ops[..2] == ["agx", "colorbalancergb"] && rest.windows(2).all(|w| w[0] < w[1]),
        "{ops:?}"
    );
    if let Some(x) = style.items.iter().find(|i| i.operation == "exposure") {
        assert_eq!(x.multi_priority, 1);
    }

    let m: serde_json::Value =
        serde_json::from_slice(&std::fs::read(out.join("mimic.json")).unwrap()).unwrap();
    let (fitted, written, darktable) = (
        m["fitted_score"].as_f64().unwrap(),
        m["style_score"].as_f64().unwrap(),
        m["darktable_score"].as_f64().unwrap(),
    );
    assert!((fitted - written).abs() < 1e-6, "{fitted} vs {written}");
    assert!(written <= darktable, "{written} vs {darktable}");
    // Each stage may finish its starting simplex past its budget (7 + 1, 2 + 1, 8 + 1, 1 + 1 and
    // 1 + 1 points), and the first stage's result is scored once more.
    assert!(m["evaluations"].as_u64().unwrap() <= 8 + 1 + 3 + 9 + 2 + 2);
    for stage in [
        "highlights_score",
        "color_equalizer_score",
        "vignette_score",
    ] {
        assert!(m[stage].as_f64().is_some(), "{stage}");
    }

    let page = std::fs::read_to_string(out.join("mimic.html")).unwrap();
    assert!(page.contains("same score as the search"), "{page}");
    let log = std::fs::read_to_string(out.join("dtpilot-log.jsonl")).unwrap();
    for f in [
        "Night Alley _ test.dtstyle",
        "mimic.json",
        "mimic.html",
        "previews/reference.jpg",
        "previews/01-import.jpg",
        "previews/01-style.jpg",
    ] {
        assert!(out.join(f).is_file(), "{f} missing");
        assert!(log.contains(f), "{f} not logged");
    }
    assert!(!out.join(".work/mimic").exists());
    assert_eq!(
        [
            std::fs::read(&reference).unwrap(),
            std::fs::read(&raw).unwrap()
        ],
        before
    );
}
