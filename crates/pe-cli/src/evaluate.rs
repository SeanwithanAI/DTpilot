//! `dtpilot evaluate FOLDER --out DIR [--styles DIR]`: Phase 2's done criterion. For each past edit
//! in FOLDER (a sidecar with its RAW, read only), the taste is learned from the other edits,
//! dtpilot edits the RAW, and darktable renders dtpilot's sidecar, two baselines and the owner's
//! own sidecar; each is compared with the owner's render by CIEDE2000.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use pe_analyze::analyze;
use pe_autopilot::sidecar::{build_sidecar, plan_sidecar};
use pe_autopilot::{StyleLibrary, decide};
use pe_darktable::runner::{Darktable, RenderRequest};
use pe_darktable::write::disable_modules;
use pe_metrics::{LinearImage, compare};
use pe_output::{InputSnapshot, Output, iso_utc};
use pe_report::evaluation::{Candidate, PhotoResult, StyleTry};
use pe_report::{EVALUATION_FILE, EVALUATION_REPORT, Evaluation, render_evaluation};
use pe_taste::{PastEdit, Sample, Taste};

use crate::taste::{Found, find_sidecars};

/// Modules that only change the framing; turned off in the owner's render so it lines up with
/// renders that have none of them.
pub const GEOMETRY: [&str; 4] = ["crop", "clipping", "ashift", "lens"];
/// Longest edge of the compared renders.
const EDGE: u32 = 800;
const WORK: &str = "evaluate";

pub fn run(
    folder: &Path,
    out: &Path,
    styles: &[PathBuf],
    scene_minutes: Option<f64>,
    try_styles: Option<usize>,
) -> Result<String> {
    let folder = pe_core::places::resolve(folder)
        .with_context(|| format!("cannot open {}", folder.display()))?;
    let Found { pairs, .. } = find_sidecars(&folder)?;
    ensure!(
        !pairs.is_empty(),
        "no sidecars with their RAW next to them in {}",
        folder.display()
    );
    let library = StyleLibrary::load(styles)?;
    let inputs: Vec<PathBuf> = pairs
        .iter()
        .flat_map(|(x, r)| [x.clone(), r.clone()])
        .collect();
    let snapshot = InputSnapshot::take(&inputs)?;
    let mut protected = vec![folder.clone()];
    protected.extend(styles.iter().cloned());
    let output = Output::open(out, &protected)?;
    let darktable = Darktable::from_environment()?.with_scratch_root(output.work_dir("darktable")?);
    let version = darktable.version()?;
    ensure!(
        version == "5.6.2",
        "dtpilot needs darktable 5.6.2, found {version}"
    );

    let mut samples = Vec::new();
    // Only the owner's own edits: a sidecar dtpilot wrote is not one.
    let mut pairs = pairs;
    pairs.retain(|(sidecar, _)| PastEdit::load(sidecar).is_ok_and(|e| !e.by_dtpilot));
    for (sidecar, raw) in &pairs {
        let edit = PastEdit::load(sidecar)?;
        let sha = snapshot
            .sha256(raw)
            .context("input missing from the snapshot")?;
        let analysis = analyze(raw, sha, &darktable, &output)?;
        samples.push(Sample { edit, analysis });
    }
    let full = Taste::learn(&samples);
    let most_used = full.styles.iter().find_map(|s| s.style.clone());
    let most_used_style = most_used
        .as_deref()
        .and_then(|name| library.find(name))
        .map(|(_, s)| s.clone());

    let mut photos = Vec::new();
    // For `--try-styles`: what each compared photo needs to be rendered again with a style.
    let mut tries: Vec<Retry> = Vec::new();
    for (i, ((sidecar, raw), sample)) in pairs.iter().zip(&samples).enumerate() {
        if !sample.edit.edited {
            continue;
        }
        let relative = sidecar
            .strip_prefix(&folder)
            .unwrap_or(sidecar)
            .to_path_buf();
        let mut result = PhotoResult {
            sidecar: relative.clone(),
            owner_preview: None,
            owner_style: sample.edit.styles.first().cloned(),
            dtpilot_style: None,
            owner_exposure: sample.edit.exposure.as_ref().map(|_| {
                sample
                    .edit
                    .applied_exposure(sample.analysis.exif.exposure_bias.unwrap_or(0.0))
            }),
            dtpilot_exposure: None,
            dtpilot_reasons: vec![],
            geometry_off: vec![],
            dtpilot: None,
            no_style: None,
            most_used_style: None,
            skipped: None,
            best_style: None,
            style_tries: vec![],
        };
        if sample.analysis.measurements.is_none() {
            result.skipped = Some("not supported by darktable".into());
            photos.push(result);
            continue;
        }
        let shot = shot_seconds(sample.analysis.exif.date_time.as_deref());
        let others: Vec<Sample> = samples
            .iter()
            .enumerate()
            .filter(|(j, s)| {
                *j != i
                    && !same_scene(
                        shot,
                        shot_seconds(s.analysis.exif.date_time.as_deref()),
                        scene_minutes,
                    )
            })
            .map(|(_, s)| s.clone())
            .collect();
        let taste = Taste::learn(&others);
        let mut decision = decide(&sample.analysis, Some(&taste), &library);
        let template = darktable.import_sidecar(raw, &output.work_dir("import")?)?;
        let (dtpilot, _) = plan_sidecar(&template, &mut decision, &library, Some(&taste))?;
        result.dtpilot_style = decision.style.chosen.clone();
        if let Some(e) = &decision.exposure {
            result.dtpilot_exposure = Some(e.applied);
            result.dtpilot_reasons = e.reasons.clone();
        }
        let mut plain = decision.clone();
        plain.style.chosen = None;
        plain.agx = Default::default();
        plain.modules.clear();
        let (no_style, _) = build_sidecar(&template, &plain, None, &[])?;
        let styled = match &most_used_style {
            Some(style) => {
                let mut with_style = plain.clone();
                with_style.style.chosen = Some(style.name.clone());
                build_sidecar(&template, &with_style, Some(style), &[])
                    .ok()
                    .map(|(text, _)| text)
            }
            None => None,
        };
        let owner_text = std::fs::read_to_string(sidecar)
            .with_context(|| format!("cannot read {}", sidecar.display()))?;
        let (owner, off) = disable_modules(&owner_text, &GEOMETRY)?;
        result.geometry_off = off;

        let stem = relative
            .to_string_lossy()
            .trim_end_matches(".xmp")
            .replace(['/', '.'], "_");
        let render = |text: &str, which: &str| -> Result<(PathBuf, LinearImage)> {
            let xmp = output.write_work(
                Path::new(WORK).join(format!("{which}.xmp")),
                text.as_bytes(),
            )?;
            let relative = PathBuf::from(format!("evaluation/{stem}-{which}.jpg"));
            let target = output.reserve(&relative)?;
            let mut request = RenderRequest::new(raw, &target);
            request.xmp = Some(xmp);
            request.max_edge = Some(EDGE);
            darktable.render(&request).with_context(|| {
                format!("darktable could not render {which} for {}", raw.display())
            })?;
            output.record(&relative)?;
            Ok((relative.clone(), LinearImage::load_srgb(&target)?))
        };
        let (owner_path, owner_image) = render(&owner, "yours")?;
        result.owner_preview = Some(owner_path);
        let candidate = |text: &str,
                         which: &str|
         -> Result<std::result::Result<Candidate, String>> {
            let (path, image) = render(text, which)?;
            if (image.width, image.height) != (owner_image.width, owner_image.height) {
                return Ok(Err(format!(
                    "framing differs from yours ({}×{} vs {}×{}): a rotation or a geometry module dtpilot cannot turn off",
                    image.width, image.height, owner_image.width, owner_image.height
                )));
            }
            Ok(Ok(Candidate {
                mean_delta_e: compare(&image, &owner_image)?.mean_delta_e as f64,
                preview: path,
            }))
        };
        match candidate(&dtpilot, "dtpilot")? {
            Ok(c) => result.dtpilot = Some(c),
            Err(why) => result.skipped = Some(why),
        }
        if try_styles.is_some() && result.dtpilot.is_some() {
            tries.push(Retry {
                photo: photos.len(),
                raw: raw.clone(),
                template: template.clone(),
                decision: decision.clone(),
                taste: taste.clone(),
                owner: owner.clone(),
                owner_image: owner_image.clone(),
            });
        }
        if result.skipped.is_none() {
            result.no_style = candidate(&no_style, "no-style")?.ok();
            if let Some(styled) = &styled {
                result.most_used_style = candidate(styled, "style")?.ok();
            }
        }
        photos.push(result);
    }
    let shortlist = match try_styles {
        Some(n) => try_library(&darktable, &output, &library, &tries, n, &mut photos)?,
        None => vec![],
    };
    output.remove_work(WORK)?;
    output.remove_work("import")?;
    output.remove_work("darktable")?;

    let evaluation = Evaluation {
        folder: folder.clone(),
        generated: iso_utc(std::time::SystemTime::now()),
        most_used_style: most_used,
        photos,
        shortlist,
    };
    output.write(
        EVALUATION_FILE,
        serde_json::to_string_pretty(&evaluation)?.as_bytes(),
    )?;
    let page = output.write(EVALUATION_REPORT, render_evaluation(&evaluation).as_bytes())?;
    snapshot.verify()?;

    let s = evaluation.summary();
    let styles_line = match evaluation.best_of_styles() {
        Some((n, d, best)) => format!(
            "with the best of {} shortlisted styles per photo, chosen knowing your edit (a ceiling): \
             {best:.2} against dtpilot's {d:.2} over {n} photos\n",
            evaluation.shortlist.len()
        ),
        None => String::new(),
    };
    let mut report = format!(
        "mean CIEDE2000 to your edits over {} photos: dtpilot {:.2}, no style {:.2}, {}\n\
         dtpilot closest on {} of {}\n{}\nreport: {}\n",
        s.compared,
        s.dtpilot,
        s.no_style,
        match (s.most_used_style, &evaluation.most_used_style) {
            (Some(m), Some(name)) => format!("always {name} {m:.2}"),
            (None, Some(name)) => format!("always {name}: not rendered (no .dtstyle found)"),
            _ => "no styles used".to_owned(),
        },
        s.dtpilot_closest,
        s.compared,
        if evaluation.passed() {
            "PASSED: dtpilot is closer to your edits than both baselines"
        } else {
            "NOT PASSED: dtpilot is not closer than every baseline"
        },
        page.display()
    );
    let skipped = evaluation
        .photos
        .iter()
        .filter(|p| p.skipped.is_some())
        .count();
    if skipped > 0 {
        report.push_str(&format!("{skipped} photos skipped (see the report)\n"));
    }
    report.push_str(&styles_line);
    Ok(report)
}

/// A compared photo, kept to render it again with each style tried.
struct Retry {
    /// Index in the evaluation's photos.
    photo: usize,
    raw: PathBuf,
    template: String,
    decision: pe_autopilot::Decision,
    taste: Taste,
    /// The owner's sidecar (geometry off) and its render at [`EDGE`].
    owner: String,
    owner_image: LinearImage,
}

/// Every [`SCREEN_EVERY`]th photo is a screening photo.
const SCREEN_EVERY: usize = 5;
/// Longest edge of the screening renders.
const SCREEN_EDGE: u32 = 400;

/// `--try-styles N`: renders every style of the library on top of dtpilot's edit of the screening
/// photos (small), keeps the `n` that bring them closest to the owner's renders on average, then
/// renders those on every photo and records each photo's closest one. Returns the shortlist.
fn try_library(
    darktable: &Darktable,
    output: &Output,
    library: &StyleLibrary,
    tries: &[Retry],
    n: usize,
    photos: &mut [PhotoResult],
) -> Result<Vec<StyleTry>> {
    let folder = Path::new(WORK).join("styles");
    let count = std::cell::Cell::new(0usize);
    let render = |retry: &Retry, text: &str, edge: u32| -> Result<LinearImage> {
        // darktable does not overwrite: a new name for every render.
        count.set(count.get() + 1);
        let k = count.get();
        let xmp = output.write_work(folder.join(format!("{k}.xmp")), text.as_bytes())?;
        let jpg = output.work_dir(&folder)?.join(format!("{k}.jpg"));
        let mut request = RenderRequest::new(&retry.raw, &jpg);
        request.xmp = Some(xmp);
        request.max_edge = Some(edge);
        darktable.render(&request)?;
        LinearImage::load_srgb(&jpg)
    };
    // dtpilot's edit with `style` on top (as autopilot applies a chosen style); `None` if the
    // style cannot be applied to this photo.
    let with_style = |retry: &Retry, style: &str| -> Result<Option<String>> {
        let mut decision = retry.decision.clone();
        decision.style.chosen = Some(style.to_owned());
        let (text, _) = plan_sidecar(&retry.template, &mut decision, library, Some(&retry.taste))?;
        Ok(decision.style.chosen.is_some().then_some(text))
    };
    let distance = |a: &LinearImage, b: &LinearImage| -> Result<Option<f64>> {
        if (a.width, a.height) != (b.width, b.height) {
            return Ok(None);
        }
        Ok(Some(compare(a, b)?.mean_delta_e as f64))
    };

    // Screening: small renders of the owner's edit, dtpilot's, and dtpilot's with each style.
    let screen: Vec<&Retry> = tries.iter().step_by(SCREEN_EVERY).collect();
    let mut base = Vec::new();
    for retry in &screen {
        let owner = render(retry, &retry.owner, SCREEN_EDGE)?;
        // dtpilot's own edit, as compared in the evaluation.
        let mut own = retry.decision.clone();
        let (text, _) = plan_sidecar(&retry.template, &mut own, library, Some(&retry.taste))?;
        let own = render(retry, &text, SCREEN_EDGE)?;
        let d = distance(&own, &owner)?.context("framing differs at screening size")?;
        base.push((owner, d));
    }
    let mut scored: Vec<StyleTry> = Vec::new();
    for style in library.styles() {
        let mut changes = Vec::new();
        for (retry, (owner, d)) in screen.iter().zip(&base) {
            let Some(text) = with_style(retry, &style.name)? else {
                break;
            };
            match distance(&render(retry, &text, SCREEN_EDGE)?, owner)? {
                Some(e) => changes.push(e - d),
                None => break,
            }
        }
        // Only styles that apply to every screening photo with the same framing.
        if changes.len() == screen.len() && !changes.is_empty() {
            scored.push(StyleTry {
                style: style.name.clone(),
                mean_delta_e: changes.iter().sum::<f64>() / changes.len() as f64,
            });
        }
    }
    let shortlist = shortlist(scored, n);

    // Every photo with each shortlisted style, at the evaluation's size.
    for retry in tries {
        let mut best: Option<StyleTry> = None;
        let mut all = Vec::new();
        for s in &shortlist {
            let Some(text) = with_style(retry, &s.style)? else {
                continue;
            };
            let Some(e) = distance(&render(retry, &text, EDGE)?, &retry.owner_image)? else {
                continue;
            };
            let tried = StyleTry {
                style: s.style.clone(),
                mean_delta_e: e,
            };
            if best.as_ref().is_none_or(|b| e < b.mean_delta_e) {
                best = Some(tried.clone());
            }
            all.push(tried);
        }
        photos[retry.photo].best_style = best;
        photos[retry.photo].style_tries = all;
    }
    output.record_work(&folder)?;
    output.remove_work(&folder)?;
    Ok(shortlist)
}

/// The `n` styles with the lowest mean change, best first (ties by name).
fn shortlist(mut scored: Vec<StyleTry>, n: usize) -> Vec<StyleTry> {
    scored.sort_by(|a, b| {
        a.mean_delta_e
            .total_cmp(&b.mean_delta_e)
            .then(a.style.cmp(&b.style))
    });
    scored.truncate(n);
    scored
}

/// Seconds since an arbitrary epoch from EXIF's `YYYY:MM:DD HH:MM:SS` (days counted from year 0
/// with a proleptic Gregorian calendar; only differences are used). `None` if it does not parse.
fn shot_seconds(date_time: Option<&str>) -> Option<i64> {
    let text = date_time?.trim();
    let (date, time) = text.split_once(' ')?;
    let d: Vec<i64> = date
        .split(':')
        .map(|p| p.parse().ok())
        .collect::<Option<_>>()?;
    let t: Vec<i64> = time
        .split(':')
        .map(|p| p.parse().ok())
        .collect::<Option<_>>()?;
    let ([y, m, day], [hh, mm, ss]) = (d[..].try_into().ok()?, t[..].try_into().ok()?);
    // Days from civil (Howard Hinnant's algorithm).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe;
    Some(days * 86_400 + hh * 3600 + mm * 60 + ss)
}

/// Whether two photos were shot within `minutes` of each other (never without `minutes` or a
/// capture time).
fn same_scene(a: Option<i64>, b: Option<i64>, minutes: Option<f64>) -> bool {
    match (a, b, minutes) {
        (Some(a), Some(b), Some(m)) => ((a - b).abs() as f64) < m * 60.0,
        _ => false,
    }
}

#[cfg(test)]
mod scene_tests {
    use super::*;

    #[test]
    fn the_shortlist_keeps_the_styles_that_bring_photos_closest() {
        let t = |s: &str, d: f64| StyleTry {
            style: s.into(),
            mean_delta_e: d,
        };
        let list = shortlist(
            vec![t("b", 0.5), t("a", -1.0), t("c", -1.0), t("d", 2.0)],
            3,
        );
        let names: Vec<&str> = list.iter().map(|s| s.style.as_str()).collect();
        assert_eq!(names, ["a", "c", "b"]);
        assert!(shortlist(vec![], 3).is_empty());
    }

    #[test]
    fn photos_shot_close_together_are_one_scene() {
        let t = |s: &str| shot_seconds(Some(s));
        assert_eq!(
            t("2026:09:07 10:00:30").unwrap() - t("2026:09:07 10:00:00").unwrap(),
            30
        );
        // Across midnight, a month end and a leap day.
        assert_eq!(
            t("2028:03:01 00:00:10").unwrap() - t("2028:02:29 23:59:50").unwrap(),
            20
        );
        assert_eq!(
            t("2027:01:01 00:00:00").unwrap() - t("2026:12:31 00:00:00").unwrap(),
            86_400
        );
        assert_eq!(t("not a date"), None);
        let (a, b) = (t("2026:09:07 10:00:00"), t("2026:09:07 10:04:00"));
        assert!(same_scene(a, b, Some(5.0)));
        assert!(!same_scene(a, b, Some(3.0)));
        assert!(!same_scene(a, b, None));
        assert!(!same_scene(a, None, Some(5.0)));
    }
}
