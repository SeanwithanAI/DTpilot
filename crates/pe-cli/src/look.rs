//! `dtpilot autopilot --look REFERENCE`: look matching (Phase 3). After dtpilot's own edit of a
//! photo, its tone and color settings are moved toward the reference's look: AgX brightness and
//! contrast, color balance rgb's global chroma, then the color
//! equalizer's saturation by hue (the knobs of style mimic, but per photo and
//! starting from dtpilot's edit; the tints stay the edit's). The target is the look `strength` of the way from the edit's
//! look to the reference's (the owner chose halfway by default, 2026-12-22). Every candidate is
//! rendered by darktable and measured; the brightest areas, vignette and grain are not touched.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use pe_ai::Provider;
use pe_analyze::Exif;
use pe_autopilot::scene::classify;
use pe_autopilot::sidecar::append_look;
use pe_autopilot::{LookMatch, LookReference, Scene};
use pe_darktable::Sidecar;
use pe_darktable::runner::{Darktable, RenderRequest};
use pe_metrics::{LinearImage, LookStats};
use pe_mimic::look::{BLACK_SHIFT, CAST_KNOBS, Cast, LookBase, bounds_around};
use pe_mimic::search::minimize;
use pe_mimic::{COLOR_EQUALIZER, HIGHLIGHTS, KNOBS, SATURATION_PENALTY, Settings};
use pe_output::Output;

use crate::classify::preview_of;

/// The knobs of the first stage: AgX brightness and contrast, and color balance rgb's global
/// chroma. The shadows' and highlights' tints stay the edit's: a reference's near-neutral
/// highlights are often tinted by its lights (a night street's signs and lamps), and matching them made
/// every photo too warm (the owner, 2026-12-22).
const TONE: std::ops::Range<usize> = 0..3;
/// Longest edge of the renders the search measures (as style mimic's).
const FIT_EDGE: u32 = 400;
/// Default strength: halfway (the owner's choice).
pub const DEFAULT_STRENGTH: f64 = 0.5;
/// Default renders per photo, both stages together (about two seconds each).
pub const DEFAULT_RENDERS: usize = 80;
/// The fewest renders: enough for the color equalizer stage's share (3/8) to hold its starting
/// simplex of 9.
pub const MIN_RENDERS: usize = 24;
/// Default and fewest renders of `--look-closest`, which has four stages.
pub const CLOSEST_RENDERS: usize = 120;
pub const MIN_CLOSEST_RENDERS: usize = 40;
/// Lights are darkened only when the edit's brightest pixels are lighter than the reference's by
/// more than this (OKLab lightness).
const BRIGHTER: f32 = 0.03;
/// What shifting a hue node costs, in look distance units for a full shift (its bound, 60°): a hue
/// the photo hardly has would otherwise drift anywhere and tint a few windows purple.
const HUE_PENALTY: f64 = 0.3;
/// A cool color that fills this share of the photo shifts almost freely; a rarer one pays more.
const HUE_SHARE: f32 = 0.02;
/// The hue sectors of [`LookStats::hue_share`] that hold the cyan, blue and lavender nodes.
const NODE_SECTORS: [usize; 3] = [3, 4, 5];
/// A reference whose darkest 5 % are lighter than this (OKLab) has faded, matte blacks. Copied as it
/// is, it made a brighter photo hazy, then gray; the three limits below apply to such a reference
/// only, as they made the others' results worse (the owner's choice, 2026-12-23).
const FADED_BLACK: f32 = 0.18;
/// The highest OKLab lightness (5th and 25th percentile) that shadows are opened to.
const OPEN_SHADOWS: [f32; 2] = [0.08, 0.16];
/// How far color balance rgb's global chroma may fall below the edit's: a photo drained of color can
/// measure close to such a reference.
const LEAST_CHROMA: f64 = 0.2;
/// How far the white balance may move toward green or magenta (y).
const LEAST_GREEN: f64 = 0.005;
/// What it costs, in look distance units, when the lean gives a color to the whole photo's worth of
/// gray pixels. Such pixels leave the near-neutral ones the tint compares, so nothing else
/// notices a road and walls that turned cyan.
const SPREAD_PENALTY: f64 = 15.0;
/// How much brighter [`closest_target`] may imagine a reference: a near-black one says little.
const BRIGHTEST_REFERENCE: f32 = 2.0;
/// The searches stop when their candidates differ by less than this (look distance units).
const TONE_TOLERANCE: f64 = 0.05;
const COLOR_TOLERANCE: f64 = 0.01;
const WORK: &str = "look";

/// The look reference and how to match it.
pub struct Look {
    pub reference: PathBuf,
    /// The reference's look, measured at [`FIT_EDGE`].
    pub stats: LookStats,
    pub strength: f64,
    pub renders: usize,
    /// As close as the settings get (`--look-closest`): the colors' lean and blown lights too.
    pub closest: bool,
}

impl Look {
    /// Reads the reference (any sRGB image) and measures its look.
    pub fn load(reference: &Path, strength: f64, renders: usize, closest: bool) -> Result<Self> {
        ensure!(
            (0.0..=1.0).contains(&strength),
            "--look-strength must be between 0 and 1"
        );
        let least = if closest {
            MIN_CLOSEST_RENDERS
        } else {
            MIN_RENDERS
        };
        // Each stage first renders its starting simplex (one more than its knobs): 4 and 9.
        ensure!(renders >= least, "--look-renders must be at least {least}");
        let image = LinearImage::load_srgb(reference)
            .with_context(|| format!("cannot read the look reference {}", reference.display()))?;
        let factor = (image.width.max(image.height) / FIT_EDGE as usize).max(1);
        Ok(Self {
            reference: reference.to_path_buf(),
            stats: LookStats::of(&image.downscale(factor)),
            strength,
            renders,
            closest,
        })
    }
}

/// Which look `autopilot` moves the photos toward.
pub enum Looks<'a> {
    /// The same reference for every photo (`--look`).
    One(&'a Path),
    /// One of a folder's references for each photo's scene, or none (`--looks`), from the AI's
    /// labels if there is a provider (`--ai`), else from the rules.
    PerScene {
        folder: &'a Path,
        ai: Option<&'a dyn Provider>,
    },
}

/// The images in a folder of look references and its subfolders, sorted. Hidden files and folders and
/// symbolic links are left out.
pub fn find_references(folder: &Path) -> Result<Vec<PathBuf>> {
    let folder = pe_core::places::resolve(folder)
        .with_context(|| format!("cannot open {}", folder.display()))?;
    let mut found = Vec::new();
    let mut stack = vec![folder.clone()];
    while let Some(dir) = stack.pop() {
        for entry in
            std::fs::read_dir(&dir).with_context(|| format!("cannot list {}", dir.display()))?
        {
            let entry = entry?;
            let path = entry.path();
            if entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            let kind = entry.file_type()?;
            if kind.is_dir() {
                stack.push(path);
            } else if kind.is_file()
                && path.extension().is_some_and(|e| {
                    ["jpg", "jpeg", "png"]
                        .contains(&e.to_string_lossy().to_ascii_lowercase().as_str())
                })
            {
                found.push(path);
            }
        }
    }
    ensure!(
        !found.is_empty(),
        "no look references (.jpg, .png) in {}",
        folder.display()
    );
    found.sort();
    Ok(found)
}

/// The scene of each reference: the rules' light from its EXIF and, with a provider, the AI's
/// labels. A reference the AI does not answer about is still used by the rules.
pub fn describe_references(
    paths: &[PathBuf],
    ai: Option<&dyn Provider>,
) -> Result<Vec<LookReference>> {
    paths
        .iter()
        .map(|path| {
            let label = match ai {
                Some(ai) => {
                    let preview = preview_of(LinearImage::load_srgb(path)?)?;
                    classify(ai, preview).ok()
                }
                None => None,
            };
            Ok(LookReference {
                path: path.clone(),
                scene: Scene::new(&Exif::read(path)?, label),
            })
        })
        .collect()
}

/// The darkest a look may make a photo: its median lightness stays at least this share of the
/// edit's. The references are much darker than dtpilot's edits, and halfway to them hid people in
/// shadow (the owner, 2026-12-23).
pub const DARKEST: f32 = 0.9;

/// Look matching's target for a photo whose edit looks like `own`: `strength` of the way to the
/// reference in color and in brightness (the median lightness), but with the edit's own contrast
/// relative to its brightness: its lightness percentiles are all scaled by the median's change, as
/// a change of exposure scales them. Matching the reference's tonal spread made the photos too
/// contrasty (the owner, 2026-12-22), and so did keeping the spread while darkening: the same
/// spread around a darker median reads as more contrast.
pub fn target(own: &LookStats, reference: &LookStats, strength: f64) -> LookStats {
    let mut target = own.toward(reference, strength as f32);
    if own.lightness[2] > 0.0 {
        let scale = (target.lightness[2] / own.lightness[2]).max(DARKEST);
        target.lightness = own.lightness.map(|l| (l * scale).clamp(0.0, 1.0));
    }
    target
}

/// The target of `--look-closest`: [`target`], with the reference's colors as they would be if it
/// were exposed as brightly as the target. An exposure change scales OKLab lightness and chroma
/// together, and [`DARKEST`] keeps a photo brighter than most references: copying the small chroma
/// of a dark reference onto a brighter photo turned it gray.
fn closest_target(own: &LookStats, reference: &LookStats, strength: f64) -> LookStats {
    let mut exposed = reference.clone();
    let lightness = target(own, reference, strength).lightness[2];
    if reference.lightness[2] > 0.0 {
        let scale = (lightness / reference.lightness[2]).clamp(1.0, BRIGHTEST_REFERENCE);
        exposed.chroma = exposed.chroma.map(|c| c * scale);
        exposed.hue_chroma = exposed.hue_chroma.map(|c| c * scale);
        exposed.tint = exposed.tint.map(|t| t.map(|v| v * scale));
        exposed.cast = exposed.cast.map(|t| t.map(|v| v * scale));
    }
    let mut target = target(own, &exposed, strength);
    // The edit may have clipped its shadows: they are to be at least as open, next to the median,
    // as the reference's, but stay real blacks when the reference's are faded.
    if reference.lightness[2] > 0.0 {
        for i in 0..2 {
            let open = target.lightness[2] * reference.lightness[i] / reference.lightness[2];
            let open = if faded(reference) {
                open.min(OPEN_SHADOWS[i])
            } else {
                open
            };
            target.lightness[i] = target.lightness[i].max(open);
        }
    }
    target
}

/// A photo starting further than this from its target is matched in full quality throughout: the
/// search goes far, and small errors on the way end in another edit.
const FAR: f32 = 6.0;

/// How a trial edit is rendered.
#[derive(Clone, Copy)]
enum Trial {
    /// Fast, its measurements corrected by the last checkpoint.
    Fast,
    /// In full quality: slow, exact.
    Full,
    /// Fast and in full quality, for the measurements themselves and the next corrections.
    Checkpoint,
}

/// dtpilot's `sidecar` for `raw` moved toward the look: the new sidecar text and what happened.
pub fn match_look(
    darktable: &Darktable,
    output: &Output,
    raw: &Path,
    sidecar: &str,
    look: &Look,
) -> Result<(String, LookMatch)> {
    let base = LookBase::of(&Sidecar::parse(sidecar)?.modules())?;
    let start = base.start()?;
    let bounds = bounds_around(&start);
    let folder = Path::new(WORK);
    let mut count = 0usize;
    // Trial edits are rendered fast, shrunk before processing. What that changes in the
    // measurements is measured at each checkpoint, and corrected until the next.
    let mut checked: Option<(LookStats, LookStats)> = None;
    let mut one = |text: &str, full_quality: bool| -> Result<LookStats> {
        // darktable does not overwrite: a new name for every render.
        count += 1;
        let xmp = output.write_work(folder.join(format!("{count}.xmp")), text.as_bytes())?;
        let jpg = output.work_dir(folder)?.join(format!("{count}.jpg"));
        let mut request = RenderRequest::new(raw, &jpg);
        request.xmp = Some(xmp);
        request.max_edge = Some(FIT_EDGE);
        request.full_quality = full_quality;
        darktable
            .render(&request)
            .with_context(|| format!("look render {count} of {}", raw.display()))?;
        Ok(LookStats::of(&LinearImage::load_srgb(&jpg)?))
    };
    let mut render = |text: &str, trial: Trial| -> Result<LookStats> {
        if matches!(trial, Trial::Full) {
            return one(text, true);
        }
        let fast = one(text, false)?;
        match trial {
            Trial::Checkpoint => {
                let full = one(text, true)?;
                checked = Some((full.clone(), fast));
                Ok(full)
            }
            Trial::Fast | Trial::Full => Ok(match &checked {
                Some((full, at)) => fast.corrected(full, at),
                None => fast,
            }),
        }
    };
    let own = render(
        sidecar,
        if look.closest {
            Trial::Checkpoint
        } else {
            Trial::Full
        },
    )?;
    if look.closest {
        let (text, mut result) = match_closest(sidecar, &base, &own, look, &mut render)?;
        result.renders = count;
        output.record_work(folder)?;
        output.remove_work(folder)?;
        return Ok((text, result));
    }
    let target = target(&own, &look.stats, look.strength);
    let text_for = |values: &[f64]| -> Result<String> {
        append_look(
            sidecar,
            &base.entries(&Settings::clamped_to(values, &bounds))?,
        )
    };
    let mut distance = |values: &[f64]| -> Result<f64> {
        Ok(render(&text_for(values)?, Trial::Full)?
            .distance(&target)
            .tone_and_color() as f64)
    };

    // Stage 1: tone and tint. Stage 2: saturation by hue, paying for moving a node away from the
    // edit's own value (as style mimic pays for moving it from 1).
    let mut values = start.values.clone();
    let mut tone = |v: &[f64]| -> Result<f64> {
        let mut all = start.values.clone();
        all[TONE].copy_from_slice(v);
        distance(&all)
    };
    let first = minimize(
        &mut tone,
        &start.values[TONE],
        &bounds[TONE],
        look.renders * 5 / 8,
        TONE_TOLERANCE,
    )?;
    values[TONE].copy_from_slice(&first.best);
    let after_tone = values.clone();
    let own_saturation = start.values[COLOR_EQUALIZER].to_vec();
    let mut color = |v: &[f64]| -> Result<f64> {
        let mut all = after_tone.clone();
        all[COLOR_EQUALIZER].copy_from_slice(v);
        let price = SATURATION_PENALTY
            * v.iter()
                .zip(&own_saturation)
                .map(|(s, o)| (s - o).powi(2))
                .sum::<f64>();
        Ok(distance(&all)? + price)
    };
    let second = minimize(
        &mut color,
        &start.values[COLOR_EQUALIZER],
        &bounds[COLOR_EQUALIZER],
        (look.renders * 3 / 8).max(1),
        COLOR_TOLERANCE,
    )?;
    values[COLOR_EQUALIZER].copy_from_slice(&second.best);

    // The result, rendered once more: its distances are the report's.
    let settings = Settings::clamped_to(&values, &bounds);
    let text = text_for(&settings.values)?;
    let matched = render(&text, Trial::Full)?;
    let renders = count;
    output.record_work(folder)?;
    output.remove_work(folder)?;
    let changes = KNOBS
        .iter()
        .zip(start.values.iter().zip(&settings.values))
        .filter(|(_, (a, b))| (**a as f32) != (**b as f32))
        .map(|(k, (a, b))| format!("{} {a:.3} → {b:.3}", k.label))
        .collect();
    Ok((
        text,
        LookMatch {
            reference: look.reference.clone(),
            strength: look.strength,
            before: own.distance(&look.stats).tone_and_color() as f64,
            after: matched.distance(&look.stats).tone_and_color() as f64,
            to_target: matched.distance(&target).tone_and_color() as f64,
            changes,
            renders,
        },
    ))
}

/// Whether the reference has faded, matte blacks ([`FADED_BLACK`]).
fn faded(reference: &LookStats) -> bool {
    reference.lightness[0] > FADED_BLACK
}

/// The share of the photo that `now` colors warm or cool and neither the photo `before` the lean nor
/// the target did.
fn spread(now: &LookStats, before: &LookStats, target: &LookStats) -> f64 {
    (0..2)
        .map(|i| (now.cast_share[i] - before.cast_share[i].max(target.cast_share[i])).max(0.0))
        .sum::<f32>() as f64
}

/// Look matching's bounds, but for a faded reference with at most [`LEAST_CHROMA`] of the overall
/// color taken away.
fn closest_bounds(start: &Settings, reference: &LookStats) -> Vec<(f64, f64)> {
    let mut bounds = bounds_around(start);
    if faded(reference) {
        let chroma = TONE.end - 1;
        bounds[chroma].0 = bounds[chroma].0.max(start.values[chroma] - LEAST_CHROMA);
    }
    bounds
}

/// `--look-closest`: the color all the way to the reference, the brightness as far
/// as [`DARKEST`] lets it. Four stages, each keeping the values before it: tone and chroma; blown
/// lights, darkened behind a brightness mask when they are brighter than the reference's; the
/// lean of the colors (white balance and the hue of the cool colors); saturation by hue. A stage
/// that does not come closer changes nothing.
fn match_closest(
    sidecar: &str,
    base: &LookBase,
    own: &LookStats,
    look: &Look,
    render: &mut dyn FnMut(&str, Trial) -> Result<LookStats>,
) -> Result<(String, LookMatch)> {
    let start = base.start()?;
    let bounds = closest_bounds(&start, &look.stats);
    let target = closest_target(own, &look.stats, look.strength);
    let far = own.distance(&target).closeness() > FAR;
    let mut render = |text: &str, trial: Trial| render(text, if far { Trial::Full } else { trial });
    let edit = |values: &[f64], cast: &[f64], black: f64| -> Result<String> {
        let settings = Settings::clamped_to(values, &bounds);
        let cast = Cast {
            black,
            ..Cast::of(cast)
        };
        append_look(sidecar, &base.entries_with(&settings, &cast)?)
    };
    let mut values = start.values.clone();
    let mut cast = vec![0.0; CAST_KNOBS.len()];

    // The brightness and contrast found here decide what every later stage does, and the fast
    // renders can lead them astray; with a faded reference's limits they do not.
    let trial = if faded(&look.stats) {
        Trial::Fast
    } else {
        Trial::Full
    };
    let mut tone = |v: &[f64]| -> Result<f64> {
        let mut all = start.values.clone();
        all[TONE].copy_from_slice(&v[TONE]);
        Ok(render(&edit(&all, &cast, v[TONE.end])?, trial)?
            .distance(&target)
            .closeness() as f64)
    };
    let mut tone_start = start.values[TONE].to_vec();
    tone_start.push(0.0);
    let mut tone_bounds = bounds[TONE].to_vec();
    tone_bounds.push(BLACK_SHIFT);
    let found = minimize(
        &mut tone,
        &tone_start,
        &tone_bounds,
        look.renders / 4,
        TONE_TOLERANCE,
    )?;
    values[TONE].copy_from_slice(&found.best[TONE]);
    let black = found.best[TONE.end];
    let text_for = |values: &[f64], cast: &[f64]| edit(values, cast, black);

    let after_tone = render(&text_for(&values, &cast)?, Trial::Checkpoint)?;
    let blown = after_tone.highlights[1] > look.stats.highlights[1] + BRIGHTER;
    if blown && !base.second_exposure {
        let before = values.clone();
        let score = |s: &LookStats| {
            let d = s.distance(&target);
            (d.closeness() + d.highlights) as f64
        };
        let mut lights = |v: &[f64]| -> Result<f64> {
            let mut all = before.clone();
            all[HIGHLIGHTS].copy_from_slice(v);
            Ok(score(&render(&text_for(&all, &cast)?, Trial::Fast)?))
        };
        let found = minimize(
            &mut lights,
            &[-1.0, 3.0],
            &bounds[HIGHLIGHTS],
            look.renders / 6,
            TONE_TOLERANCE,
        )?;
        let mut darker = before.clone();
        darker[HIGHLIGHTS].copy_from_slice(&found.best);
        if score(&render(&text_for(&darker, &cast)?, Trial::Checkpoint)?) < score(&after_tone) {
            values = darker;
        }
    }

    let limits: Vec<(f64, f64)> = CAST_KNOBS
        .iter()
        .enumerate()
        .map(|(i, k)| match i {
            // Without color calibration there is no white balance to move.
            0 | 1 if base.calibration.is_none() => (0.0, f64::MIN_POSITIVE),
            1 if faded(&look.stats) => (-LEAST_GREEN, LEAST_GREEN),
            _ => (k.min, k.max),
        })
        .collect();
    let before_lean = render(&text_for(&values, &cast)?, Trial::Checkpoint)?;
    let mut lean = |v: &[f64]| -> Result<f64> {
        let price = HUE_PENALTY
            * v.iter()
                .zip(&CAST_KNOBS)
                .skip(2)
                .zip(NODE_SECTORS)
                .map(|((h, k), sector)| {
                    let rare = (HUE_SHARE / own.hue_share[sector].max(HUE_SHARE)) as f64;
                    rare * (h / k.max).powi(2)
                })
                .sum::<f64>();
        let now = render(&text_for(&values, v)?, Trial::Fast)?;
        let spread = SPREAD_PENALTY * spread(&now, &before_lean, &target);
        Ok(now.distance(&target).closeness() as f64 + price + spread)
    };
    let found = minimize(
        &mut lean,
        &cast.clone(),
        &limits,
        look.renders / 3,
        COLOR_TOLERANCE,
    )?;
    cast = found.best;

    if !far {
        render(&text_for(&values, &cast)?, Trial::Checkpoint)?;
    }
    let before = values.clone();
    let mut color = |v: &[f64]| -> Result<f64> {
        let mut all = before.clone();
        all[COLOR_EQUALIZER].copy_from_slice(v);
        let price = SATURATION_PENALTY
            * v.iter()
                .zip(&start.values[COLOR_EQUALIZER])
                .map(|(s, o)| (s - o).powi(2))
                .sum::<f64>();
        Ok(render(&text_for(&all, &cast)?, Trial::Fast)?
            .distance(&target)
            .closeness() as f64
            + price)
    };
    let found = minimize(
        &mut color,
        &start.values[COLOR_EQUALIZER],
        &bounds[COLOR_EQUALIZER],
        look.renders / 4,
        COLOR_TOLERANCE,
    )?;
    values[COLOR_EQUALIZER].copy_from_slice(&found.best);

    let settings = Settings::clamped_to(&values, &bounds);
    let text = text_for(&settings.values, &cast)?;
    let matched = render(&text, Trial::Full)?;
    let darkened = (settings.values[HIGHLIGHTS.start] as f32) != 0.0;
    let mut changes: Vec<String> = KNOBS
        .iter()
        .enumerate()
        .zip(start.values.iter().zip(&settings.values))
        .filter(|((i, _), (a, b))| !HIGHLIGHTS.contains(i) && (**a as f32) != (**b as f32))
        .map(|((_, k), (a, b))| format!("{} {a:.3} → {b:.3}", k.label))
        .collect();
    if (black as f32) != 0.0 {
        changes.push(format!("AgX black point {black:+.2} EV"));
    }
    if darkened {
        changes.push(format!(
            "brightest areas {:+.2} EV behind a brightness mask (exposure, \"dtpilot highlights\")",
            settings.values[HIGHLIGHTS.start]
        ));
    }
    changes.extend(
        CAST_KNOBS
            .iter()
            .zip(&cast)
            .filter(|(_, c)| (**c as f32) != 0.0)
            .map(|(k, c)| format!("{} {c:+.3}", k.label)),
    );
    Ok((
        text,
        LookMatch {
            reference: look.reference.clone(),
            strength: look.strength,
            // To the target: the photo may not get as dark as the reference, on purpose.
            before: own.distance(&target).closeness() as f64,
            after: matched.distance(&target).closeness() as f64,
            to_target: matched.distance(&target).closeness() as f64,
            changes,
            renders: 0,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look(lightness: [f32; 5], chroma: f32) -> LookStats {
        LookStats {
            lightness,
            highlights: [lightness[4]; 2],
            vignette: 0.0,
            grain: None,
            chroma: [chroma; 3],
            tint: [[0.0; 2]; 3],
            band_share: [0.3; 3],
            hue_chroma: [chroma; 6],
            hue_share: [0.1; 6],
            cast: [[0.0; 2]; 2],
            cast_share: [0.3; 2],
        }
    }

    #[test]
    fn clipped_shadows_are_to_open_as_far_as_the_references() {
        let own = look([0.0, 0.05, 0.2, 0.3, 0.5], 0.05);
        let reference = look([0.06, 0.12, 0.2, 0.3, 0.5], 0.05);
        let t = closest_target(&own, &reference, 1.0);
        assert!((t.lightness[0] - 0.06).abs() < 1e-5);
        assert!((t.lightness[1] - 0.12).abs() < 1e-5);
        // Faded blacks are not copied.
        let matte = look([0.19, 0.195, 0.2, 0.3, 0.5], 0.05);
        let t = closest_target(&own, &matte, 1.0);
        assert_eq!(t.lightness[..2], OPEN_SHADOWS);
        // Shadows more open than the reference's stay.
        let open = look([0.3, 0.35, 0.4, 0.6, 0.8], 0.05);
        let t = closest_target(&open, &reference, 1.0);
        assert!((t.lightness[0] / t.lightness[2] - 0.75).abs() < 1e-5);
    }

    #[test]
    fn references_are_found_in_subfolders_but_not_hidden_ones() {
        let dir = tempfile::tempdir().unwrap();
        let root = pe_core::places::resolve(dir.path()).unwrap();
        for f in [
            "b.JPG",
            "Night/a.png",
            "Night/note.txt",
            ".trash/c.jpg",
            ".d.jpg",
        ] {
            let path = root.join(f);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "x").unwrap();
        }
        let found = find_references(&root).unwrap();
        assert_eq!(found, [root.join("Night/a.png"), root.join("b.JPG")]);
    }

    #[test]
    fn gray_turned_into_color_counts_as_spread() {
        let with = |warm: f32, cool: f32| LookStats {
            cast_share: [warm, cool],
            ..look([0.1, 0.2, 0.3, 0.4, 0.5], 0.05)
        };
        let (before, target) = (with(0.3, 0.12), with(0.2, 0.15));
        assert_eq!(spread(&with(0.3, 0.15), &before, &target), 0.0);
        assert_eq!(spread(&with(0.1, 0.05), &before, &target), 0.0);
        assert!((spread(&with(0.35, 0.25), &before, &target) - 0.15).abs() < 1e-6);
    }

    #[test]
    fn only_the_owners_matte_references_count_as_faded() {
        for (name, expected) in [
            ("photo-45.jpg", false),
            ("photo-46.jpg", false),
            ("photo-49.jpg", false),
            ("photo-48.jpg", true),
            ("photo-64.jpg", true),
        ] {
            let Some(path) = pe_testkit::reference_file(&format!("look-references/{name}")) else {
                return;
            };
            let stats = Look::load(&path, 1.0, 120, true).unwrap().stats;
            assert_eq!(faded(&stats), expected, "{name}: {:?}", stats.lightness);
        }
    }

    #[test]
    fn a_faded_reference_cannot_drain_the_color() {
        let mut start = Settings::neutral(3.0);
        start.values[2] = 0.15;
        let matte = look([0.2, 0.22, 0.25, 0.31, 0.45], 0.05);
        let bounds = closest_bounds(&start, &matte);
        assert!((bounds[2].0 + 0.05).abs() < 1e-9);
        assert_eq!(bounds[2].1, bounds_around(&start)[2].1);
        assert_eq!(bounds[1], bounds_around(&start)[1]);
        // Real blacks: nothing is limited.
        let real = look([0.06, 0.1, 0.15, 0.23, 0.44], 0.05);
        assert_eq!(closest_bounds(&start, &real), bounds_around(&start));
    }

    #[test]
    fn a_dark_references_color_is_taken_at_the_photos_brightness() {
        let own = look([0.2, 0.4, 0.6, 0.7, 0.8], 0.10);
        let dark = look([0.1, 0.2, 0.36, 0.4, 0.5], 0.06);
        // The photo may only darken to 0.54: the reference at 0.54 instead of 0.36 has 1.5 times
        // the chroma.
        let t = closest_target(&own, &dark, 1.0);
        assert!((t.lightness[2] - 0.54).abs() < 1e-6);
        assert!((t.chroma[0] - 0.09).abs() < 1e-6, "{:?}", t.chroma);
        // At most twice, and a brighter reference is taken as it is.
        let night = look([0.01, 0.02, 0.05, 0.1, 0.5], 0.02);
        assert!((closest_target(&own, &night, 1.0).chroma[0] - 0.04).abs() < 1e-6);
        let bright = look([0.3, 0.6, 0.8, 0.9, 1.0], 0.06);
        assert!((closest_target(&own, &bright, 1.0).chroma[0] - 0.06).abs() < 1e-6);
    }

    #[test]
    fn the_target_keeps_the_edits_contrast_and_moves_brightness_and_color() {
        let own = look([0.2, 0.4, 0.5, 0.6, 0.8], 0.10);
        let night = look([0.02, 0.05, 0.1, 0.2, 0.7], 0.04);
        let t = target(&own, &night, 0.5);
        // Halfway would be 0.3; the look darkens no further than DARKEST. Every percentile is
        // scaled with the median: the same spread relative to it.
        for (a, b) in t.lightness.iter().zip(&own.lightness) {
            assert!((a - b * DARKEST).abs() < 1e-6, "{:?}", t.lightness);
        }
        // A smaller change is not limited.
        let dusk = look([0.1, 0.3, 0.46, 0.6, 0.8], 0.04);
        assert!((target(&own, &dusk, 0.5).lightness[2] - 0.48).abs() < 1e-6);
        let relative = |l: &[f32; 5]| (l[4] - l[0]) / l[2];
        assert!((relative(&t.lightness) - relative(&own.lightness)).abs() < 1e-5);
        assert!((t.chroma[0] - 0.07).abs() < 1e-6);
        assert_eq!(target(&own, &night, 0.0), own);
        // Brighter stays within white.
        let t = target(&night, &own, 1.0);
        assert!(t.lightness.iter().all(|l| *l <= 1.0));
    }
}
