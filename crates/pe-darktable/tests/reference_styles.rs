//! Every style and edit sidecar under `reference/` parses, and every parameter blob in them
//! decodes. These files are text and committed, so the test always runs.

mod common;

use common::comparable;
use std::path::PathBuf;

use pe_darktable::{HistoryItem, Sidecar, Style};
use pe_testkit::{reference_path, reference_present};

fn files_in(folder: &str, extension: &str) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(reference_path(folder))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == extension))
        .collect();
    files.sort();
    files
}

fn decode_all(items: &[HistoryItem], context: &str) {
    for item in items {
        item.decode()
            .unwrap_or_else(|e| panic!("{context}: {}: {e:#}", item.label()));
        item.decode_blend()
            .unwrap_or_else(|e| panic!("{context}: {} blending: {e:#}", item.label()));
        item.blending()
            .unwrap_or_else(|e| panic!("{context}: {} blending: {e:#}", item.label()));
    }
}

#[test]
fn all_241_styles_parse_and_every_blob_decodes() {
    if !reference_present() {
        return;
    }
    let mut styles = files_in("darktable-styles", "dtstyle");
    styles.extend(files_in("darktable-styles/not-in-library", "dtstyle"));
    assert_eq!(styles.len(), 241);
    let mut items = 0;
    for path in &styles {
        let style = Style::load(path).unwrap_or_else(|e| panic!("{e:#}"));
        assert!(!style.name.is_empty(), "{}", path.display());
        assert!(!style.items.is_empty(), "{}", path.display());
        decode_all(&style.items, &style.name);
        items += style.items.len();
    }
    assert_eq!(items, 697);

    // One of the owner's styles.
    // `|` in a style name is `_` in its file name.
    let own = Style::load(&reference_path(
        "darktable-styles/By Me _ Landscape Cool Colors.dtstyle",
    ))
    .unwrap();
    assert_eq!(own.name, "By Me | Landscape Cool Colors");
    assert!(own.items.iter().any(|i| i.operation == "agx"));
}

#[test]
fn every_edit_sidecar_parses_and_decodes() {
    if !reference_present() {
        return;
    }
    let sidecars = files_in("edited-examples", "xmp");
    assert_eq!(sidecars.len(), 6);
    for path in &sidecars {
        let sidecar = Sidecar::load(path).unwrap_or_else(|e| panic!("{e:#}"));
        decode_all(&sidecar.history, &path.display().to_string());
        assert!(!sidecar.modules().is_empty());
    }
}

#[test]
fn history_end_52_ignores_the_two_later_steps() {
    if !reference_present() {
        return;
    }
    let path = reference_path("edited-examples/photo-23.ARW.xmp");
    let sidecar = Sidecar::load(&path).unwrap();
    assert_eq!((sidecar.history.len(), sidecar.history_end), (54, 52));
    let ignored = &sidecar.history[52..];
    let ignored_ops: Vec<&str> = ignored.iter().map(|i| i.operation.as_str()).collect();
    assert_eq!(ignored_ops, ["colorchecker", "tonecurve"]);

    let modules = sidecar.modules();
    for later in ignored {
        let state = modules
            .iter()
            .find(|m| m.operation == later.operation && m.multi_priority == later.multi_priority)
            .expect("the module was also used before history_end");
        // The state in effect is the last entry before the end, not the ignored one.
        let in_effect = sidecar
            .active()
            .iter()
            .rev()
            .find(|i| i.operation == later.operation && i.multi_priority == later.multi_priority)
            .unwrap();
        assert_eq!(state, in_effect);
        assert!(state.num < 52);
    }
    // In this file the two ignored steps repeat steps 42 and 43 exactly, apart from their
    // number, so the picture is the same either way. Moving the end shows they are now taken.
    let nums = |s: &Sidecar| -> Vec<u32> {
        s.modules()
            .iter()
            .filter(|m| m.operation == "colorchecker" || m.operation == "tonecurve")
            .map(|m| m.num)
            .collect()
    };
    assert_eq!(nums(&sidecar), [42, 43]);
    let mut everything = sidecar.clone();
    everything.history_end = 54;
    assert_eq!(nums(&everything), [52, 53]);

    // Pipeline order: darktable's raw stage comes before the tone mapper.
    let position = |op: &str| modules.iter().position(|m| m.operation == op).unwrap();
    assert!(position("rawprepare") < position("exposure"));
    assert!(position("exposure") < position("agx"));
}

#[test]
fn darktable_writes_the_import_history_of_a_copy_and_leaves_the_original_alone() {
    let Some(raw) = pe_testkit::reference_file("test-raws/photo-20.ARW") else {
        return;
    };
    let Ok(darktable) = pe_darktable::runner::Darktable::from_environment() else {
        eprintln!("SKIPPED: no darktable config");
        return;
    };
    let siblings = std::fs::read_dir(raw.parent().unwrap()).unwrap().count();
    let work = tempfile::tempdir().unwrap();
    let text = darktable.import_sidecar(&raw, work.path()).unwrap();
    let sidecar = Sidecar::parse(&text).unwrap();
    let operations: Vec<String> = sidecar.history.iter().map(|i| i.label()).collect();
    // darktable's per-photo defaults, then the owner's auto-applied presets.
    assert_eq!(
        operations,
        [
            "rawprepare",
            "demosaic",
            "colorin",
            "colorout",
            "gamma",
            "temperature",
            "highlights",
            "agx (_builtin_scene-referred default)",
            "channelmixerrgb (_builtin_scene-referred default)",
            "exposure (_builtin_scene-referred default)",
            "flip (_builtin_auto)"
        ]
    );
    assert!(sidecar.auto_presets_applied);
    assert_eq!(sidecar.history_end, 11);
    // dtpilot writes darktable's own sidecar back byte for byte.
    assert_eq!(
        pe_darktable::xmpdoc::Document::parse(&text)
            .unwrap()
            .to_xml(),
        text
    );
    // Nothing appeared next to the original, and the work folder is cleaned up.
    assert_eq!(
        std::fs::read_dir(raw.parent().unwrap()).unwrap().count(),
        siblings
    );
    assert_eq!(std::fs::read_dir(work.path()).unwrap().count(), 0);
}

#[test]
fn all_241_styles_are_written_back_byte_for_byte() {
    if !reference_present() {
        return;
    }
    let mut styles = files_in("darktable-styles", "dtstyle");
    styles.extend(files_in("darktable-styles/not-in-library", "dtstyle"));
    assert_eq!(styles.len(), 241);
    for path in &styles {
        let text = std::fs::read_to_string(path).unwrap();
        let style = Style::parse(&text).unwrap();
        assert!(
            comparable(&style.to_dtstyle()) == comparable(&text),
            "{} is not written back as it was",
            path.display()
        );
    }
}
