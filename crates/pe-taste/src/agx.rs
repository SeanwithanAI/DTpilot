//! AgX's range (darktable 5.6.2, `src/iop/agx.c`): the black and white relative exposures and the
//! pivot, read from and written to an AgX history entry.

use anyhow::{Context, Result};
use pe_darktable::{HistoryItem, Value, layouts};
use serde::{Deserialize, Serialize};

/// AgX's range settings.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct AgxRange {
    /// `range_black_relative_ev`, EV below middle grey (negative).
    pub black_ev: f64,
    /// `range_white_relative_ev`, EV above middle grey.
    pub white_ev: f64,
    /// `curve_pivot_x`, the pivot's place in the range (0 to 1).
    pub pivot_x: f64,
}

impl AgxRange {
    /// Reads the range from an AgX history entry.
    pub fn of(agx: &HistoryItem) -> Result<Self> {
        let fields = agx.decode()?;
        Ok(Self {
            black_ev: fields.number("range_black_relative_ev")?,
            white_ev: fields.number("range_white_relative_ev")?,
            pivot_x: fields.number("curve_pivot_x")?,
        })
    }

    /// The EV (relative to middle grey) the pivot sits at.
    pub fn pivot_ev(&self) -> f64 {
        self.black_ev + self.pivot_x * (self.white_ev - self.black_ev)
    }

    /// New black and white points, with the pivot moved so it stays at the same EV (clamped into
    /// the new range), as darktable's `_update_pivot_x` does when the points change.
    pub fn with_points(&self, black_ev: f64, white_ev: f64) -> Self {
        let pivot_ev = self.pivot_ev().clamp(black_ev, white_ev);
        Self {
            black_ev,
            white_ev,
            pivot_x: (pivot_ev - black_ev) / (white_ev - black_ev),
        }
    }

    /// `agx` with this range written into its parameters; everything else is kept.
    pub fn apply_to(&self, agx: &HistoryItem) -> Result<HistoryItem> {
        let mut fields = agx.decode()?;
        for (name, value) in [
            ("range_black_relative_ev", self.black_ev),
            ("range_white_relative_ev", self.white_ev),
            ("curve_pivot_x", self.pivot_x),
        ] {
            let slot = fields
                .0
                .iter_mut()
                .find(|(n, _)| n == name)
                .with_context(|| format!("AgX has no `{name}`"))?;
            slot.1 = Value::Float(value as f32);
        }
        let params =
            layouts().encode_params_onto("agx", agx.version, Some(&agx.params), &fields)?;
        Ok(HistoryItem {
            params,
            ..agx.clone()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_points_keep_the_pivot_at_the_same_ev() {
        // darktable's scene-referred default: -10 / +6.5 EV, pivot at middle grey.
        let base = AgxRange {
            black_ev: -10.0,
            white_ev: 6.5,
            pivot_x: 0.6061,
        };
        let tuned = base.with_points(-4.9, 4.8);
        assert!((tuned.pivot_ev() - base.pivot_ev()).abs() < 1e-12);
        assert!((tuned.pivot_x - (base.pivot_ev() + 4.9) / 9.7).abs() < 1e-12);
        // A pivot outside the new range is clamped to its end.
        let high = AgxRange {
            pivot_x: 1.0,
            ..base
        };
        assert_eq!(high.with_points(-4.0, 3.0).pivot_x, 1.0);
    }
}
