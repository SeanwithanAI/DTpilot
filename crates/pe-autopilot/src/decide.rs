//! What to do with one photo, from its analysis and the owner's taste. Pure: no files, no
//! darktable. Every choice carries its reason, for the report.

use pe_analyze::{Analysis, Measurements, Support};
use pe_taste::{Features, MIDDLE_GREY, Taste};
use serde::{Deserialize, Serialize};

use crate::styles::StyleLibrary;

/// darktable's scene-referred exposure preset, used without a taste.
pub const DEFAULT_EXPOSURE: f64 = 0.7;
/// How many of the owner's nearest past edits the report names.
const NEAREST: usize = 3;
/// Without a taste: the darkest key a result may have, and how far the brightest 5 % may go over
/// middle grey (about where AgX's default white point sits).
const DEFAULT_RESULT_KEY_LOW: f64 = -4.5;
const DEFAULT_HIGHLIGHT_EV: f64 = 3.5;
/// The most exposure dtpilot gives, in EV, whatever the guards say.
const MAX_EXPOSURE: f64 = 4.0;
/// Below this confidence a photo is listed to edit by hand and gets no style.
pub const LOW_CONFIDENCE: f64 = 0.5;
/// A style is applied only if the photo is at least this close to the photos it was used on
/// (in [`Features::distance`] units) …
const STYLE_MAX_DISTANCE: f64 = 2.5;
/// … and clearly closer to them than to the photos edited without a style.
const STYLE_MARGIN: f64 = 0.8;
/// A style needs at least this many past photos to be chosen automatically.
const STYLE_MIN_PHOTOS: usize = 2;

/// The global exposure decided for a photo.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExposureDecision {
    /// The change to the capture, in EV (what the photo gets after any camera exposure
    /// compensation is taken out).
    pub applied: f64,
    /// The exposure module's slider: `applied` plus the camera's exposure compensation, since the
    /// module's "compensate camera exposure" stays on as in darktable's preset.
    pub slider: f64,
    pub reasons: Vec<String>,
    /// Whether a guard changed the learned value.
    pub guarded: bool,
}

/// The style decided for a photo.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StyleDecision {
    /// `None`: no style.
    pub chosen: Option<String>,
    /// The nearest style the photo did not get, and its distance, for the report.
    pub runner_up: Option<(String, f64)>,
    pub reason: String,
}

/// AgX's black and white points decided for a photo; `None` for an end keeps darktable's value.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AgxDecision {
    pub black_ev: Option<f64>,
    pub white_ev: Option<f64>,
    pub reason: String,
}

impl AgxDecision {
    /// Whether anything is changed.
    pub fn changes(&self) -> bool {
        self.black_ev.is_some() || self.white_ev.is_some()
    }
}

/// A module added with the owner's usual settings; `overrides` are settings computed for this
/// photo (the tone equalizer's mask).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModuleDecision {
    pub operation: String,
    pub overrides: Vec<(String, f64)>,
    pub reason: String,
}

/// Everything decided for one photo.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Decision {
    pub file_name: String,
    pub camera: String,
    /// `None` for an unsupported photo (nothing is written for it).
    pub exposure: Option<ExposureDecision>,
    pub white_balance: String,
    /// The shift applied to color calibration's illuminant, in mired.
    #[serde(default)]
    pub white_balance_shift: Option<f64>,
    pub style: StyleDecision,
    /// AgX's range; nothing changed without a taste for it.
    #[serde(default)]
    pub agx: AgxDecision,
    /// Modules added with the owner's usual settings (none under low confidence).
    #[serde(default)]
    pub modules: Vec<ModuleDecision>,
    /// Taste v2: the owner's past edits nearest on the scene features, a reference to start
    /// from in darktable; not used for any choice.
    #[serde(default)]
    pub nearest: Vec<pe_taste::NearPhoto>,
    /// 0 to 1.
    pub confidence: f64,
    /// Why a photo may need a look by hand.
    pub flags: Vec<String>,
}

impl Decision {
    /// Whether a written sidecar should be looked at by hand (skipped photos are not counted).
    pub fn edit_by_hand(&self) -> bool {
        self.exposure.is_some() && self.confidence < LOW_CONFIDENCE
    }
}

/// Decides exposure, white balance and style for one analysed photo.
pub fn decide(analysis: &Analysis, taste: Option<&Taste>, styles: &StyleLibrary) -> Decision {
    let camera = analysis.exif.camera();
    let (Support::Supported, Some(m)) = (&analysis.support, &analysis.measurements) else {
        let why = match &analysis.support {
            Support::Unsupported(why) => why.clone(),
            Support::Supported => "no measurements".to_owned(),
        };
        return Decision {
            file_name: analysis.file_name.clone(),
            camera,
            exposure: None,
            white_balance: String::new(),
            white_balance_shift: None,
            style: StyleDecision {
                chosen: None,
                runner_up: None,
                reason: String::new(),
            },
            agx: AgxDecision::default(),
            modules: vec![],
            nearest: vec![],
            confidence: 0.0,
            flags: vec![format!("skipped: {why}")],
        };
    };
    let features = Features::of(m);
    let bias = analysis.exif.exposure_bias.unwrap_or(0.0);
    let exposure = decide_exposure(m, &features, bias, taste);

    let mut confidence: f64 = 1.0;
    let mut flags = Vec::new();
    if taste.and_then(|t| t.exposure.as_ref()).is_none() {
        confidence = confidence.min(0.6);
        flags.push("no taste learned: darktable's defaults and generic guards".to_owned());
    }
    if exposure.guarded {
        confidence *= 0.8;
    }
    if let Some(t) = taste.and_then(|t| t.exposure.as_ref()) {
        // A typical error of 0.5 EV costs 0.1; 1.5 EV costs 0.3.
        confidence *= (1.0 - t.residual_ev * 0.2).clamp(0.5, 1.0);
    }
    for (bad, flag) in [
        (
            m.dynamic_range_ev > 12.0,
            format!(
                "high contrast ({:.1} EV): shadows and highlights may need tone equalizer",
                m.dynamic_range_ev
            ),
        ),
        (
            m.clipped > 0.02,
            format!("{:.1} % of the frame is clipped", m.clipped * 100.0),
        ),
        (
            m.neutral_cast.is_none(),
            "no neutral areas to judge white balance on".to_owned(),
        ),
        (
            m.neutral_cast
                .is_some_and(|(k, _)| !(3500.0..=10000.0).contains(&k)),
            format!(
                "strong color cast after the camera's white balance ({:.0} K): mixed or colored light?",
                m.neutral_cast.map_or(0.0, |c| c.0)
            ),
        ),
        (
            features.key_ev < -7.0,
            "very dark frame: night or underexposed".to_owned(),
        ),
    ] {
        if bad {
            confidence *= 0.75;
            flags.push(flag);
        }
    }

    let (white_balance, white_balance_shift) = match taste.map(|t| &t.white_balance) {
        Some(wb) if wb.consistent() && confidence >= LOW_CONFIDENCE => (
            format!(
                "darktable's detection shifted {:+.0} mired, as your edits usually do (median of {}, spread {:.0} mired)",
                wb.median_shift_mired, wb.samples, wb.spread_mired
            ),
            Some(wb.median_shift_mired),
        ),
        Some(wb) if wb.consistent() => (
            format!(
                "darktable's detection kept: low confidence (your edits usually shift it {:+.0} mired)",
                wb.median_shift_mired
            ),
            None,
        ),
        Some(_) => (
            "darktable's detection kept (your past changes have no consistent direction)"
                .to_owned(),
            None,
        ),
        None => ("darktable's detection kept (no taste)".to_owned(), None),
    };

    let mut style = decide_style(&features, taste, &|name: &str| styles.find(name).is_some());
    if confidence < LOW_CONFIDENCE
        && let Some(name) = style.chosen.take()
    {
        style.reason = format!("{name} fits, but not applied: low confidence, conservative edit");
    }
    let agx = decide_agx(taste, confidence);
    let modules = if confidence < LOW_CONFIDENCE {
        vec![]
    } else {
        decide_modules(taste, m, exposure.applied)
    };
    let nearest = taste.map_or(vec![], |t| {
        pe_taste::nearest::nearest(&t.records, &features, NEAREST)
    });
    Decision {
        file_name: analysis.file_name.clone(),
        camera,
        exposure: Some(exposure),
        white_balance,
        white_balance_shift,
        style,
        agx,
        modules,
        nearest,
        confidence,
        flags,
    }
}

/// The modules the owner usually adds, with their usual settings; the tone equalizer's mask
/// compensation per photo where darktable's picker (with the owner's offset) beats their usual
/// value on their own edits.
fn decide_modules(taste: Option<&Taste>, m: &Measurements, applied: f64) -> Vec<ModuleDecision> {
    let Some(taste) = taste else { return vec![] };
    taste
        .usual
        .iter()
        .map(|module| {
            let mut overrides = Vec::new();
            let mut reason = format!(
                "your usual settings, from {} of your {} edits",
                module.photos, taste.edited
            );
            if module.operation == "toneequal"
                && let Some(mask) = &taste.tone_mask
            {
                let gain = 2f64.powf(applied);
                let (port_e, port_c) = pe_taste::auto_mask(
                    m.luminance_percentiles[1] * gain,
                    m.luminance_percentiles[5] * gain,
                    module.value("details").unwrap_or(0.0) as i64,
                    module.value("feathering").unwrap_or(1.0),
                );
                let (e, c) = (mask.exposure.predict(port_e), mask.contrast.predict(port_c));
                overrides.push(("exposure_boost".to_owned(), e));
                overrides.push(("contrast_boost".to_owned(), c));
                let how = |s: &pe_taste::MaskSetting, port: f64| {
                    if s.uses_port() {
                        format!(
                            "darktable's picker {port:+.2} with your offset {:+.2} (typically within {:.2} EV)",
                            s.offset, s.port_error
                        )
                    } else {
                        format!("your usual (typically within {:.2} EV)", s.usual_error)
                    }
                };
                reason.push_str(&format!(
                    "; mask exposure {e:+.2} EV: {}; mask contrast {c:+.2}: {}",
                    how(&mask.exposure, port_e),
                    how(&mask.contrast, port_c)
                ));
            }
            ModuleDecision {
                operation: module.operation.clone(),
                overrides,
                reason,
            }
        })
        .collect()
}

/// AgX: the owner's usual black and white points (they pick them on an area of their choosing, so
/// they are not recomputed per photo). Not under low confidence: exposure only.
fn decide_agx(taste: Option<&Taste>, confidence: f64) -> AgxDecision {
    let Some(agx) = taste.and_then(|t| t.agx.as_ref()) else {
        return AgxDecision {
            reason: "darktable's range kept (no taste for AgX)".into(),
            ..AgxDecision::default()
        };
    };
    let (black, white) = (agx.usual(&agx.black), agx.usual(&agx.white));
    if black.is_none() && white.is_none() {
        return AgxDecision {
            reason: format!(
                "darktable's range kept: you change it on fewer than half of your {} AgX edits",
                agx.photos
            ),
            ..AgxDecision::default()
        };
    }
    if confidence < LOW_CONFIDENCE {
        return AgxDecision {
            reason: "darktable's range kept: low confidence, conservative edit".into(),
            ..AgxDecision::default()
        };
    }
    let describe = |name: &str, end: &pe_taste::AgxEnd, value: Option<f64>| match value {
        Some(v) => format!(
            "{name} {v:+.2} EV, your usual (changed on {} of {} edits, typically within {:.1} EV)",
            end.changed, agx.photos, end.check_error_ev
        ),
        None => format!("{name} darktable's"),
    };
    AgxDecision {
        black_ev: black,
        white_ev: white,
        reason: format!(
            "{}; {}",
            describe("black", &agx.black, black),
            describe("white", &agx.white, white)
        ),
    }
}

fn decide_exposure(
    m: &Measurements,
    features: &Features,
    bias: f64,
    taste: Option<&Taste>,
) -> ExposureDecision {
    let learned = taste.and_then(|t| t.exposure.as_ref());
    let (mut applied, highlight_ev) = match learned {
        Some(e) => (e.predict(features.key_ev), e.highlight_ev),
        None => (DEFAULT_EXPOSURE, DEFAULT_HIGHLIGHT_EV),
    };
    let mut reasons = vec![match learned {
        Some(e) if e.slope == 0.0 => format!("your usual push: {applied:+.2} EV"),
        Some(_) => format!("your usual exposure for a photo this bright: {applied:+.2} EV"),
        None => format!("darktable's default: {applied:+.2} EV"),
    }];
    let mut guarded = false;

    // Shadows, without a taste only: lift a frame that would end very dark. With the owner's
    // taste the lift is not used: on their 31 edits it moved every lifted photo away from their
    // exposure and their look (mean ΔE2000 8.48 with it, 7.51 without).
    if learned.is_none() && features.key_ev + applied < DEFAULT_RESULT_KEY_LOW {
        let lifted = DEFAULT_RESULT_KEY_LOW - features.key_ev;
        reasons.push(format!(
            "lifted to {lifted:+.2} EV: the photo would end very dark"
        ));
        applied = lifted;
        guarded = true;
    }
    // Highlights: keep the brightest 5 % within what the owner allows; this wins over the lift.
    let p95 = m.luminance_percentiles[5].max(1e-6);
    let ceiling = highlight_ev - (p95 / MIDDLE_GREY).log2();
    if applied > ceiling {
        reasons.push(format!(
            "held to {ceiling:+.2} EV: the brightest 5 % would go past {highlight_ev:+.1} EV over middle grey"
        ));
        applied = ceiling;
        guarded = true;
    }
    if applied > MAX_EXPOSURE {
        reasons.push(format!("capped at {MAX_EXPOSURE:+.1} EV"));
        applied = MAX_EXPOSURE;
        guarded = true;
    }
    ExposureDecision {
        applied,
        slider: applied + bias,
        reasons,
        guarded,
    }
}

fn decide_style(
    features: &Features,
    taste: Option<&Taste>,
    available: &dyn Fn(&str) -> bool,
) -> StyleDecision {
    let none = |reason: String| StyleDecision {
        chosen: None,
        runner_up: None,
        reason,
    };
    let Some(taste) = taste else {
        return none("no taste learned".to_owned());
    };
    let no_style = taste
        .styles
        .iter()
        .find(|s| s.style.is_none())
        .map(|s| features.distance(&s.centroid));
    let mut candidates: Vec<(String, f64, usize)> = taste
        .styles
        .iter()
        .filter_map(|s| {
            let name = s.style.clone()?;
            Some((name, features.distance(&s.centroid), s.photos.len()))
        })
        .collect();
    candidates.sort_by(|a, b| a.1.total_cmp(&b.1));
    let Some((name, distance, photos)) = candidates.first().cloned() else {
        return none("you have not used styles on past edits".to_owned());
    };
    let runner_up = Some((name.clone(), distance));
    let decline = |reason: String| StyleDecision {
        chosen: None,
        runner_up: runner_up.clone(),
        reason,
    };
    if photos < STYLE_MIN_PHOTOS {
        return decline(format!(
            "nearest style {name} was used on only {photos} photo; no style"
        ));
    }
    if distance > STYLE_MAX_DISTANCE {
        return decline(format!(
            "nearest style {name} is used on photos unlike this one (distance {distance:.1}); no style"
        ));
    }
    if let Some(d_none) = no_style
        && distance >= d_none * STYLE_MARGIN
    {
        return decline(format!(
            "closer to your photos without a style ({d_none:.1}) than to {name} ({distance:.1}); no style"
        ));
    }
    if !available(&name) {
        return decline(format!(
            "{name} fits (distance {distance:.1}) but its .dtstyle file was not found; export it from \
             darktable or pass --styles"
        ));
    }
    StyleDecision {
        chosen: Some(name.clone()),
        runner_up: candidates.get(1).map(|c| (c.0.clone(), c.1)),
        reason: format!(
            "like the {photos} photos you gave {name} (distance {distance:.1}{})",
            no_style.map_or(String::new(), |d| format!(
                ", {d:.1} from your unstyled edits"
            ))
        ),
    }
}

/// How the style rule does on the owner's own past edits, each left out in turn.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StyleCheck {
    pub photos: usize,
    /// Same choice as the owner's (a style, or none).
    pub right: usize,
    /// A style other than the owner's (including one where they used none).
    pub wrong: usize,
    /// No style where the owner used one.
    pub missed: usize,
}

/// Leave-one-out check of the style rule on the taste's own records: each photo is hidden, the
/// groups are rebuilt from the others, and the rule picks for it as if every style file existed.
pub fn style_check(taste: &Taste) -> StyleCheck {
    let mut check = StyleCheck {
        photos: taste.records.len(),
        ..StyleCheck::default()
    };
    for (i, record) in taste.records.iter().enumerate() {
        let mut groups: Vec<(Option<String>, Vec<Features>)> = Vec::new();
        for (j, other) in taste.records.iter().enumerate() {
            if i == j {
                continue;
            }
            match groups.iter_mut().find(|(k, _)| *k == other.style) {
                Some((_, list)) => list.push(other.features.clone()),
                None => groups.push((other.style.clone(), vec![other.features.clone()])),
            }
        }
        let held_out = Taste {
            styles: groups
                .into_iter()
                .map(|(style, list)| pe_taste::StyleTaste {
                    style,
                    photos: vec![String::new(); list.len()],
                    centroid: Features::mean(&list),
                })
                .collect(),
            ..taste.clone()
        };
        let pick = decide_style(&record.features, Some(&held_out), &|_| true).chosen;
        match (&pick, &record.style) {
            (a, b) if a == b => check.right += 1,
            (None, Some(_)) => check.missed += 1,
            _ => check.wrong += 1,
        }
    }
    check
}

#[cfg(test)]
mod tests {
    use super::*;
    use pe_analyze::Exif;
    use pe_taste::taste::WhiteBalanceTaste;
    use pe_taste::{ExposureTaste, StyleTaste};

    fn measurements(key: f64, p95: f64) -> Measurements {
        Measurements {
            width: 100,
            height: 100,
            luminance_percentiles: [
                key / 8.0,
                key / 4.0,
                key / 2.0,
                key,
                key * 2.0,
                p95,
                p95 * 1.2,
            ],
            log_mean_luminance: key,
            dynamic_range_ev: 8.0,
            clipped: 0.0,
            neutral_cast: Some((6000.0, 0.0)),
            neutral_share: 0.3,
            mean_chroma: 0.03,
            sky_share: 0.0,
            green_share: 0.0,
            warm_share: 0.0,
        }
    }

    fn analysis(m: Measurements, bias: f64) -> Analysis {
        Analysis {
            cache_version: 2,
            file_name: "x.ARW".into(),
            sha256: String::new(),
            exif: Exif {
                make: Some("SONY".into()),
                model: Some("ILCE-6700".into()),
                exposure_bias: Some(bias),
                ..Exif::default()
            },
            support: Support::Supported,
            measurements: Some(m),
        }
    }

    fn taste(styles: Vec<StyleTaste>) -> Taste {
        Taste {
            photos: 10,
            edited: 10,
            exposure: Some(ExposureTaste {
                samples: 10,
                intercept: 1.1,
                slope: 0.0,
                residual_ev: 0.5,
                result_key_ev: [-4.4, -2.2, -0.7],
                highlight_ev: 3.8,
            }),
            white_balance: WhiteBalanceTaste {
                samples: 10,
                kept: 5,
                median_shift_mired: 0.0,
                spread_mired: 7.0,
            },
            styles,
            modules: vec![],
            records: vec![],
            agx: None,
            usual: vec![],
            tone_mask: None,
        }
    }

    fn style(name: Option<&str>, photos: usize, centroid: Features) -> StyleTaste {
        StyleTaste {
            style: name.map(str::to_owned),
            photos: (0..photos).map(|i| format!("p{i}")).collect(),
            centroid,
        }
    }

    #[test]
    fn the_learned_push_is_used_and_the_camera_bias_goes_into_the_slider() {
        let d = decide(
            &analysis(measurements(0.05, 0.3), -0.3),
            Some(&taste(vec![])),
            &StyleLibrary::default(),
        );
        let e = d.exposure.clone().unwrap();
        assert!((e.applied - 1.1).abs() < 1e-9 && !e.guarded, "{e:?}");
        assert!((e.slider - 0.8).abs() < 1e-9);
        assert!(d.confidence > 0.85, "{d:?}");
        assert!(d.flags.is_empty());
    }

    #[test]
    fn dark_frames_are_lifted_only_without_a_taste_and_highlights_win() {
        let t = taste(vec![]);
        // Key 2^-8 with the owner's taste: their usual +1.1, kept (no lift), but flagged.
        let dark = decide(
            &analysis(measurements(2f64.powi(-8), 0.02), 0.0),
            Some(&t),
            &StyleLibrary::default(),
        );
        let e = dark.exposure.clone().unwrap();
        assert!((e.applied - 1.1).abs() < 1e-9 && !e.guarded, "{e:?}");
        assert!(dark.flags.iter().any(|f| f.contains("very dark")));
        // Without a taste: darktable's +0.7 would end at -7.3, lifted to -4.5 - (-8) = +3.5.
        let plain = decide(
            &analysis(measurements(2f64.powi(-8), 0.02), 0.0),
            None,
            &StyleLibrary::default(),
        );
        let e = plain.exposure.unwrap();
        assert!((e.applied - 3.5).abs() < 1e-9 && e.guarded, "{e:?}");
        // Bright highlights: p95 at 3 EV over grey allows only +0.8 EV of the usual +1.1.
        let p95 = MIDDLE_GREY * 8.0;
        let both = decide(
            &analysis(measurements(2f64.powi(-7), p95), 0.0),
            Some(&t),
            &StyleLibrary::default(),
        );
        let e = both.exposure.unwrap();
        assert!((e.applied - 0.8).abs() < 1e-9, "{e:?}");
        assert!(e.reasons.iter().any(|r| r.contains("held")));
    }

    #[test]
    fn agx_gets_the_usual_ends_the_owner_changes_on_most_edits() {
        use pe_taste::{AgxEnd, AgxTaste};
        let end = |changed: usize, median_ev: f64| AgxEnd {
            changed,
            median_ev,
            spread_ev: 0.5,
            check_error_ev: 0.9,
        };
        let mut t = taste(vec![]);
        // Black changed on 24 of 31: repeated; white on 10 of 31: darktable's kept.
        t.agx = Some(AgxTaste {
            photos: 31,
            black: end(24, -4.9),
            white: end(10, 4.8),
        });
        let d = decide(
            &analysis(measurements(0.05, 0.3), 0.0),
            Some(&t),
            &StyleLibrary::default(),
        );
        assert_eq!(d.agx.black_ev, Some(-4.9));
        assert_eq!(d.agx.white_ev, None);
        assert!(
            d.agx.reason.contains("changed on 24 of 31"),
            "{}",
            d.agx.reason
        );
        // Low confidence: exposure only.
        let mut hard = measurements(2f64.powi(-12), 0.001);
        hard.clipped = 0.1;
        hard.dynamic_range_ev = 14.0;
        let dark = decide(&analysis(hard, 0.0), Some(&t), &StyleLibrary::default());
        assert!(dark.edit_by_hand(), "{dark:?}");
        assert!(!dark.agx.changes());
        // No AgX taste: nothing changed.
        let none = decide(
            &analysis(measurements(0.05, 0.3), 0.0),
            Some(&taste(vec![])),
            &StyleLibrary::default(),
        );
        assert!(!none.agx.changes());
    }

    #[test]
    fn a_consistent_white_balance_shift_is_applied_unless_confidence_is_low() {
        let mut t = taste(vec![]);
        let d = decide(
            &analysis(measurements(0.05, 0.3), 0.0),
            Some(&t),
            &StyleLibrary::default(),
        );
        // The helper's taste: median 0, spread 7: no consistent direction.
        assert_eq!(d.white_balance_shift, None);
        assert!(d.white_balance.contains("no consistent direction"));
        t.white_balance.median_shift_mired = -12.0;
        let d = decide(
            &analysis(measurements(0.05, 0.3), 0.0),
            Some(&t),
            &StyleLibrary::default(),
        );
        assert_eq!(d.white_balance_shift, Some(-12.0));
        assert!(
            d.white_balance.contains("shifted -12 mired"),
            "{}",
            d.white_balance
        );
        let mut hard = measurements(2f64.powi(-12), 0.001);
        hard.clipped = 0.1;
        hard.dynamic_range_ev = 14.0;
        let low = decide(&analysis(hard, 0.0), Some(&t), &StyleLibrary::default());
        assert_eq!(low.white_balance_shift, None);
        assert!(low.white_balance.contains("low confidence"));
        let none = decide(
            &analysis(measurements(0.05, 0.3), 0.0),
            None,
            &StyleLibrary::default(),
        );
        assert_eq!(none.white_balance_shift, None);
    }

    #[test]
    fn usual_modules_are_added_with_the_tone_mask_per_photo() {
        use pe_taste::{MaskSetting, MaskTaste, UsualField, UsualModule};
        let field = |name: &str, value: f64| UsualField {
            name: name.into(),
            value,
            whole: false,
            spread: 0.0,
            check_error: 0.0,
        };
        let module = |op: &str, fields: Vec<UsualField>| UsualModule {
            operation: op.into(),
            version: 2,
            photos: 21,
            base_params: vec![],
            blend_version: 14,
            blend_params: vec![],
            fields,
        };
        let mut t = taste(vec![]);
        t.usual = vec![
            module("colorbalancergb", vec![field("saturation_global", 0.3)]),
            module(
                "toneequal",
                vec![field("details", 0.0), field("feathering", 1.0)],
            ),
        ];
        // Exposure: the port with offset -0.5 wins; contrast: the usual +0.1 wins.
        t.tone_mask = Some(MaskTaste {
            exposure: MaskSetting {
                samples: 19,
                offset: -0.5,
                port_error: 0.4,
                usual: -2.0,
                usual_error: 1.0,
            },
            contrast: MaskSetting {
                samples: 18,
                offset: 0.2,
                port_error: 0.3,
                usual: 0.1,
                usual_error: 0.2,
            },
        });
        let m = measurements(0.05, 0.3);
        let d = decide(
            &analysis(m.clone(), 0.0),
            Some(&t),
            &StyleLibrary::default(),
        );
        let ops: Vec<&str> = d.modules.iter().map(|m| m.operation.as_str()).collect();
        assert_eq!(ops, ["colorbalancergb", "toneequal"]);
        let gain = 2f64.powf(d.exposure.as_ref().unwrap().applied);
        let (port_e, _) = pe_taste::auto_mask(
            m.luminance_percentiles[1] * gain,
            m.luminance_percentiles[5] * gain,
            0,
            1.0,
        );
        let tone = &d.modules[1];
        assert_eq!(
            tone.overrides[0],
            ("exposure_boost".to_owned(), port_e - 0.5)
        );
        assert_eq!(tone.overrides[1], ("contrast_boost".to_owned(), 0.1));
        assert!(
            tone.reason.contains("darktable's picker"),
            "{}",
            tone.reason
        );
        assert!(d.modules[0].overrides.is_empty());
        // Low confidence: none.
        let mut hard = measurements(2f64.powi(-12), 0.001);
        hard.clipped = 0.1;
        hard.dynamic_range_ev = 14.0;
        let low = decide(&analysis(hard, 0.0), Some(&t), &StyleLibrary::default());
        assert!(low.edit_by_hand() && low.modules.is_empty());
    }

    #[test]
    fn without_a_taste_darktables_default_is_kept_and_confidence_is_capped() {
        let d = decide(
            &analysis(measurements(0.05, 0.3), 0.0),
            None,
            &StyleLibrary::default(),
        );
        assert!((d.exposure.unwrap().applied - DEFAULT_EXPOSURE).abs() < 1e-9);
        assert!(d.confidence <= 0.6);
        assert_eq!(d.style.chosen, None);
    }

    #[test]
    fn a_style_needs_a_close_match_a_margin_and_its_file() {
        let m = measurements(0.05, 0.3);
        let here = Features::of(&m);
        let far = Features {
            sky_share: 0.9,
            green_share: 0.5,
            ..here.clone()
        };
        let t = taste(vec![
            style(None, 5, far.clone()),
            style(Some("Warm"), 3, here.clone()),
        ]);
        // Close and with a margin, but the .dtstyle file is missing: declined, named as runner-up.
        let d = decide(
            &analysis(m.clone(), 0.0),
            Some(&t),
            &StyleLibrary::default(),
        );
        assert_eq!(d.style.chosen, None);
        assert!(d.style.reason.contains("not found"), "{:?}", d.style);
        assert_eq!(d.style.runner_up.as_ref().unwrap().0, "Warm");
        // Equally close to unstyled edits: no style.
        let t = taste(vec![
            style(None, 5, here.clone()),
            style(Some("Warm"), 3, here.clone()),
        ]);
        let d = decide(
            &analysis(m.clone(), 0.0),
            Some(&t),
            &StyleLibrary::default(),
        );
        assert!(d.style.reason.contains("without a style"), "{:?}", d.style);
        // Used once only: no style.
        let t = taste(vec![style(None, 5, far), style(Some("Once"), 1, here)]);
        let d = decide(&analysis(m, 0.0), Some(&t), &StyleLibrary::default());
        assert!(d.style.reason.contains("only 1 photo"), "{:?}", d.style);
    }

    #[test]
    fn unsupported_photos_get_no_decision() {
        let mut a = analysis(measurements(0.05, 0.3), 0.0);
        a.support = Support::Unsupported("Apple ProRAW".into());
        a.measurements = None;
        let d = decide(&a, None, &StyleLibrary::default());
        assert!(d.exposure.is_none() && !d.edit_by_hand());
        assert!(d.flags[0].contains("Apple ProRAW"));
    }
}
