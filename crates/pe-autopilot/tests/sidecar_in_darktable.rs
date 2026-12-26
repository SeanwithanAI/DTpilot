//! A built sidecar is read by darktable as intended: the exposure lands, a style's camera modules
//! stay out (the frame is unchanged), and tags and the history hash are written.

use std::path::{Path, PathBuf};

use pe_autopilot::decide::{AgxDecision, Decision, ExposureDecision, StyleDecision};
use pe_autopilot::sidecar::{DTPILOT_TAG, build_sidecar};
use pe_darktable::runner::{Darktable, RenderRequest};
use pe_darktable::xmpdoc::Document;
use pe_darktable::{Sidecar, Style};
use pe_metrics::LinearImage;
use pe_testkit::reference_file;

fn decision(slider: f64, style: Option<&str>) -> Decision {
    Decision {
        file_name: "photo-69.ARW".into(),
        camera: "SONY ILCE-6000".into(),
        exposure: Some(ExposureDecision {
            applied: slider + 0.3,
            slider,
            reasons: vec![],
            guarded: false,
        }),
        white_balance: String::new(),
        style: StyleDecision {
            chosen: style.map(str::to_owned),
            runner_up: None,
            reason: String::new(),
        },
        agx: AgxDecision::default(),
        modules: vec![],
        nearest: vec![],
        white_balance_shift: None,
        confidence: 1.0,
        flags: vec![],
    }
}

fn render(dt: &Darktable, raw: &Path, xmp: &Path, out: PathBuf) -> LinearImage {
    let mut request = RenderRequest::new(raw, &out);
    request.xmp = Some(xmp.to_path_buf());
    request.max_edge = Some(400);
    dt.render(&request).unwrap();
    LinearImage::load_srgb(&out).unwrap()
}

/// Relative luminance at the 5th, 50th and 95th percentiles.
fn percentiles(image: &LinearImage) -> [f64; 3] {
    let mut lum: Vec<f64> = image
        .pixels
        .iter()
        .map(|p| 0.2126 * p[0] as f64 + 0.7152 * p[1] as f64 + 0.0722 * p[2] as f64)
        .collect();
    lum.sort_by(f64::total_cmp);
    [0.05, 0.5, 0.95].map(|q| lum[((lum.len() - 1) as f64 * q) as usize])
}

#[test]
fn exposure_style_and_tags_reach_darktable() {
    let (Some(raw), Some(cloudy), Some(cool)) = (
        reference_file("test-raws/photo-69.ARW"),
        reference_file("darktable-styles/Cloudy outdoor warmify.dtstyle"),
        reference_file("darktable-styles/By Me _ Landscape Cool Colors.dtstyle"),
    ) else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let dt = Darktable::from_environment()
        .unwrap()
        .with_scratch_root(dir.path().join("dt"));
    let template = dt.import_sidecar(&raw, &dir.path().join("import")).unwrap();
    let template_path = dir.path().join("template.xmp");
    std::fs::write(&template_path, &template).unwrap();

    // Exposure +1.7 with Cloudy outdoor warmify.
    let cloudy = Style::load(&cloudy).unwrap();
    let (text, used) = build_sidecar(
        &template,
        &decision(1.7, Some(&cloudy.name)),
        Some(&cloudy),
        &[],
    )
    .unwrap();
    assert_eq!(
        used.applied,
        ["colisa", "colorcorrection", "filmic", "shadhi"]
    );
    assert!(used.skipped.is_empty());
    let sidecar = Sidecar::parse(&text).unwrap();
    assert_eq!(sidecar.history_end, 16);
    let last = &sidecar.history[15];
    assert_eq!(last.operation, "exposure");
    assert!((last.decode().unwrap().number("exposure").unwrap() - 1.7).abs() < 1e-6);
    let doc = Document::parse(&text).unwrap();
    let tags = format!("{:?}", doc.array("lr:hierarchicalSubject").unwrap());
    for tag in [
        "darktable|changed",
        DTPILOT_TAG,
        "darktable|style|Cloudy outdoor warmify",
    ] {
        assert!(tags.contains(tag), "{tags}");
    }
    assert!(doc.property("darktable:history_current_hash").is_some());
    let styled_path = dir.path().join("styled.xmp");
    std::fs::write(&styled_path, &text).unwrap();

    // The same exposure without a style: brighter than darktable's +0.7 by about 1 EV.
    let (plain, _) = build_sidecar(&template, &decision(1.7, None), None, &[]).unwrap();
    let plain_path = dir.path().join("plain.xmp");
    std::fs::write(&plain_path, &plain).unwrap();
    let before = render(&dt, &raw, &template_path, dir.path().join("before.jpg"));
    let after = render(&dt, &raw, &plain_path, dir.path().join("after.jpg"));
    let ratio = after.mean_luminance() / before.mean_luminance();
    assert!(ratio > 1.4 && ratio < 2.2, "brightness ratio {ratio}");
    let styled = render(&dt, &raw, &styled_path, dir.path().join("styled.jpg"));
    assert_eq!((styled.width, styled.height), (before.width, before.height));
    assert!(
        (styled.mean_luminance() - after.mean_luminance()).abs() > 1e-3,
        "style had no effect"
    );

    // A style made on another photo: its lens, flip and raw modules are left out, so darktable
    // renders the whole frame.
    let cool = Style::load(&cool).unwrap();
    let (text, used) = build_sidecar(
        &template,
        &decision(1.0, Some(&cool.name)),
        Some(&cool),
        &[],
    )
    .unwrap();
    for op in ["lens", "flip", "rawprepare", "temperature"] {
        assert!(used.skipped.iter().any(|s| s == op), "{used:?}");
    }
    assert!(used.applied.iter().all(|label| !label.starts_with("lens")));
    let cool_path = dir.path().join("cool.xmp");
    std::fs::write(&cool_path, &text).unwrap();
    let cooled = render(&dt, &raw, &cool_path, dir.path().join("cool.jpg"));
    assert_eq!((cooled.width, cooled.height), (before.width, before.height));

    // AgX's usual range: written after darktable's AgX with the pivot kept at middle grey; the
    // narrower range deepens the shadows and leaves the midtones where they were.
    let mut tuned = decision(1.7, None);
    tuned.agx = AgxDecision {
        black_ev: Some(-4.9),
        white_ev: Some(4.8),
        reason: String::new(),
    };
    let (text, used) = build_sidecar(&template, &tuned, None, &[]).unwrap();
    let range = used.agx.unwrap();
    assert_eq!((range.black_ev, range.white_ev), (-4.9, 4.8));
    let sidecar = Sidecar::parse(&text).unwrap();
    let n = sidecar.history.len();
    let (agx, exposure) = (&sidecar.history[n - 2], &sidecar.history[n - 1]);
    assert_eq!(
        (agx.operation.as_str(), exposure.operation.as_str()),
        ("agx", "exposure")
    );
    assert_eq!(agx.multi_name, "");
    let fields = agx.decode().unwrap();
    assert!((fields.number("range_black_relative_ev").unwrap() + 4.9).abs() < 1e-6);
    assert!((fields.number("range_white_relative_ev").unwrap() - 4.8).abs() < 1e-6);
    let base = pe_taste::AgxRange::of(
        Sidecar::parse(&template)
            .unwrap()
            .modules()
            .iter()
            .find(|m| m.operation == "agx")
            .unwrap(),
    )
    .unwrap();
    let written = pe_taste::AgxRange::of(agx).unwrap();
    assert!(
        (written.pivot_ev() - base.pivot_ev()).abs() < 1e-5,
        "{written:?} {base:?}"
    );
    let tuned_path = dir.path().join("agx.xmp");
    std::fs::write(&tuned_path, &text).unwrap();
    let contrasty = render(&dt, &raw, &tuned_path, dir.path().join("agx.jpg"));
    // Measured: shadows 1.3 EV darker, midtones unchanged (0.205 both).
    let (tuned, plain) = (percentiles(&contrasty), percentiles(&after));
    assert!(
        (plain[0] / tuned[0]).log2() > 0.5,
        "shadows not deeper: {tuned:?} vs {plain:?}"
    );
    assert!(
        (tuned[1] / plain[1] - 1.0).abs() < 0.05,
        "midtones moved: {tuned:?} vs {plain:?}"
    );

    // A decision for a different style than the one given is refused.
    assert!(build_sidecar(&template, &decision(1.0, None), Some(&cool), &[]).is_err());
}

/// Mean distance from grey (max − min channel), a simple measure of colorfulness.
fn colorfulness(image: &LinearImage) -> f64 {
    image
        .pixels
        .iter()
        .map(|p| (p[0].max(p[1]).max(p[2]) - p[0].min(p[1]).min(p[2])) as f64)
        .sum::<f64>()
        / image.pixels.len() as f64
}

#[test]
fn usual_modules_reach_darktable() {
    let names = [
        "photo-58", "photo-65", "photo-63", "photo-66", "photo-45", "photo-54",
    ];
    let Some(raw) = reference_file("test-raws/photo-69.ARW") else {
        return;
    };
    let mut entries = Vec::new();
    for name in names {
        let Some(path) = reference_file(&format!("edited-examples/{name}.ARW.xmp")) else {
            return;
        };
        let edit = pe_taste::PastEdit::load(&path).unwrap();
        entries.extend(edit.usual_entries);
    }
    let refs: Vec<&pe_darktable::HistoryItem> = entries.iter().collect();
    let tone = pe_taste::UsualModule::learn("toneequal", &refs)
        .unwrap()
        .unwrap();
    let color = pe_taste::UsualModule::learn("colorbalancergb", &refs)
        .unwrap()
        .unwrap();
    assert_eq!((tone.photos, color.photos), (5, 2));

    let dir = tempfile::tempdir().unwrap();
    let dt = Darktable::from_environment()
        .unwrap()
        .with_scratch_root(dir.path().join("dt"));
    let template = dt.import_sidecar(&raw, &dir.path().join("import")).unwrap();
    let d = decision(1.7, None);
    let (plain, _) = build_sidecar(&template, &d, None, &[]).unwrap();
    // The tone equalizer with a strong highlight pull, so the effect is unmistakable.
    let tone_entry = tone
        .entry(&[
            ("whites", -1.0),
            ("speculars", -1.0),
            ("highlights", -1.0),
            ("exposure_boost", -2.0),
        ])
        .unwrap();
    let color_entry = color.entry(&[("saturation_global", 0.5)]).unwrap();
    let (text, used) = build_sidecar(
        &template,
        &d,
        None,
        &[tone_entry.clone(), color_entry.clone()],
    )
    .unwrap();
    assert_eq!(used.modules, ["toneequal", "colorbalancergb"]);
    let sidecar = Sidecar::parse(&text).unwrap();
    let n = sidecar.history.len();
    let ops: Vec<&str> = sidecar.history[n - 3..]
        .iter()
        .map(|h| h.operation.as_str())
        .collect();
    assert_eq!(ops, ["toneequal", "colorbalancergb", "exposure"]);
    let written = sidecar.history[n - 3].decode().unwrap();
    assert!((written.number("exposure_boost").unwrap() + 2.0).abs() < 1e-6);
    // Settings not overridden are the usual ones.
    let feathering = tone.value("feathering").unwrap();
    assert!((written.number("feathering").unwrap() - feathering).abs() < 1e-6);

    let plain_path = dir.path().join("plain.xmp");
    let usual_path = dir.path().join("usual.xmp");
    std::fs::write(&plain_path, &plain).unwrap();
    std::fs::write(&usual_path, &text).unwrap();
    let before = render(&dt, &raw, &plain_path, dir.path().join("plain.jpg"));
    let after = render(&dt, &raw, &usual_path, dir.path().join("usual.jpg"));
    let (b, a) = (percentiles(&before), percentiles(&after));
    assert!(
        a[2] < b[2] * 0.9,
        "highlights not pulled down: {a:?} vs {b:?}"
    );
    assert!(
        colorfulness(&after) > colorfulness(&before) * 1.05,
        "no added color: {} vs {}",
        colorfulness(&after),
        colorfulness(&before)
    );
}

/// Mean blue over mean red of a render.
fn blue_over_red(image: &LinearImage) -> f64 {
    let (r, b) = image
        .pixels
        .iter()
        .fold((0.0, 0.0), |(r, b), p| (r + p[0] as f64, b + p[2] as f64));
    b / r
}

#[test]
fn the_white_balance_shift_reaches_darktable() {
    let Some(raw) = reference_file("test-raws/photo-69.ARW") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let dt = Darktable::from_environment()
        .unwrap()
        .with_scratch_root(dir.path().join("dt"));
    let template = dt.import_sidecar(&raw, &dir.path().join("import")).unwrap();
    let plain = decision(1.0, None);
    // +40 mired: darktable assumes warmer light and corrects toward blue.
    let shifted = Decision {
        white_balance_shift: Some(40.0),
        ..plain.clone()
    };
    let (a, _) = build_sidecar(&template, &plain, None, &[]).unwrap();
    let (b, used) = build_sidecar(&template, &shifted, None, &[]).unwrap();
    let k = used.white_balance_k.unwrap();
    let parsed = Sidecar::parse(&b).unwrap();
    let import_k = Sidecar::parse(&template)
        .unwrap()
        .modules()
        .into_iter()
        .find(|m| m.operation == "channelmixerrgb")
        .unwrap()
        .decode()
        .unwrap()
        .number("temperature")
        .unwrap();
    assert!(
        (1e6 / k - 1e6 / import_k - 40.0).abs() < 0.01,
        "{import_k} → {k}"
    );
    let n = parsed.history.len();
    assert_eq!(parsed.history[n - 2].operation, "channelmixerrgb");
    for (name, text) in [("plain", &a), ("shifted", &b)] {
        std::fs::write(dir.path().join(format!("{name}.xmp")), text).unwrap();
    }
    let before = render(
        &dt,
        &raw,
        &dir.path().join("plain.xmp"),
        dir.path().join("plain.jpg"),
    );
    let after = render(
        &dt,
        &raw,
        &dir.path().join("shifted.xmp"),
        dir.path().join("shifted.jpg"),
    );
    let (b0, b1) = (blue_over_red(&before), blue_over_red(&after));
    assert!(b1 > b0 * 1.05, "not cooler: {b0} → {b1}");
}
