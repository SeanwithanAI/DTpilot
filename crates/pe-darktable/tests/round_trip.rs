//! Decode → encode gives back darktable's exact bytes and text, for every parameter blob in the owner's
//! styles and edits under `reference/` (text files, committed to git).

mod common;

use common::comparable;
use std::path::{Path, PathBuf};

use pe_darktable::{HistoryItem, Sidecar, Style, decode_blob, encode_blob, layouts};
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

fn all_files() -> Vec<PathBuf> {
    let mut files = files_in("darktable-styles", "dtstyle");
    files.extend(files_in("darktable-styles/not-in-library", "dtstyle"));
    files.extend(files_in("edited-examples", "xmp"));
    files
}

/// Every parameter string in a style or sidecar, as written in the file.
fn blob_texts(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (open, close) in [
        ("<op_params>", "<"),
        ("<blendop_params>", "<"),
        ("darktable:params=\"", "\""),
        ("darktable:blendop_params=\"", "\""),
    ] {
        let mut rest = text;
        while let Some(start) = rest.find(open) {
            rest = &rest[start + open.len()..];
            let end = rest.find(close).unwrap();
            out.push(rest[..end].trim().to_owned());
            rest = &rest[end..];
        }
    }
    out
}

fn items_of(path: &Path) -> Vec<HistoryItem> {
    if path.extension().is_some_and(|e| e == "xmp") {
        Sidecar::load(path).unwrap().history
    } else {
        Style::load(path).unwrap().items
    }
}

#[test]
fn every_parameter_string_is_written_back_identically() {
    if !reference_present() {
        return;
    }
    let (mut hex, mut compressed) = (0, 0);
    for path in all_files() {
        let text = std::fs::read_to_string(&path).unwrap();
        for blob in blob_texts(&text) {
            let bytes = decode_blob(&blob).unwrap();
            assert_eq!(
                comparable(&encode_blob(&bytes)),
                comparable(&blob),
                "{}",
                path.display()
            );
            if blob.starts_with("gz") {
                compressed += 1;
            } else {
                hex += 1;
            }
        }
    }
    eprintln!("{hex} hexadecimal and {compressed} compressed parameter strings round-tripped");
    // The counts pin that the scan found them all (styles and the 6 edited examples).
    assert_eq!(hex, 369);
    assert_eq!(compressed, 1459);
}

#[test]
fn every_blob_encodes_back_from_its_decoded_fields() {
    if !reference_present() {
        return;
    }
    let (mut checked, mut fresh_differs) = (0, Vec::new());
    for path in all_files() {
        for item in items_of(&path) {
            let context = format!("{}: {} v{}", path.display(), item.label(), item.version);
            let fields = item.decode().unwrap();
            let onto = layouts()
                .encode_params_onto(&item.operation, item.version, Some(&item.params), &fields)
                .unwrap();
            assert_eq!(onto, item.params, "{context}");
            // From zero bytes too: none of the owner's blobs holds leftover bytes in padding or
            // after a text's end.
            let fresh = layouts()
                .encode_params(&item.operation, item.version, &fields)
                .unwrap();
            if fresh != item.params {
                fresh_differs.push(context.clone());
            }
            if let Some(blend) = item.decode_blend().unwrap() {
                let onto = layouts()
                    .encode_blend(item.blend_version, Some(&item.blend_params), &blend)
                    .unwrap();
                assert_eq!(onto, item.blend_params, "{context}: blending");
                let fresh = layouts()
                    .encode_blend(item.blend_version, None, &blend)
                    .unwrap();
                if fresh != item.blend_params {
                    fresh_differs.push(format!("{context}: blending"));
                }
            }
            checked += 1;
        }
    }
    assert!(
        fresh_differs.is_empty(),
        "differ when encoded from zero bytes:\n  {}",
        fresh_differs.join("\n  ")
    );
    assert_eq!(checked, 914);
}

#[test]
fn every_edited_example_sidecar_is_written_back_byte_for_byte() {
    if !reference_present() {
        return;
    }
    for path in files_in("edited-examples", "xmp") {
        let original = std::fs::read_to_string(&path).unwrap();
        let document = pe_darktable::xmpdoc::Document::parse(&original).unwrap();
        let written = document.to_xml();
        if written != original {
            let line = original
                .lines()
                .zip(written.lines())
                .position(|(a, b)| a != b)
                .unwrap_or(0);
            panic!(
                "{} differs at line {}:\n  original: {:?}\n  written:  {:?}",
                path.display(),
                line + 1,
                original.lines().nth(line),
                written.lines().nth(line)
            );
        }
    }
}

#[test]
fn history_entries_are_rebuilt_exactly_as_darktable_wrote_them() {
    if !reference_present() {
        return;
    }
    for path in files_in("edited-examples", "xmp") {
        let document = pe_darktable::xmpdoc::Document::load(&path).unwrap();
        let sidecar = Sidecar::load(&path).unwrap();
        assert_eq!(
            comparable(&format!(
                "{:?}",
                Some(pe_darktable::write::history_array(&sidecar.history))
            )),
            comparable(&format!("{:?}", document.array("darktable:history"))),
            "{}",
            path.display()
        );
    }
}

#[test]
fn the_history_hash_is_computed_as_darktable_computes_it() {
    if !reference_present() {
        return;
    }
    let mut checked = 0;
    for path in files_in("edited-examples", "xmp") {
        let document = pe_darktable::xmpdoc::Document::load(&path).unwrap();
        let sidecar = Sidecar::load(&path).unwrap();
        let Some(stored) = document.property("darktable:history_current_hash") else {
            continue;
        };
        let version: i32 = document
            .property("darktable:iop_order_version")
            .unwrap()
            .parse()
            .unwrap();
        let computed = pe_darktable::write::history_hash(
            &sidecar.history,
            sidecar.history_end,
            version,
            document.property("darktable:iop_order_list"),
        );
        assert_eq!(computed.as_deref(), Some(stored), "{}", path.display());
        checked += 1;
    }
    assert_eq!(checked, 6);
}

#[test]
fn appending_the_owners_own_edits_to_the_import_part_rebuilds_the_sidecar_exactly() {
    if !reference_present() {
        return;
    }
    // This edit: 11 import entries, then 10 edits, no masks.
    let path = reference_path("edited-examples/photo-05.ARW.xmp");
    let original = std::fs::read_to_string(&path).unwrap();
    let full = pe_darktable::xmpdoc::Document::parse(&original).unwrap();
    let sidecar = Sidecar::parse(&original).unwrap();
    assert_eq!((sidecar.history.len(), sidecar.history_end), (21, 21));

    // The import part alone, as darktable wrote it before the edits.
    let mut document = full.clone();
    pe_darktable::xmpdoc::Document::set_array(
        &mut document,
        "darktable:history",
        pe_darktable::write::history_array(&sidecar.history[..11]),
    );
    document.set_property("darktable:history_end", "11");
    document.set_property("darktable:history_current_hash", "stale");

    pe_darktable::write::append_history(&mut document, &sidecar.history[11..]).unwrap();
    assert_eq!(comparable(&document.to_xml()), comparable(&original));
}

#[test]
fn a_new_instance_enters_the_module_order_as_darktable_writes_it() {
    if !reference_present() {
        return;
    }
    // This edit: darktable's import, the owner's edits, then a second color balance
    // rgb instance (entry 15); darktable wrote the v50 order with `colorbalancergb,1` added.
    let path = reference_path("edited-examples/photo-30.ARW.xmp");
    let original = pe_darktable::xmpdoc::Document::load(&path).unwrap();
    let sidecar = Sidecar::load(&path).unwrap();
    assert_eq!(sidecar.history[15].multi_priority, 1);
    let mut document = original.clone();
    document.set_array(
        "darktable:history",
        pe_darktable::write::history_array(&sidecar.history[..15]),
    );
    document.set_property("darktable:history_end", "15");
    document.remove_property("darktable:iop_order_list");
    // Without the instance, darktable's v50 order is what its list holds for first instances.
    let names = |d: &pe_darktable::xmpdoc::Document| -> Vec<String> {
        d.properties.iter().map(|(n, _)| n.clone()).collect()
    };
    let first_instances: Vec<&str> = original
        .property("darktable:iop_order_list")
        .unwrap()
        .split(',')
        .collect::<Vec<_>>()
        .chunks(2)
        .filter(|p| p[1] == "0")
        .flatten()
        .copied()
        .collect();
    assert_eq!(first_instances.join(","), pe_darktable::write::V50_ORDER);

    pe_darktable::write::append_history(&mut document, &sidecar.history[15..16]).unwrap();
    assert_eq!(
        document.property("darktable:iop_order_list"),
        original.property("darktable:iop_order_list")
    );
    assert_eq!(names(&document), names(&original));
    // Appending the same instance again changes nothing in the order.
    let list = document
        .property("darktable:iop_order_list")
        .unwrap()
        .to_owned();
    pe_darktable::write::append_history(&mut document, &sidecar.history[16..17]).unwrap();
    assert_eq!(
        document.property("darktable:iop_order_list"),
        Some(list.as_str())
    );
    // Without a new instance no list is written.
    let mut plain = original.clone();
    plain.remove_property("darktable:iop_order_list");
    pe_darktable::write::append_history(&mut plain, &sidecar.history[14..15]).unwrap();
    assert_eq!(plain.property("darktable:iop_order_list"), None);
}

#[test]
fn appending_refuses_what_it_cannot_write_correctly() {
    if !reference_present() {
        return;
    }
    let path = reference_path("edited-examples/photo-05.ARW.xmp");
    let mut document = pe_darktable::xmpdoc::Document::load(&path).unwrap();
    let sidecar = Sidecar::load(&path).unwrap();
    let mut unknown = sidecar.history[20].clone();
    unknown.version = 99;
    let error = pe_darktable::write::append_history(&mut document, &[unknown]).unwrap_err();
    assert!(format!("{error:#}").contains("no layout"), "{error:#}");
    // A new instance where the module order is not darktable's v50 order for RAWs.
    let mut second = sidecar.history[20].clone();
    second.multi_priority = 1;
    let mut jpeg_order = document.clone();
    jpeg_order.set_property("darktable:iop_order_version", "5");
    let error = pe_darktable::write::append_history(&mut jpeg_order, &[second]).unwrap_err();
    assert!(format!("{error:#}").contains("v50"), "{error:#}");
    // Nothing was changed by the refused calls.
    assert_eq!(
        document,
        pe_darktable::xmpdoc::Document::load(&path).unwrap()
    );
}

#[test]
fn modules_are_turned_off_by_one_more_entry() {
    let Some(path) = pe_testkit::reference_file("edited-examples/photo-23.ARW.xmp") else {
        return;
    };
    let text = std::fs::read_to_string(&path).unwrap();
    let before = pe_darktable::Sidecar::parse(&text).unwrap();
    let on: Vec<String> = before
        .modules()
        .iter()
        .filter(|m| m.enabled)
        .map(|m| m.operation.clone())
        .collect();
    let target = on.iter().find(|op| *op != "exposure").unwrap().clone();
    let (out, off) =
        pe_darktable::write::disable_modules(&text, &[target.as_str(), "no-such-module"]).unwrap();
    assert_eq!(off, std::slice::from_ref(&target));
    let after = pe_darktable::Sidecar::parse(&out).unwrap();
    assert_eq!(after.history_end, before.history_end + 1);
    let state = after.modules();
    let module = state.iter().find(|m| m.operation == target).unwrap();
    assert!(!module.enabled);
    // Nothing else changed.
    for m in state.iter().filter(|m| m.operation != target) {
        let was = before
            .modules()
            .into_iter()
            .find(|b| b.operation == m.operation && b.multi_priority == m.multi_priority)
            .unwrap();
        assert_eq!((was.enabled, &was.params), (m.enabled, &m.params));
    }
    // Nothing to turn off: the text is unchanged.
    assert_eq!(
        pe_darktable::write::disable_modules(&text, &["no-such-module"])
            .unwrap()
            .0,
        text
    );
}
