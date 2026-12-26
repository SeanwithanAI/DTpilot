//! The `dtpilot` program, run as a user would run it, on the darktable files under `reference/`
//! (the `.dtstyle` and `.xmp` files there are text and committed to git).

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::SystemTime;

use pe_testkit::{reference_path, reference_present};
use sha2::{Digest, Sha256};

fn dtpilot(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_dtpilot"))
        .args(args)
        .output()
        .unwrap()
}

fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn reference(relative: &str) -> PathBuf {
    reference_path(relative)
}

fn s(path: &Path) -> &str {
    path.to_str().unwrap()
}

fn fingerprint(path: &Path) -> (String, SystemTime) {
    (
        Sha256::digest(std::fs::read(path).unwrap())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
        std::fs::metadata(path).unwrap().modified().unwrap(),
    )
}

#[test]
fn inspect_shows_a_styles_modules_and_settings() {
    if !reference_present() {
        return;
    }
    let style = reference("darktable-styles/Cloudy outdoor warmify.dtstyle");
    let output = dtpilot(&["inspect", s(&style)]);
    assert!(output.status.success(), "{}", text(&output));
    let out = text(&output);
    assert!(
        out.contains("darktable style \"Cloudy outdoor warmify\", 4 modules"),
        "{out}"
    );
    for module in ["filmic v", "shadhi v", "colisa v1", "colorcorrection v1"] {
        assert!(out.contains(&format!("  {module}")), "{module}: {out}");
    }
    // colisa v1 is three floats: contrast, brightness, saturation.
    assert!(out.contains("contrast = 0.07"), "{out}");
}

#[test]
fn inspect_respects_the_history_end_point_and_leaves_the_file_alone() {
    if !reference_present() {
        return;
    }
    let xmp = reference("edited-examples/photo-23.ARW.xmp");
    let before = fingerprint(&xmp);
    let output = dtpilot(&["inspect", s(&xmp)]);
    assert!(output.status.success(), "{}", text(&output));
    let out = text(&output);
    assert!(
        out.contains("54 history steps, end point 52 (2 later steps ignored)"),
        "{out}"
    );
    assert!(out.contains("modules in effect:"), "{out}");
    assert!(out.contains("  crop v"), "{out}");

    let whole = text(&dtpilot(&["inspect", "--history", s(&xmp)]));
    let steps = |t: &str| {
        t.lines()
            .filter(|l| l.starts_with("  ") && !l.starts_with("      "))
            .count()
    };
    assert_eq!(steps(&whole), 54, "{whole}");
    assert!(steps(&out) < 54);
    assert_eq!(fingerprint(&xmp), before, "inspect changed its input");
}

#[test]
fn long_lists_are_cut_short_unless_full_is_given() {
    if !reference_present() {
        return;
    }
    let xmp = reference("edited-examples/photo-22.ARW.xmp");
    let short = text(&dtpilot(&["inspect", s(&xmp)]));
    let full = text(&dtpilot(&["inspect", "--full", s(&xmp)]));
    assert!(short.contains(" in all]"), "{short}");
    assert!(!full.contains(" in all]"));
    assert!(full.len() > short.len());
}

#[test]
fn an_unknown_module_version_is_refused() {
    if !reference_present() {
        return;
    }
    let folder = tempfile::tempdir().unwrap();
    let original =
        std::fs::read_to_string(reference("darktable-styles/Cloudy outdoor warmify.dtstyle"))
            .unwrap();
    let changed = original.replacen(
        "<module>1</module><operation>colisa</operation>",
        "<module>99</module><operation>colisa</operation>",
        1,
    );
    assert_ne!(changed, original);
    let style = folder.path().join("future.dtstyle");
    std::fs::write(&style, changed).unwrap();
    let output = dtpilot(&["inspect", s(&style)]);
    assert!(!output.status.success());
    assert!(
        text(&output).contains("no layout for darktable module colisa version 99"),
        "{}",
        text(&output)
    );
}

#[test]
fn a_missing_file_is_an_error() {
    let output = dtpilot(&["inspect", "/nonexistent/photo.ARW.xmp"]);
    assert!(!output.status.success());
    assert!(text(&output).contains("error:"), "{}", text(&output));
}
