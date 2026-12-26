//! `dtpilot mimic REFERENCE --raw A.ARW [--raw B.ARW…] --name NAME --out DIR`: a darktable style
//! that brings the given RAWs closest to the reference's look (Phase 3). The
//! reference and the RAWs are only read. darktable renders every candidate (its import plus the
//! style, as `darktable-cli --style` applies one); the look statistics of the renders are compared
//! with the reference's. The search runs in stages, each keeping the values before it: tone and
//! tint (fitted to the distance without its highlights, vignette and grain terms), the brightest
//! areas, the color equalizer's saturation per hue node, the
//! vignette, and the grain on larger renders. The style is written as `<NAME>.dtstyle`, read back from disk and
//! rendered once more: the report's score is the written style's.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use pe_autopilot::sidecar::apply_style;
use pe_darktable::runner::{Darktable, RenderRequest};
use pe_darktable::{HistoryItem, Sidecar, Style};
use pe_metrics::{LinearImage, LookDistance, LookStats};
use pe_mimic::search::minimize;
use pe_mimic::{
    COLOR_EQUALIZER, GRAIN, HIGHLIGHTS, KNOBS, Settings, TONE_AND_TINT, VIGNETTE,
    saturation_penalty, style,
};
use pe_output::{InputSnapshot, Output};
use pe_report::mimic::{
    MIMIC_FILE, MIMIC_REPORT, Mimic, PhotoScore, reference_preview, render_mimic,
};

/// Longest edge of the renders the search measures.
const FIT_EDGE: u32 = 400;
/// Longest edge of the larger renders of the grain stage and the final scores; they are measured
/// halved, at [`GRAIN_EDGE`], for the grain (as the reference), and shrunk to [`FIT_EDGE`] for
/// the rest.
const FINE_EDGE: u32 = 2400;
const GRAIN_EDGE: u32 = 1200;
/// Longest edge of the previews in the report.
const PREVIEW_EDGE: u32 = 1200;
/// Evaluations the search may spend by default, all stages together (each renders every RAW
/// once).
/// Each stage gets a share: tone and tint 5/12, the brightest areas 1/8, the color equalizer
/// 1/3, the vignette 1/16, the grain 1/20 (on larger renders, slower).
pub const MAX_EVALUATIONS: usize = 240;
/// The search stops when its candidates differ by less than this (look distance units).
const TOLERANCE: f64 = 0.05;
/// The same for the later stages, whose steps move the look less (the highlights and saturation
/// by hue are small parts of the distance), so they would stop at their starting points with the
/// first's.
const SECOND_TOLERANCE: f64 = 0.01;
const WORK: &str = "mimic";

struct Photo {
    raw: PathBuf,
    template: String,
}

/// The file name darktable gives a style (`|` and `/` are not allowed in file names).
pub fn style_file_name(name: &str) -> String {
    let safe: String = name
        .chars()
        .map(|c| {
            if matches!(c, '/' | '|' | '\\' | ':') {
                '_'
            } else {
                c
            }
        })
        .collect();
    format!("{safe}.dtstyle")
}

pub fn run(
    reference: &Path,
    raws: &[PathBuf],
    name: &str,
    out: &Path,
    max_renders: usize,
) -> Result<String> {
    ensure!(max_renders >= 10, "--max-renders must be at least 10");
    ensure!(!raws.is_empty(), "give at least one RAW with --raw");
    ensure!(!name.trim().is_empty(), "give the style a name with --name");
    let reference = pe_core::places::resolve(reference)
        .with_context(|| format!("cannot open {}", reference.display()))?;
    let raws: Vec<PathBuf> = raws
        .iter()
        .map(|r| {
            pe_core::places::resolve(r).with_context(|| format!("cannot open {}", r.display()))
        })
        .collect::<Result<_>>()?;
    let mut inputs = raws.clone();
    inputs.push(reference.clone());
    let snapshot = InputSnapshot::take(&inputs)?;
    let mut protected: Vec<PathBuf> = inputs
        .iter()
        .filter_map(|p| p.parent().map(Path::to_path_buf))
        .collect();
    protected.sort();
    protected.dedup();
    let output = Output::open(out, &protected)?;
    let darktable = Darktable::from_environment()?.with_scratch_root(output.work_dir("darktable")?);
    let version = darktable.version()?;
    ensure!(
        version == "5.6.2",
        "dtpilot needs darktable 5.6.2, found {version}"
    );

    let reference_image = LinearImage::load_srgb(&reference)
        .with_context(|| format!("cannot read the reference {}", reference.display()))?;
    let target = LookStats::of(&shrink(&reference_image, FIT_EDGE as usize));
    let mut photos = Vec::new();
    for raw in &raws {
        let template = darktable.import_sidecar(raw, &output.work_dir("import")?)?;
        photos.push(Photo {
            raw: raw.clone(),
            template,
        });
    }
    let agx = import_agx(&photos[0].template)?;
    let contrast = agx.decode()?.number("curve_contrast_around_pivot")?;

    // Every candidate: the style on each photo, rendered small and measured; or rendered larger,
    // with the grain measured too (`fine`).
    let target_fine = target
        .clone()
        .with_grain(&shrink(&reference_image, GRAIN_EDGE as usize));
    let mut counter = 0usize;
    let mut score = |values: &[f64], fine: bool| -> Result<Vec<LookDistance>> {
        let candidate = style(name, "", &Settings::clamped(values), &agx)?;
        counter += 1;
        let target = if fine { &target_fine } else { &target };
        measure(
            &darktable, &output, &photos, &candidate, target, fine, counter,
        )
    };
    let neutral = Settings::neutral(contrast);
    let bounds: Vec<(f64, f64)> = KNOBS.iter().map(|k| (k.min, k.max)).collect();
    let share = |num: usize, den: usize| (max_renders * num / den).max(1);
    let mut evaluations = 0;

    // Stage 1: tone and tint, on the distance without its highlights, vignette and grain terms
    // (tinting the brightest pixels would lower their lightness too); the rest
    // neutral.
    let mut first = |values: &[f64]| -> Result<f64> {
        let mut all = neutral.values.clone();
        all[TONE_AND_TINT].copy_from_slice(values);
        let d = score(&all, false)?;
        Ok(mean(
            &d.iter()
                .map(|d| d.tone_and_color() as f64)
                .collect::<Vec<_>>(),
        ))
    };
    let stage1 = minimize(
        &mut first,
        &neutral.values[TONE_AND_TINT],
        &bounds[TONE_AND_TINT],
        share(5, 12),
        TOLERANCE,
    )?;
    evaluations += stage1.evaluations;
    let mut values = neutral.values.clone();
    values[TONE_AND_TINT].copy_from_slice(&stage1.best);
    // The first stage's result on the full distance, for the report.
    let tone_and_tint_score = mean(&totals(&score(&values, false)?));
    evaluations += 1;

    // Each later stage fits its knobs on the full distance, the values before it kept.
    let mut stage = |values: &mut Vec<f64>,
                     knobs: std::ops::Range<usize>,
                     budget: usize,
                     fine: bool,
                     price: &dyn Fn(&[f64]) -> f64|
     -> Result<(f64, usize)> {
        let base = values.clone();
        let mut objective = |v: &[f64]| -> Result<f64> {
            let mut all = base.clone();
            all[knobs.clone()].copy_from_slice(v);
            Ok(mean(&totals(&score(&all, fine)?)) + price(v))
        };
        let result = minimize(
            &mut objective,
            &neutral.values[knobs.clone()],
            &bounds[knobs.clone()],
            budget,
            SECOND_TOLERANCE,
        )?;
        values[knobs].copy_from_slice(&result.best);
        Ok((result.value - price(&result.best), result.evaluations))
    };
    let free = |_: &[f64]| 0.0;
    // Stage 2: the brightest areas.
    let (highlights_score, n) = stage(&mut values, HIGHLIGHTS, share(1, 8), false, &free)?;
    evaluations += n;
    // Stage 3: the color equalizer's saturation per hue node; a node pays for moving away from 1
    // (pe_mimic::SATURATION_PENALTY).
    let (color_equalizer_score, n) = stage(
        &mut values,
        COLOR_EQUALIZER,
        share(1, 3),
        false,
        &saturation_penalty,
    )?;
    evaluations += n;
    // Stage 4: the vignette.
    let (vignette_score, n) = stage(&mut values, VIGNETTE, share(1, 16), false, &free)?;
    evaluations += n;
    // Stage 5: the grain, on larger renders.
    let (fitted_score, n) = stage(&mut values, GRAIN, share(1, 20), true, &free)?;
    evaluations += n;
    let settings = Settings::clamped(&values);
    // darktable's own look on the same larger renders, for the report.
    let before = totals(&score(&neutral.values, true)?);

    // The style as written, read back from disk, rendered again: its score is the report's.
    let description = format!(
        "dtpilot mimic of {}",
        reference.file_name().unwrap_or_default().to_string_lossy()
    );
    let fitted = style(name, &description, &settings, &agx)?;
    let style_file = style_file_name(name);
    let written = output.write(&style_file, fitted.to_dtstyle().as_bytes())?;
    let read_back = Style::load(&written)?;
    ensure!(
        read_back == fitted,
        "the written style reads back differently"
    );
    let after = totals(&measure(
        &darktable,
        &output,
        &photos,
        &read_back,
        &target_fine,
        true,
        0,
    )?);

    // Previews: the reference, and each photo as darktable imports it and with the style.
    output.write(
        "previews/reference.jpg",
        &reference_preview(&reference_image, PREVIEW_EDGE as usize)?,
    )?;
    let mut scores = Vec::new();
    for (i, photo) in photos.iter().enumerate() {
        let stem = format!("{:02}", i + 1);
        let plain = preview(
            &darktable,
            &output,
            photo,
            None,
            &format!("previews/{stem}-import.jpg"),
        )?;
        let styled = preview(
            &darktable,
            &output,
            photo,
            Some(&read_back),
            &format!("previews/{stem}-style.jpg"),
        )?;
        scores.push(PhotoScore {
            raw: photo.raw.clone(),
            darktable: before[i],
            style: after[i],
            import_preview: plain,
            style_preview: styled,
        });
    }
    output.remove_work(WORK)?;
    output.remove_work("import")?;
    output.remove_work("darktable")?;

    let mimic = Mimic {
        reference: reference.clone(),
        name: name.to_owned(),
        style_file: PathBuf::from(&style_file),
        generated: pe_output::iso_utc(std::time::SystemTime::now()),
        settings: settings.describe(),
        evaluations,
        fitted_score,
        tone_and_tint_score: Some(tone_and_tint_score),
        highlights_score: Some(highlights_score),
        color_equalizer_score: Some(color_equalizer_score),
        vignette_score: Some(vignette_score),
        darktable_score: mean(&before),
        style_score: mean(&after),
        photos: scores,
    };
    output.write(MIMIC_FILE, serde_json::to_string_pretty(&mimic)?.as_bytes())?;
    let page = output.write(MIMIC_REPORT, render_mimic(&mimic).as_bytes())?;
    snapshot.verify()?;

    Ok(format!(
        "look distance to the reference (lower is closer), mean over {} photos: darktable's look {:.2}, \
         the style {:.2} (search: {:.2} after {} renders of each photo; tone and tint {:.2}, with the \
         brightest areas {:.2})\n{}\nwrote {} and {}\n\
         to use it: darktable → lighttable → styles → import → {}\n",
        photos.len(),
        mimic.darktable_score,
        mimic.style_score,
        mimic.fitted_score,
        mimic.evaluations,
        tone_and_tint_score,
        highlights_score,
        mimic.settings.join("\n"),
        written.display(),
        page.display(),
        written.display()
    ))
}

fn totals(distances: &[LookDistance]) -> Vec<f64> {
    distances.iter().map(|d| d.total as f64).collect()
}

fn mean(values: &[f64]) -> f64 {
    values.iter().sum::<f64>() / values.len().max(1) as f64
}

/// The longest edge brought down to `edge` (by whole-pixel averaging), for measuring.
fn shrink(image: &LinearImage, edge: usize) -> LinearImage {
    let factor = (image.width.max(image.height) / edge).max(1);
    image.downscale(factor)
}

fn import_agx(template: &str) -> Result<HistoryItem> {
    Sidecar::parse(template)?
        .modules()
        .into_iter()
        .find(|m| m.operation == "agx" && m.multi_priority == 0 && m.enabled)
        .context("darktable's import has no AgX (is the scene-referred AgX workflow on?)")
}

/// The look distance (and its parts) of each photo with `style`, rendered small in the work folder.
fn measure(
    darktable: &Darktable,
    output: &Output,
    photos: &[Photo],
    style: &Style,
    target: &LookStats,
    fine: bool,
    round: usize,
) -> Result<Vec<LookDistance>> {
    let folder = Path::new(WORK).join("eval");
    let mut scores = Vec::new();
    for (i, photo) in photos.iter().enumerate() {
        let (text, _) = apply_style(&photo.template, style)?;
        let xmp = output.write_work(folder.join(format!("{i}.xmp")), text.as_bytes())?;
        let jpg = output.work_dir(&folder)?.join(format!("{i}.jpg"));
        let mut request = RenderRequest::new(&photo.raw, &jpg);
        request.xmp = Some(xmp);
        request.max_edge = Some(if fine { FINE_EDGE } else { FIT_EDGE });
        darktable
            .render(&request)
            .with_context(|| format!("render {round} of {}", photo.raw.display()))?;
        let image = LinearImage::load_srgb(&jpg)?;
        let look = if fine {
            LookStats::of(&shrink(&image, FIT_EDGE as usize))
                .with_grain(&shrink(&image, GRAIN_EDGE as usize))
        } else {
            LookStats::of(&image)
        };
        scores.push(look.distance(target));
    }
    output.record_work(&folder)?;
    output.remove_work(&folder)?;
    Ok(scores)
}

/// A preview of a photo with a style (or as darktable imports it) in the output folder.
fn preview(
    darktable: &Darktable,
    output: &Output,
    photo: &Photo,
    style: Option<&Style>,
    relative: &str,
) -> Result<PathBuf> {
    let text = match style {
        Some(style) => apply_style(&photo.template, style)?.0,
        None => photo.template.clone(),
    };
    let xmp = output.write_work(Path::new(WORK).join("preview.xmp"), text.as_bytes())?;
    let target = output.reserve(relative)?;
    let mut request = RenderRequest::new(&photo.raw, &target);
    request.xmp = Some(xmp);
    request.max_edge = Some(PREVIEW_EDGE);
    request.jpeg_quality = 88;
    darktable
        .render(&request)
        .with_context(|| format!("preview of {}", photo.raw.display()))?;
    output.record(relative)?;
    Ok(PathBuf::from(relative))
}
