//! The mimic style in darktable: neutral settings render as darktable's import (so color balance
//! rgb's defaults are darktable's), and each kind of knob moves the look its way.

use pe_darktable::Sidecar;
use pe_darktable::runner::{Darktable, RenderRequest};
use pe_metrics::{LinearImage, LookStats, compare};
use pe_mimic::{Settings, style};
use pe_testkit::reference_file;

#[test]
fn neutral_is_darktables_look_and_the_knobs_move_it() {
    let Some(raw) = reference_file("test-raws/photo-69.ARW") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let dt = Darktable::from_environment()
        .unwrap()
        .with_scratch_root(dir.path().join("dt"));
    let template = dt.import_sidecar(&raw, &dir.path().join("import")).unwrap();
    let agx = Sidecar::parse(&template)
        .unwrap()
        .modules()
        .into_iter()
        .find(|m| m.operation == "agx")
        .unwrap();
    let contrast = agx
        .decode()
        .unwrap()
        .number("curve_contrast_around_pivot")
        .unwrap();
    let render_at = |name: &str, text: &str, edge: u32| {
        let xmp = dir.path().join(format!("{name}.xmp"));
        std::fs::write(&xmp, text).unwrap();
        let mut request = RenderRequest::new(&raw, dir.path().join(format!("{name}.jpg")));
        request.xmp = Some(xmp);
        request.max_edge = Some(edge);
        dt.render(&request).unwrap();
        LinearImage::load_srgb(&dir.path().join(format!("{name}.jpg"))).unwrap()
    };
    let render = |name: &str, text: &str| render_at(name, text, 400);
    // The first seven knobs given, the brightest areas not darkened, the hue nodes' saturations
    // at 1 unless `sat` is given.
    let knobs = |first: [f64; 7], sat: f64| {
        let mut values = first.to_vec();
        values.extend([0.0, 3.0]);
        values.extend([sat; 8]);
        values.extend([0.0, 0.0]);
        values
    };
    let with = |name: &str, values: Vec<f64>| {
        let s = style("Mimic check", "", &Settings { values }, &agx).unwrap();
        render(
            name,
            &pe_autopilot::sidecar::apply_style(&template, &s).unwrap().0,
        )
    };
    let import = render("import", &template);
    let neutral = with("neutral", Settings::neutral(contrast).values);
    let d = compare(&neutral, &import).unwrap();
    assert!(
        d.mean_delta_e < 0.3,
        "neutral is not darktable's look: {d:?}"
    );

    let base = LookStats::of(&import);
    let more_color = LookStats::of(&with(
        "chroma",
        knobs([1.0, contrast, 0.5, 0.0, 0.0, 0.0, 0.0], 1.0),
    ));
    assert!(
        more_color.chroma[1] > base.chroma[1] * 1.1,
        "{:?} vs {:?}",
        more_color.chroma,
        base.chroma
    );
    let brighter = LookStats::of(&with(
        "bright",
        knobs([1.6, contrast, 0.0, 0.0, 0.0, 0.0, 0.0], 1.0),
    ));
    assert!(brighter.lightness[2] > base.lightness[2] + 0.02);
    let harder = LookStats::of(&with(
        "contrast",
        knobs([1.0, contrast + 1.5, 0.0, 0.0, 0.0, 0.0, 0.0], 1.0),
    ));
    let spread = |s: &LookStats| s.lightness[4] - s.lightness[0];
    assert!(spread(&harder) > spread(&base) + 0.02);
    // Less saturation at every hue node of the color equalizer.
    let duller = LookStats::of(&with(
        "colorequal",
        knobs([1.0, contrast, 0.0, 0.0, 0.0, 0.0, 0.0], 0.6),
    ));
    assert!(
        duller.chroma[1] < base.chroma[1] * 0.9,
        "{:?} vs {:?}",
        duller.chroma,
        base.chroma
    );
    // The brightest areas 2 EV darker from 2 EV over middle grey: the highlights go down, the
    // midtones stay.
    let mut values = Settings::neutral(contrast).values;
    values[pe_mimic::HIGHLIGHTS].copy_from_slice(&[-2.0, 2.0]);
    let tamed = LookStats::of(&with("highlights", values));
    assert!(
        tamed.highlights[1] < base.highlights[1] - 0.03,
        "{:?} vs {:?}",
        tamed.highlights,
        base.highlights
    );
    assert!(
        (tamed.lightness[2] - base.lightness[2]).abs() < 0.01,
        "{:?} vs {:?}",
        tamed.lightness,
        base.lightness
    );
    // A vignette darkens the edges.
    let mut values = Settings::neutral(contrast).values;
    values[pe_mimic::VIGNETTE.start] = -0.5;
    let vignetted = LookStats::of(&with("vignette", values));
    eprintln!("vignette {} vs {}", vignetted.vignette, base.vignette);
    assert!(
        vignetted.vignette < base.vignette - 0.02,
        "{} vs {}",
        vignetted.vignette,
        base.vignette
    );
    // Grain shows in the texture of a 2400-pixel render halved to 1200, as mimic measures it.
    let mut values = Settings::neutral(contrast).values;
    values[pe_mimic::GRAIN.start] = 30.0;
    let s = style("Mimic check", "", &Settings { values }, &agx).unwrap();
    let grainy = render_at(
        "grain",
        &pe_autopilot::sidecar::apply_style(&template, &s).unwrap().0,
        2400,
    );
    let smooth = render_at("smooth", &template, 2400);
    let (g, s0) = (
        pe_metrics::grain_of(&grainy.downscale(2)),
        pe_metrics::grain_of(&smooth.downscale(2)),
    );
    eprintln!("grain {g} vs {s0}");
    assert!(g > s0 * 1.2, "{g} vs {s0}");
    // Blue shadows (b −) and yellow highlights (b +).
    let split = LookStats::of(&with(
        "split",
        knobs([1.0, contrast, 0.0, 0.0, -0.15, 0.0, 0.15], 1.0),
    ));
    assert!(
        split.tint[0][1] < base.tint[0][1] - 0.005,
        "{:?} vs {:?}",
        split.tint,
        base.tint
    );
    assert!(
        split.tint[2][1] > base.tint[2][1] + 0.005,
        "{:?} vs {:?}",
        split.tint,
        base.tint
    );
}
