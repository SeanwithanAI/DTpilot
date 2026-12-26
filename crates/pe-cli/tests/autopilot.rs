//! `dtpilot autopilot` on a copy of a test RAW in a subfolder: a sidecar in the mirrored place,
//! decisions.json, previews and the report, the log, flags, and the input folder untouched.

use std::path::Path;
use std::process::Command;

use pe_testkit::reference_file;

fn dtpilot(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_dtpilot"))
        .args(args)
        .output()
        .unwrap()
}

fn text(o: &std::process::Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr)
}

fn fingerprints(dir: &Path) -> Vec<(String, Vec<u8>, std::time::SystemTime)> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                stack.push(p);
            } else {
                let m = std::fs::metadata(&p).unwrap();
                out.push((
                    p.display().to_string(),
                    std::fs::read(&p).unwrap(),
                    m.modified().unwrap(),
                ));
            }
        }
    }
    out.sort();
    out
}

#[test]
fn a_sidecar_is_written_in_the_mirrored_place_and_inputs_stay_as_they_were() {
    let (Some(raw), Some(dng)) = (
        reference_file("test-raws/photo-69.ARW"),
        reference_file("test-raws/photo-73.DNG"),
    ) else {
        return;
    };
    let scratch = tempfile::tempdir().unwrap();
    let input = scratch.path().join("in");
    let sub = input.join("trip/mountain");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::copy(&raw, sub.join("photo-69.ARW")).unwrap();
    std::fs::copy(&dng, input.join("photo-73.DNG")).unwrap();
    // An existing edit next to the RAW: it must be flagged and left alone.
    std::fs::write(sub.join("photo-69.ARW.xmp"), "<x:xmpmeta/>").unwrap();
    let styles = scratch.path().join("styles");
    std::fs::create_dir(&styles).unwrap();
    let before = fingerprints(&input);
    let out = scratch.path().join("out");

    let run = dtpilot(&[
        "autopilot",
        input.to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
        "--styles",
        styles.to_str().unwrap(),
    ]);
    let report = text(&run);
    assert!(run.status.success(), "{report}");
    assert!(report.contains("no --taste given"), "{report}");
    assert!(report.contains("skip  photo-73.DNG"), "{report}");
    assert!(report.contains("1 sidecars written"), "{report}");

    let sidecar = out.join("trip/mountain/photo-69.ARW.xmp");
    let xmp = std::fs::read_to_string(&sidecar).unwrap();
    let parsed = pe_darktable::Sidecar::parse(&xmp).unwrap();
    // Last comes the color harmony: darktable's auto rule and hue, gently.
    let harmony = parsed.history.last().unwrap();
    assert_eq!(harmony.operation, "colorharmonizer");
    assert!(harmony.enabled);
    let pull = harmony.decode().unwrap().number("pull_strength").unwrap();
    assert!((pull - 0.2).abs() < 1e-6);
    let last = &parsed.history[parsed.history.len() - 2];
    assert_eq!(last.operation, "exposure");
    // darktable's +0.7 applied; the camera's -0.3 EV compensation is in the slider.
    assert!((last.decode().unwrap().number("exposure").unwrap() - 0.4).abs() < 1e-5);
    assert!(xmp.contains("dtpilot|autopilot"));

    let decisions: serde_json::Value =
        serde_json::from_slice(&std::fs::read(out.join("decisions.json")).unwrap()).unwrap();
    assert_eq!(
        decisions["folder"],
        pe_core::places::resolve(&input).unwrap().to_str().unwrap()
    );
    let list = decisions["photos"].as_array().unwrap();
    assert_eq!(list.len(), 2);
    let fuji = list
        .iter()
        .find(|d| d["raw"] == "trip/mountain/photo-69.ARW")
        .unwrap();
    assert_eq!(fuji["sha256"].as_str().unwrap().len(), 64);
    assert_eq!(fuji["harmony"]["pull_strength"], 0.2);
    assert!(report.contains(" harmony, confidence"), "{report}");
    assert!(
        fuji["decision"]["flags"]
            .to_string()
            .contains("already has a sidecar"),
        "{fuji}"
    );
    let log = std::fs::read_to_string(out.join("dtpilot-log.jsonl")).unwrap();
    assert!(
        log.contains("\"path\":\"trip/mountain/photo-69.ARW.xmp\""),
        "{log}"
    );

    // Previews: rendered by darktable-cli, JPEG, logged; none for the skipped DNG.
    let previews = &fuji["previews"];
    assert_eq!(
        previews["before"],
        "previews/trip/mountain/Mt_Fuji-Top-1-5-26_ARW-before.jpg"
    );
    for which in ["before", "after"] {
        let relative = previews[which].as_str().unwrap();
        let bytes = std::fs::read(out.join(relative)).unwrap();
        assert_eq!(&bytes[..3], [0xFF, 0xD8, 0xFF], "{relative} is not a JPEG");
        assert!(
            log.contains(&format!("\"path\":\"{relative}\"")) && log.contains("darktable-cli"),
            "{relative} not in the log: {log}"
        );
    }
    let dng = list.iter().find(|d| d["raw"] == "photo-73.DNG").unwrap();
    assert!(dng["previews"].is_null());

    // The report: written, logged, every photo listed, previews linked relatively.
    let html = std::fs::read_to_string(out.join("report.html")).unwrap();
    assert!(log.contains("\"path\":\"report.html\""), "{log}");
    assert!(report.contains("report.html"), "{report}");
    assert!(html.contains("trip/mountain/photo-69.ARW"));
    assert!(html.contains("<li>photo-73.DNG: skipped:"), "{html}");
    assert!(html.contains("src=\"previews/trip/mountain/Mt_Fuji-Top-1-5-26_ARW-after.jpg\""));
    assert!(html.contains("already has a sidecar"));
    assert!(html.contains("darktable reads sidecars only on"));
    assert!(!html.contains("http://") && !html.contains("https://"));

    // Every file in the output folder is in the log.
    for (path, _, _) in fingerprints(&out) {
        let relative = Path::new(&path)
            .strip_prefix(&out)
            .unwrap()
            .display()
            .to_string();
        if relative != "dtpilot-log.jsonl" {
            assert!(
                log.contains(&format!("\"path\":\"{relative}\"")),
                "{relative} is not in the log"
            );
        }
    }

    // Only the analysis cache stays in the work area.
    let work: Vec<_> = std::fs::read_dir(out.join(".work"))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(work, ["analysis"]);

    assert_eq!(fingerprints(&input), before, "the input folder changed");

    // An output folder inside the photos is refused, and nothing is created there.
    let inside = input.join("out");
    let refused = dtpilot(&[
        "autopilot",
        input.to_str().unwrap(),
        "--out",
        inside.to_str().unwrap(),
    ]);
    assert!(!refused.status.success());
    assert!(!inside.exists());
}

/// `--look`: the photo's tone and color move toward the reference's look; the sidecar carries the
/// look entries on top of dtpilot's edit, and the report and decisions.json say how close it got.
#[test]
fn look_matching_moves_the_photo_toward_the_reference() {
    let (Some(raw), Some(reference)) = (
        reference_file("test-raws/photo-51.ARW"),
        reference_file("look-references/photo-45.jpg"),
    ) else {
        return;
    };
    let scratch = tempfile::tempdir().unwrap();
    let input = scratch.path().join("in");
    std::fs::create_dir(&input).unwrap();
    std::fs::copy(&raw, input.join("Night-Alley.ARW")).unwrap();
    let refs = scratch.path().join("refs");
    std::fs::create_dir(&refs).unwrap();
    let look = refs.join("neon-street.jpg");
    std::fs::copy(&reference, &look).unwrap();
    let styles = scratch.path().join("styles");
    std::fs::create_dir(&styles).unwrap();
    let before = (fingerprints(&input), fingerprints(&refs));
    let out = scratch.path().join("out");

    let run = dtpilot(&[
        "autopilot",
        input.to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
        "--styles",
        styles.to_str().unwrap(),
        "--look",
        look.to_str().unwrap(),
        "--look-strength",
        "1",
        "--look-renders",
        "24",
    ]);
    let report = text(&run);
    assert!(run.status.success(), "{report}");
    assert!(report.contains("look distance"), "{report}");

    let decisions: serde_json::Value =
        serde_json::from_slice(&std::fs::read(out.join("decisions.json")).unwrap()).unwrap();
    let l = &decisions["photos"][0]["look"];
    let (b, a) = (l["before"].as_f64().unwrap(), l["after"].as_f64().unwrap());
    assert!(a < b, "the look search did not get closer: {b} → {a}");
    // The target keeps the edit's contrast, so it is not the reference; the result is near it.
    assert!(l["to_target"].as_f64().unwrap() < b, "{l}");
    // The budget (each stage may finish its last step), the edit's own render and the final one.
    assert!(l["renders"].as_u64().unwrap() <= 24 + 2 + 2, "{l}");
    assert!(!l["changes"].as_array().unwrap().is_empty(), "{l}");

    // The look's entries are on top of dtpilot's edit, tagged.
    let xmp = std::fs::read_to_string(out.join("Night-Alley.ARW.xmp")).unwrap();
    assert!(xmp.contains("dtpilot|look"));
    assert!(
        !xmp.contains("colorharmonizer,") && !xmp.contains("operation=\"colorharmonizer\""),
        "a look aims at its reference's own colors"
    );
    let parsed = pe_darktable::Sidecar::parse(&xmp).unwrap();
    let ops: Vec<&str> = parsed
        .history
        .iter()
        .map(|h| h.operation.as_str())
        .collect();
    assert!(
        ops.iter().filter(|o| **o == "agx").count() >= 2
            || ops.iter().filter(|o| **o == "colorbalancergb").count() >= 1,
        "{ops:?}"
    );
    let page = std::fs::read_to_string(out.join("report.html")).unwrap();
    assert!(page.contains("<dt>Look</dt><dd>toward neon-street.jpg at strength 1.00"));
    assert!(!out.join(".work/look").exists());
    assert_eq!((fingerprints(&input), fingerprints(&refs)), before);
}

/// `--looks` with the AI's scenes (replayed answers): the night street gets the night street's
/// look, the train gets none, and the references are read only.
#[test]
fn each_photo_gets_the_look_of_its_scene_or_none() {
    let (Some(night), Some(train), Some(street), Some(fuji)) = (
        reference_file("test-raws/photo-51.ARW"),
        reference_file("test-raws/photo-67.ARW"),
        reference_file("look-references/photo-45.jpg"),
        reference_file("look-references/photo-64.jpg"),
    ) else {
        return;
    };
    let scratch = tempfile::tempdir().unwrap();
    let [input, refs, styles] = ["in", "refs", "styles"].map(|d| {
        let dir = scratch.path().join(d);
        std::fs::create_dir(&dir).unwrap();
        dir
    });
    std::fs::copy(&night, input.join("a-night.ARW")).unwrap();
    std::fs::copy(&train, input.join("b-train.ARW")).unwrap();
    std::fs::copy(&fuji, refs.join("a-fuji.jpg")).unwrap();
    std::fs::copy(&street, refs.join("b-neon-street.jpg")).unwrap();
    // The references are asked about first, then each photo's scene and its review.
    let answers = scratch.path().join("answers.json");
    std::fs::write(
        &answers,
        r#"[{"lighting": "daylight", "place": "outdoor", "subject": "landscape", "reason": "A summit."},
            {"lighting": "low_light", "place": "outdoor", "subject": "street", "reason": "An alley."},
            {"lighting": "low_light", "place": "outdoor", "subject": "street", "reason": "An alley."},
            {"issue": "too_dark", "note": "The left wall."},
            {"lighting": "daylight", "place": "outdoor", "subject": "vehicle", "reason": "A train."},
            {"issue": "none", "note": ""}]"#,
    )
    .unwrap();
    let before = (fingerprints(&input), fingerprints(&refs));
    let out = scratch.path().join("out");

    let run = dtpilot(&[
        "autopilot",
        input.to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
        "--styles",
        styles.to_str().unwrap(),
        "--looks",
        refs.to_str().unwrap(),
        "--ai",
        &format!("mock:{}", answers.display()),
        "--look-renders",
        "24",
        "--review",
    ]);
    let report = text(&run);
    assert!(run.status.success(), "{report}");
    let decisions: serde_json::Value =
        serde_json::from_slice(&std::fs::read(out.join("decisions.json")).unwrap()).unwrap();
    let (night, train) = (&decisions["photos"][0], &decisions["photos"][1]);
    assert_eq!(night["look_pick"]["by"], "ai");
    assert!(
        night["look"]["reference"]
            .as_str()
            .unwrap()
            .ends_with("b-neon-street.jpg"),
        "{night}"
    );
    assert!(train["look_pick"]["reference"].is_null(), "{train}");
    assert!(train["look"].is_null());
    let xmp = |name: &str| std::fs::read_to_string(out.join(name)).unwrap();
    assert!(xmp("a-night.ARW.xmp").contains("dtpilot|look"));
    assert!(!xmp("b-train.ARW.xmp").contains("dtpilot|look"));
    let page = xmp("report.html");
    assert!(page.contains("<dt>Look picked</dt><dd>b-neon-street.jpg (by the AI"));
    assert!(page.contains("<dt>Look picked</dt><dd>none (by the AI"));
    assert_eq!(night["review"]["findings"][0]["issue"], "too_dark");
    assert!(page.contains("<strong>too dark</strong>: The left wall."));
    assert!(page.contains("nothing wrong found"));
    assert!(!out.join(".work/classify").exists() && !out.join(".work/look").exists());
    assert_eq!((fingerprints(&input), fingerprints(&refs)), before);
}

#[test]
fn the_closest_look_dims_lights_and_moves_the_blues_and_changes_no_input() {
    let (Some(raw), Some(reference)) = (
        reference_file("test-raws/photo-45.ARW"),
        reference_file("look-references/photo-45.jpg"),
    ) else {
        return;
    };
    let scratch = tempfile::tempdir().unwrap();
    let [input, refs, styles] = ["in", "refs", "styles"].map(|d| {
        let dir = scratch.path().join(d);
        std::fs::create_dir(&dir).unwrap();
        dir
    });
    std::fs::copy(&raw, input.join("a.ARW")).unwrap();
    std::fs::copy(&reference, refs.join("night.jpg")).unwrap();
    let before = (fingerprints(&input), fingerprints(&refs));
    let out = scratch.path().join("out");
    let run = dtpilot(&[
        "autopilot",
        input.to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
        "--styles",
        styles.to_str().unwrap(),
        "--look",
        refs.join("night.jpg").to_str().unwrap(),
        "--look-closest",
        "--look-renders",
        "40",
    ]);
    assert!(run.status.success(), "{}", text(&run));
    let decisions: serde_json::Value =
        serde_json::from_slice(&std::fs::read(out.join("decisions.json")).unwrap()).unwrap();
    let look = &decisions["photos"][0]["look"];
    assert_eq!(look["strength"], 1.0);
    assert!(
        // The fewest renders allowed, without a taste: 0.65 of the distance is left. The full search
        // is checked by eye.
        look["after"].as_f64().unwrap() < 0.7 * look["before"].as_f64().unwrap(),
        "{look}"
    );
    let changes = look["changes"].to_string();
    assert!(changes.contains("behind a brightness mask"), "{changes}");
    assert!(changes.contains("color equalizer hue"), "{changes}");
    // darktable reads the written edit: the masked exposure is a second instance.
    let xmp = std::fs::read_to_string(out.join("a.ARW.xmp")).unwrap();
    let modules = pe_darktable::Sidecar::parse(&xmp).unwrap().modules();
    let lights = modules
        .iter()
        .find(|m| m.operation == "exposure" && m.multi_priority == 1)
        .unwrap();
    assert!(lights.decode().unwrap().number("exposure").unwrap() < 0.0);
    assert_eq!((fingerprints(&input), fingerprints(&refs)), before);
}
