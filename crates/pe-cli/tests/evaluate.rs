//! `dtpilot evaluate` on the six edited examples under reference/edited-examples: every edit is
//! compared, the renders are in the log, and the examples are untouched.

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
fn every_past_edit_is_compared_without_touching_it() {
    let Some(raw) = reference_file("edited-examples/photo-22.ARW") else {
        return;
    };
    let folder = raw.parent().unwrap();
    let library = folder.parent().unwrap().join("darktable-styles");
    let before = listing(folder);
    let scratch = tempfile::tempdir().unwrap();
    let out = scratch.path().join("out");
    // A small library for `--try-styles`: the owner's most-used style (the baseline) and two more.
    let styles = scratch.path().join("styles");
    std::fs::create_dir(&styles).unwrap();
    for name in [
        "Cloudy outdoor warmify.dtstyle",
        "Chrome It!.dtstyle",
        "Basic Adjustments - No Colour Zones.dtstyle",
    ] {
        std::fs::copy(library.join(name), styles.join(name)).unwrap();
    }

    let run = Command::new(env!("CARGO_BIN_EXE_dtpilot"))
        .args(["evaluate", folder.to_str().unwrap(), "--out"])
        .arg(&out)
        .arg("--styles")
        .arg(&styles)
        .args(["--try-styles", "2"])
        .output()
        .unwrap();
    let text =
        String::from_utf8_lossy(&run.stdout).into_owned() + &String::from_utf8_lossy(&run.stderr);
    assert!(run.status.success(), "{text}");
    assert!(
        text.contains("mean CIEDE2000 to your edits over 6 photos"),
        "{text}"
    );

    let e: serde_json::Value =
        serde_json::from_slice(&std::fs::read(out.join("evaluation.json")).unwrap()).unwrap();
    let photos = e["photos"].as_array().unwrap();
    assert_eq!(photos.len(), 6);
    let log = std::fs::read_to_string(out.join("dtpilot-log.jsonl")).unwrap();
    for p in photos {
        assert!(p["skipped"].is_null(), "{p}");
        for which in ["dtpilot", "no_style"] {
            let d = p[which]["mean_delta_e"].as_f64().unwrap();
            assert!(d > 0.0 && d < 60.0, "{which}: {d}");
            let preview = p[which]["preview"].as_str().unwrap();
            assert!(out.join(preview).is_file());
            assert!(log.contains(preview), "{preview} not logged");
        }
        let yours = p["owner_preview"].as_str().unwrap();
        assert!(log.contains(yours), "{yours} not logged");
    }
    let page = std::fs::read_to_string(out.join("evaluation.html")).unwrap();
    for p in photos {
        let name = p["sidecar"].as_str().unwrap();
        assert!(page.contains(name), "{name} missing from the page");
    }
    // Two styles shortlisted from the three, best first, and a best style tried on each photo.
    let shortlist = e["shortlist"].as_array().unwrap();
    assert_eq!(shortlist.len(), 2, "{shortlist:?}");
    assert!(shortlist[0]["mean_delta_e"].as_f64() <= shortlist[1]["mean_delta_e"].as_f64());
    let names: Vec<&str> = shortlist
        .iter()
        .map(|s| s["style"].as_str().unwrap())
        .collect();
    for p in photos {
        let best = &p["best_style"];
        assert!(names.contains(&best["style"].as_str().unwrap()), "{p}");
        assert!(best["mean_delta_e"].as_f64().unwrap() > 0.0);
        assert_eq!(p["style_tries"].as_array().unwrap().len(), 2, "{p}");
    }
    assert!(
        text.contains("with the best of 2 shortlisted styles"),
        "{text}"
    );
    // Working files are gone, the examples untouched.
    assert!(!out.join(".work/evaluate").exists());
    assert_eq!(listing(folder), before);
}
