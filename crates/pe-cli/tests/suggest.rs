//! `dtpilot suggest` with the real darktable, on a copy: versions with a used style and a look, and
//! what `relearn` makes of a picked one.

use std::fs;
use std::path::Path;
use std::process::Command;

use pe_testkit::reference_file;

fn dtpilot(args: &[&str]) -> (bool, String) {
    let run = Command::new(env!("CARGO_BIN_EXE_dtpilot"))
        .args(args)
        .output()
        .unwrap();
    let text = [run.stdout, run.stderr].concat();
    (
        run.status.success(),
        String::from_utf8_lossy(&text).into_owned(),
    )
}

/// A taste learned from nothing but one styled edit.
const TASTE: &str = r#"{"photos": 1, "edited": 1, "exposure": null, "modules": [], "records": [],
  "styles": [{"style": "Cloudy outdoor warmify", "photos": ["x"],
    "centroid": {"key_ev": 0.0, "dynamic_range_ev": 0.0, "mean_chroma": 0.0, "sky_share": 0.0, "green_share": 0.0, "warm_share": 0.0, "neutral_mired": 0.0}}],
  "white_balance": {"samples": 0, "kept": 0, "median_shift_mired": 0.0, "spread_mired": 0.0}}"#;

#[test]
fn versions_come_with_a_used_style_and_a_look_and_a_picked_one_is_known_to_relearn() {
    let (Some(raw), Some(look), Some(style)) = (
        reference_file("test-raws/photo-20.ARW"),
        reference_file("look-references/photo-01.jpg"),
        reference_file("darktable-styles/Cloudy outdoor warmify.dtstyle"),
    ) else {
        return;
    };
    let scratch = tempfile::tempdir().unwrap();
    let root = pe_core::places::resolve(scratch.path()).unwrap();
    for dir in ["in", "looks", "styles"] {
        fs::create_dir(root.join(dir)).unwrap();
    }
    let copy = root.join("in/a.ARW");
    fs::copy(&raw, &copy).unwrap();
    fs::copy(&look, root.join("looks/Fuji.jpg")).unwrap();
    fs::copy(&style, root.join("styles/warm.dtstyle")).unwrap();
    fs::write(root.join("taste.json"), TASTE).unwrap();
    let s = |p: &str| root.join(p).to_str().unwrap().to_owned();
    let (ok, text) = dtpilot(&[
        "suggest",
        &s("in/a.ARW"),
        "--out",
        &s("runs/versions-1"),
        "--taste",
        &s("taste.json"),
        "--styles",
        &s("styles"),
        "--looks",
        &s("looks"),
        "--look-renders",
        "40",
    ]);
    assert!(ok, "{text}");
    let names: Vec<String> = text
        .lines()
        .filter_map(|l| l.strip_prefix("version: "))
        .map(|j| {
            let v: serde_json::Value = serde_json::from_str(j).unwrap();
            for file in ["picture", "sidecar"] {
                assert!(Path::new(v[file].as_str().unwrap()).is_file());
            }
            v["name"].as_str().unwrap().to_owned()
        })
        .collect();
    assert_eq!(
        names,
        [
            "your usual edit",
            "style: Cloudy outdoor warmify",
            "look: Fuji"
        ],
        "{text}"
    );
    assert!(text.contains("done: 3 versions"), "{text}");
    let pictures =
        [1, 2, 3].map(|n| fs::read(root.join(format!("runs/versions-1/{n}.jpg"))).unwrap());
    assert!(pictures[0] != pictures[1] && pictures[0] != pictures[2]);
    let harmony = [1, 2, 3].map(|n| {
        let text = fs::read_to_string(root.join(format!("runs/versions-1/{n}.xmp"))).unwrap();
        text.contains("operation=\"colorharmonizer\"")
    });
    assert_eq!(harmony, [true, true, false]);
    assert_eq!(fs::read(&raw).unwrap(), fs::read(&copy).unwrap());
    assert_eq!(fs::read_dir(root.join("in")).unwrap().count(), 1);

    // A picked version left as it is teaches nothing; one with a look says why.
    for n in [2, 3] {
        fs::copy(
            root.join(format!("runs/versions-1/{n}.xmp")),
            root.join(format!("in/a_0{n}.ARW.xmp")),
        )
        .unwrap();
    }
    let (_, text) = dtpilot(&[
        "relearn",
        "--from",
        &s("in"),
        "--runs",
        &s("runs"),
        "--out",
        &s("data"),
    ]);
    assert!(!text.contains("your own edit"), "{text}");
    assert!(text.contains("found 0 graded photos"), "{text}");
}

fn settings(brightness: i32, warmth: i32) -> serde_json::Value {
    serde_json::json!({
        "brightness": brightness, "contrast": 0, "black_point": 40, "color_strength": brightness,
        "warmth": warmth, "shadow_tint": "blue", "shadow_tint_amount": 30, "highlight_tint": "orange",
        "highlight_tint_amount": 20, "reason": format!("Darker by {brightness}, «как раньше».")
    })
}

/// With the real darktable and scripted answers: what is made for a feeling, and what is not.
#[test]
fn a_feeling_gives_three_strengths_with_reasons_that_teach_nothing_and_failures_give_none() {
    let Some(raw) = reference_file("test-raws/photo-20.ARW") else {
        return;
    };
    let scratch = tempfile::tempdir().unwrap();
    let root = pe_core::places::resolve(scratch.path()).unwrap();
    for dir in ["in", "runs"] {
        fs::create_dir(root.join(dir)).unwrap();
    }
    let copy = root.join("in/a.ARW");
    fs::copy(&raw, &copy).unwrap();
    // An edit the owner has already.
    fs::write(root.join("in/a.ARW.xmp"), "the owner's own edit").unwrap();
    fs::write(root.join("taste.json"), TASTE).unwrap();
    let s = |p: &str| root.join(p).to_str().unwrap().to_owned();
    let feeling = r#"--feeling=-- "moody" & 'soft' $(x); 懐かしい 🌙"#;
    let run = |out: &str, answers: serde_json::Value| {
        let file = format!("{}.json", s(out).replace("feeling", "answers"));
        fs::write(&file, answers.to_string()).unwrap();
        let (ok, text) = dtpilot(&[
            "suggest",
            &s("in/a.ARW"),
            "--out",
            &s(out),
            "--taste",
            &s("taste.json"),
            feeling,
            "--ai",
            &format!("mock:{file}"),
        ]);
        let made: Vec<serde_json::Value> = text
            .lines()
            .filter_map(|l| l.strip_prefix("version: "))
            .map(|j| serde_json::from_str(j).unwrap())
            .collect();
        (ok, text, made)
    };
    let names = |made: &[serde_json::Value]| -> Vec<String> {
        made.iter()
            .map(|v| v["name"].as_str().unwrap().to_owned())
            .collect()
    };

    let good = serde_json::json!({"subtle": settings(-20, 20), "medium": settings(-45, 45), "strong": settings(-80, 80)});
    // The medium one breaks a limit, then the AI has nothing more to say.
    let mut wild = good.clone();
    wild["medium"]["warmth"] = 101.into();
    let left = serde_json::json!({"subtle": good["subtle"], "strong": good["strong"]});
    let (all, some, none) = std::thread::scope(|scope| {
        let all = scope.spawn(|| run("runs/feeling-1", serde_json::json!([good, good])));
        let some = scope.spawn(|| run("runs/feeling-2", serde_json::json!([wild, left])));
        let none = scope.spawn(|| run("runs/feeling-3", serde_json::json!(["I would darken it"])));
        (
            all.join().unwrap(),
            some.join().unwrap(),
            none.join().unwrap(),
        )
    });
    let (ok, text, made) = all;
    assert!(ok, "{text}");
    assert_eq!(
        names(&made),
        ["your usual edit", "subtle", "medium", "strong"],
        "{text}"
    );
    assert_eq!(made[0].get("reason"), None);
    assert_eq!(made[3]["reason"], "Darker by -80, «как раньше».");
    for version in &made {
        for file in ["picture", "sidecar"] {
            assert!(Path::new(version[file].as_str().unwrap()).is_file());
        }
    }
    assert!(!root.join("runs/feeling-1/.work/feeling").exists());

    let (ok, text, made) = some;
    assert!(ok, "{text}");
    assert_eq!(names(&made), ["your usual edit", "subtle", "strong"]);
    assert!(text.contains("left out: medium: the AI's settings are not usable: warmth 101"));
    let (ok, text, made) = none;
    assert!(!ok && names(&made) == ["your usual edit"], "{text}");
    assert!(
        text.contains("rror: no version for this feeling: "),
        "{text}"
    );
    assert!(!root.join("runs/feeling-3/2.xmp").exists());

    // Nothing of the owner's changed.
    assert_eq!(fs::read(&raw).unwrap(), fs::read(&copy).unwrap());
    assert_eq!(
        fs::read(root.join("in/a.ARW.xmp")).unwrap(),
        b"the owner's own edit"
    );
    assert_eq!(fs::read_dir(root.join("in")).unwrap().count(), 2);

    // Picked and changed so much that the usual edit is nearer than any version, it still teaches
    // nothing.
    let sidecar = |run: &str, n: u32| root.join(format!("runs/{run}/{n}.xmp"));
    fs::remove_file(root.join("in/a.ARW.xmp")).unwrap();
    fs::copy(sidecar("feeling-1", 4), root.join("in/a_01.ARW.xmp")).unwrap();
    fs::remove_file(sidecar("feeling-1", 4)).unwrap();
    fs::copy(sidecar("feeling-1", 3), sidecar("feeling-1", 4)).unwrap();
    for other in ["feeling-2", "feeling-3"] {
        fs::remove_dir_all(root.join("runs").join(other)).unwrap();
    }
    let (_, text) = dtpilot(&[
        "relearn",
        "--from",
        &s("in"),
        "--runs",
        &s("runs"),
        "--out",
        &s("data"),
    ]);
    assert!(text.contains("for a feeling"), "{text}");
    assert!(text.contains("found 0 graded photos"), "{text}");
}

#[test]
fn a_feeling_needs_an_ai_and_an_ai_a_feeling() {
    let refused = |more: &[&str], why: &str| {
        let (ok, text) = dtpilot(&[&["suggest", "/none.ARW", "--out", "/none"], more].concat());
        assert!(!ok && text.contains(why), "{text}");
    };
    refused(&["--feeling=calm"], "--ai");
    refused(&["--ai=mock:/none"], "--feeling");
    refused(&["--feeling=calm", "--ai=mock:/none"], "mock answers");
    let empty = tempfile::NamedTempFile::new().unwrap();
    fs::write(empty.path(), "[]").unwrap();
    let ai = format!("--ai=mock:{}", empty.path().display());
    refused(&["--feeling=  ", &ai], "type a feeling first");
    refused(&["--feeling=a\nb", &ai], "one line of text");
}
