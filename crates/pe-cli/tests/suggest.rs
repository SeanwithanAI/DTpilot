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
        reference_file("test-raws/photo-69.ARW"),
        reference_file("look-references/photo-64.jpg"),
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
