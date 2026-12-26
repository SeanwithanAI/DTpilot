//! `dtpilot classify` with replayed answers: each supported RAW is asked about once, the answers
//! are measured against the rules, ProRAW is skipped, and the input folder is untouched.

use std::process::Command;

use pe_testkit::reference_file;

#[test]
fn the_ai_is_measured_against_the_rules_without_touching_the_photos() {
    let (Some(night), Some(day), Some(dng)) = (
        reference_file("test-raws/photo-51.ARW"),
        reference_file("test-raws/photo-69.ARW"),
        reference_file("test-raws/photo-73.DNG"),
    ) else {
        return;
    };
    let scratch = tempfile::tempdir().unwrap();
    let input = scratch.path().join("in");
    std::fs::create_dir(&input).unwrap();
    // Sorted: a-night, b-day, c ProRAW.
    std::fs::copy(&night, input.join("a-night.ARW")).unwrap();
    std::fs::copy(&day, input.join("b-day.ARW")).unwrap();
    std::fs::copy(&dng, input.join("c.DNG")).unwrap();
    let before: Vec<_> = ["a-night.ARW", "b-day.ARW", "c.DNG"]
        .iter()
        .map(|f| std::fs::read(input.join(f)).unwrap())
        .collect();
    // The mock agrees on the night street and calls the sunny summit low light.
    let answers = scratch.path().join("answers.json");
    std::fs::write(
        &answers,
        r#"[{"lighting": "low_light", "place": "outdoor", "subject": "street", "reason": "Signs lit at night."},
            {"lighting": "low_light", "place": "outdoor", "subject": "landscape", "reason": "Dark."}]"#,
    )
    .unwrap();
    let out = scratch.path().join("out");

    let run = Command::new(env!("CARGO_BIN_EXE_dtpilot"))
        .args(["classify", input.to_str().unwrap(), "--out"])
        .arg(&out)
        .arg("--ai")
        .arg(format!("mock:{}", answers.display()))
        .output()
        .unwrap();
    let text =
        String::from_utf8_lossy(&run.stdout).into_owned() + &String::from_utf8_lossy(&run.stderr);
    assert!(run.status.success(), "{text}");
    assert!(
        text.contains("same  a-night.ARW: rules low light, AI low light"),
        "{text}"
    );
    assert!(
        text.contains("DIFF  b-day.ARW: rules daylight, AI low light"),
        "{text}"
    );
    assert!(text.contains("skip  c.DNG"), "{text}");
    assert!(
        text.contains("same light on 1 of 2 photos (50 %)"),
        "{text}"
    );
    assert!(text.contains("NOT PASSED"), "{text}");

    let c: serde_json::Value =
        serde_json::from_slice(&std::fs::read(out.join("classify.json")).unwrap()).unwrap();
    assert_eq!(c["provider"], "mock");
    assert_eq!(c["photos"][0]["ai"]["subject"], "street");
    assert_eq!(c["photos"][0]["rules"][0], "low_light");
    assert!(c["photos"][2]["ai"].is_null());
    assert!(!out.join(".work/classify").exists());
    let after: Vec<_> = ["a-night.ARW", "b-day.ARW", "c.DNG"]
        .iter()
        .map(|f| std::fs::read(input.join(f)).unwrap())
        .collect();
    assert_eq!(after, before);

    // Without the `ai` feature no network provider exists.
    if !cfg!(feature = "ai") {
        let run = Command::new(env!("CARGO_BIN_EXE_dtpilot"))
            .args(["classify", input.to_str().unwrap(), "--out"])
            .arg(scratch.path().join("out2"))
            .args(["--ai", "ollama"])
            .output()
            .unwrap();
        assert!(!run.status.success());
        assert!(String::from_utf8_lossy(&run.stderr).contains("--features ai"));
    }
}
