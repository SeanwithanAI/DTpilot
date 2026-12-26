//! Repeating the owner's consistent white-balance shift on color calibration (`channelmixerrgb`).
//! darktable's import sets the illuminant to "daylight" (2) with a temperature; for daylight and
//! "black body" (6) darktable recomputes x/y from the temperature when it processes
//! (`illuminant_to_xy`, src/common/illuminants.h in 5.6.2), so the shift is a new temperature:
//! `1e6 / (1e6 / T + shift_mired)`. x/y are written as darktable computes them, so the module's
//! sliders show the same values. A "custom" illuminant (7, what darktable-cli's import writes: the
//! camera's white balance as x/y) is used by darktable as x/y; it is moved along the temperature
//! keeping its tint: `xy = locus(T') + (xy − locus(T))`, the locus being daylight (black body below
//! 4000 K). Other illuminant types (as shot, detected, fluorescent…) are left alone.

use anyhow::{Context, Result, bail};
use pe_darktable::{HistoryItem, Value, layouts};

/// darktable's `dt_illuminant_t` values that follow the temperature.
const DAYLIGHT: u32 = 2;
const BLACK_BODY: u32 = 6;
const CUSTOM: u32 = 7;

/// darktable's `CCT_to_xy_daylight`: (0, 0) outside 4000–25000 K.
pub fn daylight_xy(t: f32) -> (f32, f32) {
    let x = if (4000.0..=7000.0).contains(&t) {
        ((-4.6070e9 / t + 2.9678e6) / t + 0.09911e3) / t + 0.244063
    } else if t > 7000.0 && t <= 25000.0 {
        ((-2.0064e9 / t + 1.9018e6) / t + 0.24748e3) / t + 0.237040
    } else {
        0.0
    };
    let y = (-3.0 * x + 2.87) * x - 0.275;
    if x == 0.0 { (0.0, 0.0) } else { (x, y) }
}

/// darktable's `CCT_to_xy_blackbody`: (0, 0) outside 1667–25000 K.
// The constants are darktable's, digit for digit; f32 rounds them as C does.
#[allow(clippy::excessive_precision)]
pub fn blackbody_xy(t: f32) -> (f32, f32) {
    let x = if (1667.0..=4000.0).contains(&t) {
        ((-0.2661239e9 / t - 0.2343589e6) / t + 0.8776956e3) / t + 0.179910
    } else if t > 4000.0 && t <= 25000.0 {
        ((-3.0258469e9 / t + 2.1070379e6) / t + 0.2226347e3) / t + 0.240390
    } else {
        0.0
    };
    let y = if (1667.0..=2222.0).contains(&t) {
        ((-1.1063814 * x - 1.34811020) * x + 2.18555832) * x - 0.20219683
    } else if t > 2222.0 && t <= 4000.0 {
        ((-0.9549476 * x - 1.37418593) * x + 2.09137015) * x - 0.16748867
    } else if t > 4000.0 && t <= 25000.0 {
        ((3.0817580 * x - 5.87338670) * x + 3.75112997) * x - 0.37001483
    } else {
        0.0
    };
    (x, y)
}

/// darktable's x/y for a daylight or black-body illuminant at `t` (daylight falls back to black
/// body outside its range, as darktable does).
fn xy(illuminant: u32, t: f32) -> Option<(f32, f32)> {
    let daylight = (illuminant == DAYLIGHT).then(|| daylight_xy(t));
    let xy = match daylight {
        Some(xy) if xy.0 != 0.0 && xy.1 != 0.0 => xy,
        _ => blackbody_xy(t),
    };
    (xy.0 != 0.0 && xy.1 != 0.0).then_some(xy)
}

/// Color calibration with its illuminant moved by `shift_mired` (positive: a lower
/// temperature). `Ok(None)` when the illuminant does not follow a temperature (as shot,
/// custom, detected…) or the new temperature is outside darktable's models.
pub fn shift_illuminant(
    item: &HistoryItem,
    shift_mired: f64,
) -> Result<Option<(HistoryItem, f64)>> {
    if item.operation != "channelmixerrgb" {
        bail!("not color calibration: {}", item.operation);
    }
    let mut fields = item.decode()?;
    let illuminant = fields.number("illuminant")? as u32;
    if ![DAYLIGHT, BLACK_BODY, CUSTOM].contains(&illuminant) {
        return Ok(None);
    }
    let old = fields.number("temperature")?;
    let mired = 1e6 / old + shift_mired;
    if mired <= 0.0 {
        return Ok(None);
    }
    let t = (1e6 / mired) as f32;
    let (x, y) = if illuminant == CUSTOM {
        let (Some(from), Some(to)) = (xy(DAYLIGHT, old as f32), xy(DAYLIGHT, t)) else {
            return Ok(None);
        };
        let (x0, y0) = (fields.number("x")? as f32, fields.number("y")? as f32);
        (to.0 + (x0 - from.0), to.1 + (y0 - from.1))
    } else {
        let Some(xy) = xy(illuminant, t) else {
            return Ok(None);
        };
        xy
    };
    for (name, value) in [("temperature", t), ("x", x), ("y", y)] {
        let slot = fields
            .0
            .iter_mut()
            .find(|(n, _)| n == name)
            .with_context(|| format!("color calibration has no `{name}`"))?;
        slot.1 = Value::Float(value);
    }
    let params = layouts().encode_params_onto(
        "channelmixerrgb",
        item.version,
        Some(&item.params),
        &fields,
    )?;
    Ok(Some((
        HistoryItem {
            params,
            ..item.clone()
        },
        t as f64,
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn darktables_curves() {
        // D65 is near (0.3127, 0.3290) at 6504 K on the daylight locus.
        let (x, y) = daylight_xy(6504.0);
        assert!(
            (x - 0.3127).abs() < 5e-4 && (y - 0.3291).abs() < 5e-4,
            "{x} {y}"
        );
        // Illuminant A, 2856 K, is (0.4476, 0.4074) on the black-body locus (the spline is within
        // 1e-3 of it).
        let (x, y) = blackbody_xy(2856.0);
        assert!(
            (x - 0.4476).abs() < 1e-3 && (y - 0.4074).abs() < 1e-3,
            "{x} {y}"
        );
        assert_eq!(daylight_xy(3000.0), (0.0, 0.0));
        // Daylight below 4000 K falls back to black body, as in darktable.
        assert_eq!(xy(DAYLIGHT, 3000.0), Some(blackbody_xy(3000.0)));
        assert_eq!(xy(DAYLIGHT, 30000.0), None);
    }

    #[test]
    fn the_owners_import_entry_is_shifted_and_x_y_follow() {
        let Some(path) = pe_testkit::reference_file("edited-examples/photo-23.ARW.xmp") else {
            return;
        };
        let text = std::fs::read_to_string(path).unwrap();
        let sidecar = pe_darktable::Sidecar::parse(&text).unwrap();
        let import = sidecar
            .history
            .iter()
            .find(|h| h.operation == "channelmixerrgb")
            .unwrap();
        let before = import.decode().unwrap();
        assert_eq!(before.number("illuminant").unwrap(), 2.0);
        let t0 = before.number("temperature").unwrap();
        let (shifted, t) = shift_illuminant(import, 10.0).unwrap().unwrap();
        assert!((1e6 / t - (1e6 / t0 + 10.0)).abs() < 0.01, "{t0} → {t}");
        let after = shifted.decode().unwrap();
        assert!((after.number("temperature").unwrap() - t).abs() < 0.01);
        let (x, y) = daylight_xy(t as f32);
        assert_eq!(after.number("x").unwrap(), x as f64);
        assert_eq!(after.number("y").unwrap(), y as f64);
        // Everything else unchanged.
        for (name, value) in &before.0 {
            if !["temperature", "x", "y"].contains(&name.as_str()) {
                assert_eq!(
                    after.0.iter().find(|(n, _)| n == name).unwrap().1,
                    *value,
                    "{name}"
                );
            }
        }
        assert_eq!(shifted.blend_params, import.blend_params);
        // No shift: back where it was (x/y as darktable computes them).
        let (same, t) = shift_illuminant(import, 0.0).unwrap().unwrap();
        assert!((t - t0).abs() < 0.01);
        assert_eq!(same.operation, "channelmixerrgb");
        // A custom illuminant keeps its tint (its offset from the locus).
        let Some(path) = pe_testkit::reference_file("edited-examples/photo-24.ARW.xmp") else {
            return;
        };
        let text = std::fs::read_to_string(path).unwrap();
        let other = pe_darktable::Sidecar::parse(&text).unwrap();
        let custom = other
            .history
            .iter()
            .filter(|h| h.operation == "channelmixerrgb")
            .find(|h| h.decode().unwrap().number("illuminant").unwrap() == 7.0)
            .unwrap();
        let c0 = custom.decode().unwrap();
        let (moved, t) = shift_illuminant(custom, -15.0).unwrap().unwrap();
        let c1 = moved.decode().unwrap();
        let t0 = c0.number("temperature").unwrap() as f32;
        let locus0 = xy(DAYLIGHT, t0).unwrap();
        let locus1 = xy(DAYLIGHT, t as f32).unwrap();
        for (name, i) in [("x", 0), ("y", 1)] {
            let tint0 = c0.number(name).unwrap() as f32 - [locus0.0, locus0.1][i];
            let tint1 = c1.number(name).unwrap() as f32 - [locus1.0, locus1.1][i];
            assert!((tint0 - tint1).abs() < 1e-6, "{name}: {tint0} vs {tint1}");
        }
        assert!(t > t0 as f64);
        // As shot in camera is left alone.
        let mut fields = custom.decode().unwrap();
        fields
            .0
            .iter_mut()
            .find(|(n, _)| n == "illuminant")
            .unwrap()
            .1 = pe_darktable::Value::Int(10);
        let as_shot = HistoryItem {
            params: layouts()
                .encode_params_onto(
                    "channelmixerrgb",
                    custom.version,
                    Some(&custom.params),
                    &fields,
                )
                .unwrap(),
            ..custom.clone()
        };
        assert!(shift_illuminant(&as_shot, 10.0).unwrap().is_none());
    }
}
