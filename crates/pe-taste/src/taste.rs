//! Taste v1: plain statistics of what the owner did, measured against how each photo looked
//! before any edit (darktable's scene-linear render). Nothing here guesses: each rule carries the
//! number of photos behind it and its spread, so decisions can say how sure they are.

use pe_analyze::{Analysis, Measurements};
use serde::{Deserialize, Serialize};

use crate::agx::AgxRange;
use crate::past::PastEdit;
use crate::toneequal::{MaskSetting, MaskTaste, auto_mask};
use crate::usual::{USUAL_MODULES, UsualModule};

/// darktable's exposure preset for the scene-referred workflow, applied on import, in EV.
pub const DEFAULT_EXPOSURE: f64 = 0.7;

/// One past photo: what the owner did and how the photo measured before any edit.
#[derive(Clone, Debug)]
pub struct Sample {
    pub edit: PastEdit,
    pub analysis: Analysis,
}

/// The measured features a style choice is compared on.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Features {
    /// log2 of the geometric mean luminance before any edit.
    pub key_ev: f64,
    pub dynamic_range_ev: f64,
    pub mean_chroma: f64,
    pub sky_share: f64,
    pub green_share: f64,
    pub warm_share: f64,
    /// The cast left in neutral areas, in mired (1e6 / K); higher is warmer.
    pub neutral_mired: f64,
}

impl Features {
    pub fn of(m: &Measurements) -> Self {
        Self {
            key_ev: m.log_mean_luminance.max(1e-6).log2(),
            dynamic_range_ev: m.dynamic_range_ev,
            mean_chroma: m.mean_chroma,
            sky_share: m.sky_share,
            green_share: m.green_share,
            warm_share: m.warm_share,
            neutral_mired: m.neutral_cast.map_or(1e6 / 6504.0, |(k, _)| 1e6 / k),
        }
    }

    fn as_array(&self) -> [f64; 7] {
        [
            self.key_ev,
            self.dynamic_range_ev,
            self.mean_chroma,
            self.sky_share,
            self.green_share,
            self.warm_share,
            self.neutral_mired,
        ]
    }

    /// Distance with each feature divided by a typical difference between photos, so that no
    /// unit dominates.
    pub fn distance(&self, other: &Self) -> f64 {
        const SCALE: [f64; 7] = [1.0, 1.0, 0.01, 0.2, 0.1, 0.03, 20.0];
        self.as_array()
            .iter()
            .zip(other.as_array())
            .zip(SCALE)
            .map(|((a, b), s)| ((a - b) / s).powi(2))
            .sum::<f64>()
            .sqrt()
    }

    pub fn mean(all: &[Features]) -> Self {
        let n = all.len().max(1) as f64;
        let mut sum = [0.0; 7];
        for f in all {
            for (s, v) in sum.iter_mut().zip(f.as_array()) {
                *s += v / n;
            }
        }
        let [
            key_ev,
            dynamic_range_ev,
            mean_chroma,
            sky_share,
            green_share,
            warm_share,
            neutral_mired,
        ] = sum;
        Self {
            key_ev,
            dynamic_range_ev,
            mean_chroma,
            sky_share,
            green_share,
            warm_share,
            neutral_mired,
        }
    }
}

/// How the owner sets global exposure: `exposure = intercept + slope × key_ev`, fitted by least
/// squares on the photos they edited (applied exposure, i.e. after taking out the camera's
/// exposure compensation). A slope of -1 means every photo is brought to the same brightness, 0
/// means a fixed push whatever the photo.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExposureTaste {
    pub samples: usize,
    pub intercept: f64,
    pub slope: f64,
    /// Root mean square of the fit's errors, in EV.
    pub residual_ev: f64,
    /// The key the owner's edits ended at (key + applied exposure), 10th, 50th and 90th
    /// percentile, in EV.
    pub result_key_ev: [f64; 3],
    /// How far above middle grey (0.1845) the brightest 5 % started after the owner's exposure,
    /// 90th percentile over edits, in EV: how hard the owner lets highlights go.
    pub highlight_ev: f64,
}

impl ExposureTaste {
    /// The exposure (applied, in EV) the owner would likely give a photo of this key.
    pub fn predict(&self, key_ev: f64) -> f64 {
        self.intercept + self.slope * key_ev
    }
}

/// How the owner changes darktable's detected white balance, in mired (positive: they set a
/// warmer illuminant, which renders the photo cooler).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WhiteBalanceTaste {
    /// Edited photos with color calibration on.
    pub samples: usize,
    /// Of those, how many kept darktable's detected illuminant (within 5 mired).
    pub kept: usize,
    pub median_shift_mired: f64,
    /// Median absolute deviation of the shift, in mired.
    pub spread_mired: f64,
}

impl WhiteBalanceTaste {
    /// Whether the owner's changes are consistent enough to repeat: the typical shift is larger
    /// than its spread and than 5 mired (about 100 K at daylight, barely visible).
    pub fn consistent(&self) -> bool {
        self.samples >= 5
            && self.median_shift_mired.abs() > 5.0
            && self.median_shift_mired.abs() > self.spread_mired
    }
}

/// When the owner used a style (or none): the photos and their average features.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StyleTaste {
    /// `None` for edits without a style.
    pub style: Option<String>,
    pub photos: Vec<String>,
    pub centroid: Features,
}

/// One edited photo as the taste saw it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PhotoRecord {
    pub sidecar: String,
    pub camera: String,
    pub style: Option<String>,
    pub features: Features,
    /// `None` without a global exposure module.
    pub applied_exposure: Option<f64>,
}

/// Everything learned.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Taste {
    /// Sidecars read.
    pub photos: usize,
    /// Photos the owner edited beyond darktable's import.
    pub edited: usize,
    /// `None` with fewer than 3 edited photos.
    pub exposure: Option<ExposureTaste>,
    pub white_balance: WhiteBalanceTaste,
    /// Most used first; "no style" included.
    pub styles: Vec<StyleTaste>,
    /// How many edited photos used each module, most used first.
    pub modules: Vec<(String, usize)>,
    /// The edited photos the rules come from.
    pub records: Vec<PhotoRecord>,
    /// The owner's usual AgX black and white points; `None` without AgX edits.
    #[serde(default)]
    pub agx: Option<AgxTaste>,
    /// Usual settings of the modules in [`crate::usual::USUAL_MODULES`] the owner uses on at least
    /// half of their edits (and 5 times).
    #[serde(default)]
    pub usual: Vec<UsualModule>,
    /// The tone equalizer's mask compensation against darktable's pickers.
    #[serde(default)]
    pub tone_mask: Option<MaskTaste>,
}

/// One end of AgX's range (black or white point) as the owner sets it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AgxEnd {
    /// Edited photos where the owner changed this end from darktable's import value.
    pub changed: usize,
    /// The median of the owner's values there, in EV from middle grey.
    pub median_ev: f64,
    /// Median absolute deviation of those values, in EV.
    pub spread_ev: f64,
    /// Leave-one-out check: the mean distance, in EV, between each of those values and the median
    /// of the others; how far "the usual value" typically lands from what the owner chose.
    pub check_error_ev: f64,
}

/// The owner's AgX range habits. They pick the points on an area of their choosing, so the values
/// cannot be recomputed from the whole frame; the usual values are repeated.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AgxTaste {
    /// Edited photos with AgX in effect.
    pub photos: usize,
    pub black: AgxEnd,
    pub white: AgxEnd,
}

impl AgxTaste {
    /// The usual value of an end, when the owner changes it on at least half of their AgX edits
    /// and at least 5 times.
    pub fn usual(&self, end: &AgxEnd) -> Option<f64> {
        (end.changed >= 5 && 2 * end.changed >= self.photos).then_some(end.median_ev)
    }
}

/// darktable's middle grey in scene-linear values (AgX's and filmic's pivot).
pub const MIDDLE_GREY: f64 = 0.1845;

/// Linear interpolation between order statistics of sorted values.
fn quantile(sorted: &[f64], q: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let position = q * (sorted.len() - 1) as f64;
    let (low, high) = (position.floor() as usize, position.ceil() as usize);
    sorted[low] + (sorted[high] - sorted[low]) * (position - low as f64)
}

fn median(values: &mut [f64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(f64::total_cmp);
    let mid = values.len() / 2;
    if values.len() % 2 == 1 {
        values[mid]
    } else {
        (values[mid - 1] + values[mid]) / 2.0
    }
}

impl Taste {
    pub fn learn(samples: &[Sample]) -> Self {
        let edited: Vec<&Sample> = samples
            .iter()
            .filter(|s| s.edit.edited && s.analysis.measurements.is_some())
            .collect();
        let features = |s: &Sample| Features::of(s.analysis.measurements.as_ref().unwrap());

        // Exposure: least squares of applied exposure on key.
        let points: Vec<(f64, f64)> = edited
            .iter()
            .filter(|s| s.edit.exposure.is_some())
            .map(|s| {
                let bias = s.analysis.exif.exposure_bias.unwrap_or(0.0);
                (features(s).key_ev, s.edit.applied_exposure(bias))
            })
            .collect();
        let exposure = (points.len() >= 3).then(|| {
            let n = points.len() as f64;
            // A slope outside [-1, 0] would mean darker photos get less exposure, or brighter
            // ones are pushed past the owner's own target: not a rule worth repeating.
            let (intercept, slope) = crate::nearest::fit_line(&points);
            let residual = (points
                .iter()
                .map(|p| (p.1 - (intercept + slope * p.0)).powi(2))
                .sum::<f64>()
                / n)
                .sqrt();
            let mut results: Vec<f64> = points.iter().map(|p| p.0 + p.1).collect();
            results.sort_by(f64::total_cmp);
            let mut highlights: Vec<f64> = edited
                .iter()
                .filter(|s| s.edit.exposure.is_some())
                .map(|s| {
                    let m = s.analysis.measurements.as_ref().unwrap();
                    let bias = s.analysis.exif.exposure_bias.unwrap_or(0.0);
                    (m.luminance_percentiles[5].max(1e-6) / MIDDLE_GREY).log2()
                        + s.edit.applied_exposure(bias)
                })
                .collect();
            highlights.sort_by(f64::total_cmp);
            ExposureTaste {
                samples: points.len(),
                intercept,
                slope,
                residual_ev: residual,
                result_key_ev: [0.1, 0.5, 0.9].map(|q| quantile(&results, q)),
                highlight_ev: quantile(&highlights, 0.9),
            }
        });

        // White balance: shift from darktable's detected illuminant.
        let mut shifts: Vec<f64> = edited
            .iter()
            .filter_map(
                |s| match (&s.edit.calibration, &s.edit.import_calibration) {
                    (Some(now), Some(then)) if now.temperature > 0.0 && then.temperature > 0.0 => {
                        Some(1e6 / now.temperature - 1e6 / then.temperature)
                    }
                    _ => None,
                },
            )
            .collect();
        let kept = shifts.iter().filter(|d| d.abs() <= 5.0).count();
        let median_shift = median(&mut shifts);
        let mut deviations: Vec<f64> = shifts.iter().map(|d| (d - median_shift).abs()).collect();
        let white_balance = WhiteBalanceTaste {
            samples: shifts.len(),
            kept,
            median_shift_mired: median_shift,
            spread_mired: median(&mut deviations),
        };

        // Styles: group edited photos by their first style.
        let mut groups: Vec<(Option<String>, Vec<&Sample>)> = Vec::new();
        for s in edited.iter().filter(|s| !s.edit.partial) {
            let key = s.edit.styles.first().cloned();
            match groups.iter_mut().find(|(k, _)| *k == key) {
                Some((_, list)) => list.push(s),
                None => groups.push((key, vec![s])),
            }
        }
        let mut styles: Vec<StyleTaste> = groups
            .into_iter()
            .map(|(style, list)| StyleTaste {
                style,
                photos: list.iter().map(|s| s.edit.sidecar.clone()).collect(),
                centroid: Features::mean(&list.iter().map(|s| features(s)).collect::<Vec<_>>()),
            })
            .collect();
        styles.sort_by(|a, b| {
            b.photos
                .len()
                .cmp(&a.photos.len())
                .then(a.style.cmp(&b.style))
        });

        let mut modules: Vec<(String, usize)> = Vec::new();
        for s in &edited {
            for m in &s.edit.modules {
                match modules.iter_mut().find(|(name, _)| name == m) {
                    Some((_, count)) => *count += 1,
                    None => modules.push((m.clone(), 1)),
                }
            }
        }
        modules.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));

        let records: Vec<PhotoRecord> = edited
            .iter()
            .filter(|s| !s.edit.partial)
            .map(|s| PhotoRecord {
                sidecar: s.edit.sidecar.clone(),
                camera: s.analysis.exif.camera(),
                style: s.edit.styles.first().cloned(),
                features: features(s),
                applied_exposure: s.edit.exposure.as_ref().map(|_| {
                    s.edit
                        .applied_exposure(s.analysis.exif.exposure_bias.unwrap_or(0.0))
                }),
            })
            .collect();
        let agx = agx_taste(&edited);
        let mut usual = Vec::new();
        for op in USUAL_MODULES {
            let entries: Vec<&pe_darktable::HistoryItem> = edited
                .iter()
                .flat_map(|s| s.edit.usual_entries.iter())
                .filter(|e| e.operation == op)
                .collect();
            // A partial edit without the module says nothing about it: the owner kept dtpilot's.
            let asked = edited
                .iter()
                .filter(|s| {
                    !s.edit.partial || s.edit.usual_entries.iter().any(|e| e.operation == op)
                })
                .count();
            if entries.len() >= 5
                && 2 * entries.len() >= asked
                && let Ok(Some(module)) = UsualModule::learn(op, &entries)
            {
                usual.push(module);
            }
        }
        let tone_mask = tone_mask_taste(&edited);
        Taste {
            records,
            agx,
            usual,
            tone_mask,
            photos: samples.len(),
            edited: edited.len(),
            exposure,
            white_balance,
            styles,
            modules,
        }
    }
}

/// The owner's tone equalizer mask compensation against darktable's pickers on the same photo
/// (its luminance percentiles scaled by the owner's exposure); edits where a setting is 0 (picker
/// never used) are left out of that setting.
fn tone_mask_taste(edited: &[&Sample]) -> Option<MaskTaste> {
    let mut exposure = Vec::new();
    let mut contrast = Vec::new();
    for s in edited {
        let (Some(entry), Some(m)) = (
            s.edit
                .usual_entries
                .iter()
                .find(|e| e.operation == "toneequal"),
            &s.analysis.measurements,
        ) else {
            continue;
        };
        let Ok(fields) = entry.decode() else { continue };
        let number = |name: &str| fields.number(name).ok();
        let (Some(eb), Some(cb), Some(details), Some(feathering)) = (
            number("exposure_boost"),
            number("contrast_boost"),
            number("details"),
            number("feathering"),
        ) else {
            continue;
        };
        let gain = 2f64.powf(
            s.edit
                .applied_exposure(s.analysis.exif.exposure_bias.unwrap_or(0.0)),
        );
        let (port_e, port_c) = auto_mask(
            m.luminance_percentiles[1] * gain,
            m.luminance_percentiles[5] * gain,
            details as i64,
            feathering,
        );
        if eb != 0.0 {
            exposure.push((eb, port_e));
        }
        if cb != 0.0 {
            contrast.push((cb, port_c));
        }
    }
    (exposure.len() >= 5 || contrast.len() >= 5).then(|| MaskTaste {
        exposure: MaskSetting::learn(&exposure),
        contrast: MaskSetting::learn(&contrast),
    })
}

/// The owner's usual AgX black and white points, per end, with a leave-one-out check.
fn agx_taste(edited: &[&Sample]) -> Option<AgxTaste> {
    let with_agx: Vec<&&Sample> = edited.iter().filter(|s| s.edit.agx.is_some()).collect();
    if with_agx.is_empty() {
        return None;
    }
    let end = |pick: fn((bool, bool)) -> bool, value: fn(&AgxRange) -> f64| {
        let mut values: Vec<f64> = with_agx
            .iter()
            .filter(|s| pick(s.edit.agx_changed()))
            .filter_map(|s| s.edit.agx.as_ref().map(value))
            .collect();
        let check_error = if values.len() >= 2 {
            (0..values.len())
                .map(|i| {
                    let mut others: Vec<f64> = values
                        .iter()
                        .enumerate()
                        .filter(|(j, _)| *j != i)
                        .map(|(_, v)| *v)
                        .collect();
                    (values[i] - median(&mut others)).abs()
                })
                .sum::<f64>()
                / values.len() as f64
        } else {
            0.0
        };
        let median_ev = median(&mut values);
        let mut deviations: Vec<f64> = values.iter().map(|v| (v - median_ev).abs()).collect();
        AgxEnd {
            changed: values.len(),
            median_ev,
            spread_ev: median(&mut deviations),
            check_error_ev: check_error,
        }
    };
    Some(AgxTaste {
        photos: with_agx.len(),
        black: end(|c| c.0, |r| r.black_ev),
        white: end(|c| c.1, |r| r.white_ev),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::past::{Calibration, Exposure};
    use pe_analyze::{Exif, Support};

    fn sample(
        name: &str,
        key: f64,
        exposure: f64,
        temps: (f64, f64),
        style: Option<&str>,
    ) -> Sample {
        let measurements = Measurements {
            width: 10,
            height: 10,
            luminance_percentiles: [key; 7],
            log_mean_luminance: key,
            dynamic_range_ev: 8.0,
            clipped: 0.0,
            neutral_cast: Some((5500.0, 0.0)),
            neutral_share: 0.3,
            mean_chroma: 0.03,
            sky_share: if style.is_some() { 0.5 } else { 0.0 },
            green_share: 0.0,
            warm_share: 0.0,
        };
        let calibration = |t: f64| Calibration {
            illuminant: 2,
            x: 0.33,
            y: 0.34,
            temperature: t,
        };
        Sample {
            edit: PastEdit {
                sidecar: name.into(),
                styles: style.map(|s| vec![s.to_owned()]).unwrap_or_default(),
                modules: vec!["exposure".into(), "agx".into()],
                exposure: Some(Exposure {
                    exposure,
                    compensate_exposure_bias: true,
                }),
                calibration: Some(calibration(temps.1)),
                import_calibration: Some(calibration(temps.0)),
                edited: true,
                agx: None,
                import_agx: None,
                usual_entries: vec![],
                by_dtpilot: false,
                look: false,
                partial: false,
            },
            analysis: Analysis {
                cache_version: 2,
                file_name: name.into(),
                sha256: String::new(),
                exif: Exif {
                    exposure_bias: Some(0.0),
                    ..Exif::default()
                },
                support: Support::Supported,
                measurements: Some(measurements),
            },
        }
    }

    #[test]
    fn agx_ends_are_learned_where_the_owner_changed_them() {
        let import = AgxRange {
            black_ev: -10.0,
            white_ev: 6.5,
            pivot_x: 0.6061,
        };
        let with = |name: &str, black: f64, white: f64| {
            let mut s = sample(name, 0.05, 1.0, (5000.0, 5000.0), None);
            s.edit.import_agx = Some(import);
            s.edit.agx = Some(import.with_points(black, white));
            s
        };
        let samples = vec![
            with("a", -4.0, 6.5),
            with("b", -5.0, 4.0),
            with("c", -6.0, 6.5),
            with("d", -10.0, 6.5),
            sample("no-agx", 0.05, 1.0, (5000.0, 5000.0), None),
        ];
        let agx = Taste::learn(&samples).agx.unwrap();
        assert_eq!(agx.photos, 4);
        assert_eq!(agx.black.changed, 3);
        assert_eq!(agx.black.median_ev, -5.0);
        assert_eq!(agx.black.spread_ev, 1.0);
        // Left out in turn: -4 vs median(-5, -6) = -5.5, -5 vs -5, -6 vs -4.5.
        assert!((agx.black.check_error_ev - (1.5 + 0.0 + 1.5) / 3.0).abs() < 1e-12);
        assert_eq!(agx.white.changed, 1);
        // Too few photos to repeat either end.
        assert_eq!(agx.usual(&agx.black), None);
        assert_eq!(agx.usual(&agx.white), None);
    }

    #[test]
    fn a_full_normalisation_is_found() {
        // The owner brings every photo to key 2^-3: exposure = -3 - key_ev.
        let samples: Vec<Sample> = [-6.0, -5.0, -4.5, -3.0]
            .iter()
            .enumerate()
            .map(|(i, &k)| {
                sample(
                    &format!("p{i}"),
                    2f64.powf(k),
                    -3.0 - k,
                    (5000.0, 5000.0),
                    None,
                )
            })
            .collect();
        let taste = Taste::learn(&samples);
        let e = taste.exposure.unwrap();
        assert!(
            (e.slope + 1.0).abs() < 1e-9 && (e.intercept + 3.0).abs() < 1e-9,
            "{e:?}"
        );
        assert!(e.residual_ev < 1e-9);
        assert!((e.predict(-5.5) - 2.5).abs() < 1e-9);
        assert_eq!(taste.white_balance.kept, 4);
        assert!(!taste.white_balance.consistent());
    }

    #[test]
    fn a_consistent_white_balance_shift_and_style_groups_are_found() {
        let samples = vec![
            sample("a", 0.05, 1.0, (5500.0, 5000.0), Some("Warm")),
            sample("b", 0.05, 1.0, (5600.0, 5050.0), Some("Warm")),
            sample("c", 0.05, 1.0, (5400.0, 4950.0), None),
            sample("d", 0.05, 1.0, (5500.0, 4900.0), Some("Warm")),
            sample("e", 0.05, 1.0, (5800.0, 5300.0), None),
        ];
        let taste = Taste::learn(&samples);
        let wb = &taste.white_balance;
        assert!(wb.consistent(), "{wb:?}");
        assert!(
            wb.median_shift_mired > 15.0 && wb.median_shift_mired < 25.0,
            "{wb:?}"
        );
        assert_eq!(taste.styles[0].style.as_deref(), Some("Warm"));
        assert_eq!(taste.styles[0].photos, ["a", "b", "d"]);
        assert_eq!(taste.styles[1].style, None);
        assert!((taste.styles[0].centroid.sky_share - 0.5).abs() < 1e-9);
        assert_eq!(
            taste.modules,
            [("agx".to_owned(), 5), ("exposure".to_owned(), 5)]
        );
        // A constant exposure: slope 0.
        let e = taste.exposure.unwrap();
        assert_eq!(e.slope, 0.0);
        assert!((e.intercept - 1.0).abs() < 1e-9);
    }
}
