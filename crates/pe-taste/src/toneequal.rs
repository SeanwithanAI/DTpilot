//! The tone equalizer's mask compensation (darktable 5.6.2, `src/iop/toneequal.c`,
//! `auto_adjust_exposure_boost` and `auto_adjust_contrast_boost`), and how the owner's own values
//! compare with it.
//!
//! darktable takes the 5th and 95th percentiles of the mask's luminance at the module's input
//! (right after exposure) and sets the mask's exposure so they centre on −4 EV, and its contrast so
//! they spread over [−7, −1] EV. dtpilot uses the 5th and 95th luminance percentiles of the
//! photo's scene-linear render scaled by the exposure: luminance instead of the mask's norm,
//! as-shot white balance, no blur. The owner's edits decide, per setting, whether that port with
//! a learned offset or their usual value comes closer.

use serde::{Deserialize, Serialize};

use crate::usual::median;

/// darktable's `CONTRAST_FULCRUM`, 2^−4.
const FULCRUM: f64 = 0.0625;
/// `dt_iop_toneequalizer_filter_t`.
const GUIDED: i64 = 2;
const EIGF: i64 = 4;

/// What darktable's two mask pickers set on a fresh module, from the 5th and 95th percentiles of
/// the luminance at its input: (exposure_boost, contrast_boost) in EV. `details` and `feathering`
/// are the module's blur settings (darktable's correction of the contrast for its blur).
pub fn auto_mask(p05: f64, p95: f64, details: i64, feathering: f64) -> (f64, f64) {
    let (fd, ld) = (p05.max(1e-9), p95.max(p05.max(1e-9) * (1.0 + 1e-9)));
    let s1 = FULCRUM - 2f64.powi(-7);
    let s2 = 0.5 - FULCRUM;
    let mix = fd * s2 + ld * s1;
    let exposure = (FULCRUM * (s1 + s2) / mix).log2();
    let mut contrast = (mix / (FULCRUM * (ld - fd))).log2();
    if details == EIGF && contrast > 0.0 {
        let correction = -0.0276 + 0.01823 * feathering + (0.7566 - 1.0) * contrast;
        if feathering < 5.0 {
            contrast += correction;
        } else if feathering < 10.0 {
            contrast += correction * (2.0 - feathering / 5.0);
        }
    } else if details == GUIDED && contrast > 0.0 {
        contrast = 0.0235 + 1.1225 * contrast;
    }
    (exposure, contrast)
}

/// The error of one held-out pair, given the others.
type LeaveOneOut<'a> = dyn Fn(&[(f64, f64)], (f64, f64)) -> f64 + 'a;

/// One mask setting: the port plus an offset, or the owner's usual value, whichever the
/// leave-one-out check finds closer to their edits.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MaskSetting {
    /// Edits where the owner set it (not 0).
    pub samples: usize,
    /// Median of the owner's value minus the port's.
    pub offset: f64,
    /// Leave-one-out error of the port plus the offset of the others.
    pub port_error: f64,
    /// The owner's median value and its leave-one-out error.
    pub usual: f64,
    pub usual_error: f64,
}

impl MaskSetting {
    /// Learns from pairs of (the owner's value, the port's value).
    pub fn learn(pairs: &[(f64, f64)]) -> Self {
        let leave_one_out = |f: &LeaveOneOut<'_>| {
            if pairs.len() < 2 {
                return f64::INFINITY;
            }
            (0..pairs.len())
                .map(|i| {
                    let others: Vec<(f64, f64)> = pairs
                        .iter()
                        .enumerate()
                        .filter(|(j, _)| *j != i)
                        .map(|(_, p)| *p)
                        .collect();
                    f(&others, pairs[i])
                })
                .sum::<f64>()
                / pairs.len() as f64
        };
        let offset_of =
            |list: &[(f64, f64)]| median(&list.iter().map(|(o, p)| o - p).collect::<Vec<_>>());
        let usual_of =
            |list: &[(f64, f64)]| median(&list.iter().map(|(o, _)| *o).collect::<Vec<_>>());
        Self {
            samples: pairs.len(),
            offset: offset_of(pairs),
            port_error: leave_one_out(&|others, (o, p)| (o - (p + offset_of(others))).abs()),
            usual: usual_of(pairs),
            usual_error: leave_one_out(&|others, (o, _)| (o - usual_of(others)).abs()),
        }
    }

    /// Whether the port (with the offset) does better than the usual value.
    pub fn uses_port(&self) -> bool {
        self.port_error < self.usual_error
    }

    /// The value for a photo whose port value is `port`.
    pub fn predict(&self, port: f64) -> f64 {
        if self.uses_port() {
            port + self.offset
        } else {
            self.usual
        }
    }
}

/// The owner's tone equalizer mask settings against darktable's pickers.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MaskTaste {
    pub exposure: MaskSetting,
    pub contrast: MaskSetting,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pickers_centre_the_mask_and_spread_it() {
        // Percentiles symmetric around -4 EV in log terms do not centre exactly: darktable mixes
        // them linearly. Check the defining property instead: after the boost, the weighted mix
        // sits at the fulcrum.
        let (p05, p95) = (0.01, 0.6);
        let (e, c) = auto_mask(p05, p95, 0, 1.0);
        let gain = 2f64.powf(e);
        let s1 = FULCRUM - 2f64.powi(-7);
        let s2 = 0.5 - FULCRUM;
        assert!(((p05 * gain) * s2 + (p95 * gain) * s1 - FULCRUM * (s1 + s2)).abs() < 1e-12);
        // And the contrast maps the boosted percentiles' spread onto [2^-7, 2^-1].
        let spread = 2f64.powf(c) * gain * (p95 - p05);
        assert!(
            (spread - (2f64.powi(-1) - 2f64.powi(-7))).abs() < 1e-9,
            "{spread}"
        );
    }

    #[test]
    fn darktables_blur_corrections_apply_to_added_contrast_only() {
        let (p05, p95) = (0.02, 0.1);
        let (_, plain) = auto_mask(p05, p95, 0, 1.0);
        assert!(plain > 0.0);
        let (_, eigf) = auto_mask(p05, p95, EIGF, 1.0);
        let expected = plain + (-0.0276 + 0.01823 + (0.7566 - 1.0) * plain);
        assert!((eigf - expected).abs() < 1e-12);
        let (_, guided) = auto_mask(p05, p95, GUIDED, 1.0);
        assert!((guided - (0.0235 + 1.1225 * plain)).abs() < 1e-12);
        // Wide range: negative contrast, no correction.
        let (_, wide) = auto_mask(0.001, 4.0, EIGF, 1.0);
        assert_eq!(wide, auto_mask(0.001, 4.0, 0, 1.0).1);
        assert!(wide < 0.0);
    }

    #[test]
    fn the_check_picks_the_port_only_when_it_is_closer() {
        // The owner's values follow the port 0.5 lower: the port wins.
        let follows: Vec<(f64, f64)> = [-1.0, -2.0, -3.0, -1.5, -2.5]
            .iter()
            .map(|p| (p - 0.5, *p))
            .collect();
        let s = MaskSetting::learn(&follows);
        assert!(s.uses_port());
        assert!((s.offset + 0.5).abs() < 1e-12 && s.port_error < 1e-12);
        assert!((s.predict(-4.0) + 4.5).abs() < 1e-12);
        // The owner's values stay put whatever the port says: the usual value wins.
        let steady: Vec<(f64, f64)> = [0.3, -0.2, 0.1, -0.3, 0.25]
            .iter()
            .map(|p| (0.1, *p))
            .collect();
        let s = MaskSetting::learn(&steady);
        assert!(!s.uses_port());
        assert_eq!(s.predict(5.0), 0.1);
    }
}
