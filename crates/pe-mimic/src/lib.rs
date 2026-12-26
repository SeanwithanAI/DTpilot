//! Style mimic (Phase 3): the darktable settings, shared by every photo, that bring the owner's RAWs
//! closest to a reference look (`pe_metrics::look`). This crate holds the settings ("knobs"), how
//! they become a darktable style, and a bounded Nelder–Mead search; rendering and measuring are
//! given to the search as a function (darktable renders, the CLI measures).
//!
//! The style sets up to three modules, all scene-referred and not camera-specific:
//! - AgX: look brightness and contrast (tone), on the AgX of darktable's import;
//! - color balance rgb: global chroma, and the shadows' and highlights' tint (split toning),
//!   on darktable's defaults (its parameter annotations, src/iop/colorbalancergb.c in 5.6.2);
//! - color equalizer: saturation at each of its eight hue nodes, on darktable's defaults
//!   (src/iop/colorequal.c in 5.6.2), only when a node moved from 1;
//! - a second exposure instance that darkens only the brightest areas (a blown sign or lamp),
//!   through a parametric mask on the input's luminance; only when it darkens;
//! - vignette: its brightness, darktable's default shape, no desaturation; only when it darkens;
//! - grain: its strength at darktable's default coarseness; only when it is above 0.
//!
//! The search runs in stages, each keeping the values before it: tone and tint
//! ([`TONE_AND_TINT`]), the brightest areas ([`HIGHLIGHTS`]), the color equalizer
//! ([`COLOR_EQUALIZER`]), the vignette ([`VIGNETTE`]) and the grain ([`GRAIN`]).

use std::ops::Range;

use anyhow::{Context, Result, ensure};
use pe_darktable::{Fields, HistoryItem, Style, Value, layouts};
use serde::{Deserialize, Serialize};

pub mod look;
pub mod search;

/// One setting the search moves, with the range it may take.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Knob {
    /// What the owner sees, e.g. "AgX contrast".
    pub label: &'static str,
    pub min: f64,
    pub max: f64,
}

/// The color equalizer's eight hue nodes, in darktable's order.
pub const HUE_NODES: [&str; 8] = [
    "red", "orange", "yellow", "green", "cyan", "blue", "lavender", "magenta",
];

/// The tone and tint knobs.
pub const TONE_AND_TINT: Range<usize> = 0..7;
/// The highlight knobs: how far the brightest areas are darkened, and where that starts.
pub const HIGHLIGHTS: Range<usize> = 7..9;
/// The color equalizer's saturation per hue node.
pub const COLOR_EQUALIZER: Range<usize> = 9..17;
/// The vignette's brightness.
pub const VIGNETTE: Range<usize> = 17..18;
/// The grain's strength.
pub const GRAIN: Range<usize> = 18..19;

/// darktable's grain coarseness default, 1600 "ISO" (GRAIN_SCALE_FACTOR 213.2 in grain.c).
const GRAIN_SCALE: f64 = 1600.0 / 213.2;

/// Where the highlight mask's ramp begins, below its full strength: 2 EV.
const HIGHLIGHT_RAMP_EV: f64 = 2.0;
/// darktable's middle grey in scene-linear values, which the mask start is relative to.
const MIDDLE_GREY: f64 = 0.1845;
/// The boost of the highlight mask's luminance channel (its thresholds are stored divided by
/// 2^boost, as darktable's GUI does to reach scene values above 1).
const HIGHLIGHT_MASK_BOOST: f64 = 6.0;

/// How much the color equalizer stage pays for moving a hue node: this times the sum of the squared
/// distances of the saturations from 1, in look distance units. It keeps a hue that is missing
/// from the photos (so the look distance cannot see it) at 1, and a node moves only for a clear
/// gain: 0.3 away from 1 costs 0.045.
pub const SATURATION_PENALTY: f64 = 0.5;

const fn saturation_knob(label: &'static str) -> Knob {
    Knob {
        label,
        min: 0.5,
        max: 1.5,
    }
}

/// The knobs, in the order of [`Settings::values`].
pub const KNOBS: [Knob; 19] = [
    Knob {
        label: "AgX brightness",
        min: 0.5,
        max: 2.5,
    },
    Knob {
        label: "AgX contrast",
        min: 1.0,
        max: 5.0,
    },
    Knob {
        label: "color balance rgb global chroma",
        min: -0.8,
        max: 0.8,
    },
    Knob {
        label: "shadows tint a (green − / magenta +)",
        min: -0.3,
        max: 0.3,
    },
    Knob {
        label: "shadows tint b (blue − / yellow +)",
        min: -0.3,
        max: 0.3,
    },
    Knob {
        label: "highlights tint a",
        min: -0.3,
        max: 0.3,
    },
    Knob {
        label: "highlights tint b",
        min: -0.3,
        max: 0.3,
    },
    Knob {
        label: "brightest areas exposure (EV)",
        min: -3.0,
        max: 0.0,
    },
    Knob {
        label: "brightest areas start (EV over middle grey)",
        min: 1.0,
        max: 6.0,
    },
    saturation_knob("color equalizer saturation red"),
    saturation_knob("color equalizer saturation orange"),
    saturation_knob("color equalizer saturation yellow"),
    saturation_knob("color equalizer saturation green"),
    saturation_knob("color equalizer saturation cyan"),
    saturation_knob("color equalizer saturation blue"),
    saturation_knob("color equalizer saturation lavender"),
    saturation_knob("color equalizer saturation magenta"),
    Knob {
        label: "vignette brightness",
        min: -1.0,
        max: 0.0,
    },
    Knob {
        label: "grain strength",
        min: 0.0,
        max: 60.0,
    },
];

/// The color equalizer stage's price for `saturations` (the [`COLOR_EQUALIZER`] values).
pub fn saturation_penalty(saturations: &[f64]) -> f64 {
    SATURATION_PENALTY * saturations.iter().map(|s| (s - 1.0).powi(2)).sum::<f64>()
}

/// Values of the knobs, each within its range.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    pub values: Vec<f64>,
}

impl Settings {
    /// darktable's own look: AgX as imported (brightness 1, contrast `agx_contrast`), color
    /// balance rgb at its defaults, the brightest areas not darkened, every hue node's
    /// saturation 1.
    pub fn neutral(agx_contrast: f64) -> Self {
        let mut values = vec![1.0, agx_contrast, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 3.0];
        values.extend([1.0; 8]);
        values.extend([0.0, 0.0]);
        Self { values }
    }

    /// Each value moved into its knob's range.
    pub fn clamped(values: &[f64]) -> Self {
        Self {
            values: values
                .iter()
                .zip(KNOBS)
                .map(|(v, k)| v.clamp(k.min, k.max))
                .collect(),
        }
    }

    /// Each value moved into the given bounds (look matching's, [`look::bounds_around`]).
    pub fn clamped_to(values: &[f64], bounds: &[(f64, f64)]) -> Self {
        Self {
            values: values
                .iter()
                .zip(bounds)
                .map(|(v, (lo, hi))| v.clamp(*lo, *hi))
                .collect(),
        }
    }

    /// The settings in words, for the report.
    pub fn describe(&self) -> Vec<String> {
        KNOBS
            .iter()
            .zip(&self.values)
            .map(|(k, v)| format!("{} {v:+.3}", k.label))
            .collect()
    }
}

/// darktable 5.6.2's default parameters of color balance rgb (version 5): every field 0 but the
/// annotated defaults.
pub fn colorbalancergb_defaults() -> Fields {
    let one = |name: &str| match name {
        "shadows_weight" | "highlights_weight" => 1.0,
        "mask_grey_fulcrum" | "grey_fulcrum" => 0.1845,
        _ => 0.0,
    };
    let names = [
        "shadows_Y",
        "shadows_C",
        "shadows_H",
        "midtones_Y",
        "midtones_C",
        "midtones_H",
        "highlights_Y",
        "highlights_C",
        "highlights_H",
        "global_Y",
        "global_C",
        "global_H",
        "shadows_weight",
        "white_fulcrum",
        "highlights_weight",
        "chroma_shadows",
        "chroma_highlights",
        "chroma_global",
        "chroma_midtones",
        "saturation_global",
        "saturation_highlights",
        "saturation_midtones",
        "saturation_shadows",
        "hue_angle",
        "brilliance_global",
        "brilliance_highlights",
        "brilliance_midtones",
        "brilliance_shadows",
        "mask_grey_fulcrum",
        "vibrance",
        "grey_fulcrum",
        "contrast",
    ];
    let mut fields: Vec<(String, Value)> = names
        .iter()
        .map(|n| ((*n).to_owned(), Value::Float(one(n) as f32)))
        .collect();
    // dt_iop_colorbalancrgb_saturation_t: DT_COLORBALANCE_SATURATION_DTUCS.
    fields.push(("saturation_formula".to_owned(), Value::Int(1)));
    Fields(fields)
}

/// darktable 5.6.2's default parameters of the color equalizer (version 4), from its parameter
/// annotations (its `reload_defaults` changes only the GUI).
pub fn colorequal_defaults() -> Fields {
    let mut fields: Vec<(String, Value)> = [
        ("threshold", 0.1),
        ("smoothing_hue", 1.0),
        ("contrast", 0.0),
        ("white_level", 1.0),
        ("chroma_size", 1.5),
        ("param_size", 1.0),
    ]
    .iter()
    .map(|(n, v)| ((*n).to_owned(), Value::Float(*v as f32)))
    .collect();
    fields.push(("use_filter".to_owned(), Value::Int(1)));
    for (kind, default) in [("sat", 1.0f32), ("hue", 0.0), ("bright", 1.0)] {
        for node in HUE_NODES {
            fields.push((format!("{kind}_{node}"), Value::Float(default)));
        }
    }
    fields.push(("hue_shift".to_owned(), Value::Float(0.0)));
    Fields(fields)
}

/// darktable 5.6.2's parameters of the vignette (version 4) from its annotations (it has no
/// `reload_defaults`; `center` has no annotation and is 0), with `brightness` and no change of
/// saturation.
pub fn vignette_params(brightness: f64) -> Fields {
    let float = |n: &str, v: f64| (n.to_owned(), Value::Float(v as f32));
    Fields(vec![
        float("scale", 80.0),
        float("falloff_scale", 50.0),
        float("brightness", brightness),
        float("saturation", 0.0),
        (
            "center".to_owned(),
            Value::Struct(Fields(vec![float("x", 0.0), float("y", 0.0)])),
        ),
        ("autoratio".to_owned(), Value::Int(0)),
        float("whratio", 1.0),
        float("shape", 1.0),
        ("dithering".to_owned(), Value::Int(0)),
        ("unbound".to_owned(), Value::Int(1)),
    ])
}

/// darktable 5.6.2's parameters of grain (version 2) from its annotations (lightness channel,
/// coarseness 1600 ISO, mid-tones bias 100), with `strength`.
pub fn grain_params(strength: f64) -> Fields {
    Fields(vec![
        ("channel".to_owned(), Value::Int(2)),
        ("scale".to_owned(), Value::Float(GRAIN_SCALE as f32)),
        ("strength".to_owned(), Value::Float(strength as f32)),
        ("midtones_bias".to_owned(), Value::Float(100.0)),
    ])
}

/// darktable's default blending (version 14) for a module working in `colorspace`
/// (`dt_develop_blend_colorspace_t`), from the import AgX's (scene-referred RGB): the same with the
/// space changed and no channel boosts (darktable sets boosts only for scene-referred RGB), as in
/// the owner's grain entries (Lab, no boosts).
pub fn default_blend(base: &[u8], colorspace: i32) -> Result<Vec<u8>> {
    let mut fields = layouts().decode_blend(14, base)?;
    for (name, value) in fields.0.iter_mut() {
        match name.as_str() {
            "blend_cst" => *value = Value::Int(colorspace),
            "blendif_boost_factors" => {
                if let Value::List(items) = value {
                    items.iter_mut().for_each(|v| *v = Value::Float(0.0));
                }
            }
            _ => {}
        }
    }
    layouts().encode_blend(14, Some(base), &fields)
}

/// darktable 5.6.2's parameters of exposure (version 7) for an added instance: the annotated
/// defaults as `reload_defaults` sets them for an instance that is not the first (manual mode, no
/// black level, no exposure-bias compensation, no highlight-preservation compensation), with
/// `exposure` EV.
pub fn exposure_instance(exposure: f64) -> Fields {
    Fields(vec![
        ("mode".to_owned(), Value::Int(0)),
        ("black".to_owned(), Value::Float(0.0)),
        ("exposure".to_owned(), Value::Float(exposure as f32)),
        ("deflicker_percentile".to_owned(), Value::Float(50.0)),
        ("deflicker_target_level".to_owned(), Value::Float(-4.0)),
        ("compensate_exposure_bias".to_owned(), Value::Int(0)),
        ("compensate_hilite_pres".to_owned(), Value::Int(0)),
    ])
}

/// Blending (version 14) that applies a module only where the input's luminance is above
/// `start_ev` over middle grey, rising over [`HIGHLIGHT_RAMP_EV`] below it: a parametric mask on
/// darktable's gray channel (DEVELOP_BLENDIF_GRAY_in, the working profile's luminance) in
/// scene-referred RGB, open at the top. `base` is darktable's default blending for that space
/// (the import AgX's), so everything else is darktable's.
pub fn highlight_mask(base: &[u8], start_ev: f64) -> Result<Vec<u8>> {
    let mut fields = layouts().decode_blend(14, base)?;
    let set_value = |fields: &mut Fields, name: &str, value: Value| -> Result<()> {
        let slot = fields
            .0
            .iter_mut()
            .find(|(n, _)| n == name)
            .with_context(|| format!("no blend field `{name}`"))?;
        slot.1 = value;
        Ok(())
    };
    let set_item = |fields: &mut Fields, name: &str, index: usize, value: f32| -> Result<()> {
        match fields.0.iter_mut().find(|(n, _)| n == name) {
            Some((_, Value::List(items))) if index < items.len() => {
                items[index] = Value::Float(value);
                Ok(())
            }
            _ => anyhow::bail!("no blend list `{name}` with item {index}"),
        }
    };
    // DEVELOP_MASK_ENABLED | DEVELOP_MASK_CONDITIONAL; DEVELOP_BLEND_CS_RGB_SCENE;
    // DEVELOP_BLEND_NORMAL2; only the gray input channel (bit 0) active.
    set_value(&mut fields, "mask_mode", Value::UInt(1 | 4))?;
    set_value(&mut fields, "blend_cst", Value::Int(4))?;
    set_value(&mut fields, "blend_mode", Value::UInt(0x18))?;
    set_value(&mut fields, "opacity", Value::Float(100.0))?;
    set_value(&mut fields, "blendif", Value::UInt(1))?;
    let scale = HIGHLIGHT_MASK_BOOST.exp2();
    let full = MIDDLE_GREY * start_ev.exp2();
    let zero = full / HIGHLIGHT_RAMP_EV.exp2();
    // Lower outer (zero below), lower inner (full from), upper inner and outer at 1: open.
    for (i, v) in [zero / scale, full / scale, 1.0, 1.0]
        .into_iter()
        .enumerate()
    {
        set_item(&mut fields, "blendif_parameters", i, v as f32)?;
    }
    set_item(
        &mut fields,
        "blendif_boost_factors",
        0,
        HIGHLIGHT_MASK_BOOST as f32,
    )?;
    layouts().encode_blend(14, Some(base), &fields)
}

fn set(fields: &mut Fields, name: &str, value: f64) -> Result<()> {
    let slot = fields
        .0
        .iter_mut()
        .find(|(n, _)| n == name)
        .with_context(|| format!("no field `{name}`"))?;
    slot.1 = Value::Float(value as f32);
    Ok(())
}

/// A tint (a, b) as color balance rgb's chroma and hue angle in degrees.
fn chroma_hue(a: f64, b: f64) -> (f64, f64) {
    (a.hypot(b), b.atan2(a).to_degrees().rem_euclid(360.0))
}

/// The style for `settings`. `agx` is darktable's import AgX entry: its parameters are the base
/// and its blending (darktable's default) is used for both modules.
pub fn style(
    name: &str,
    description: &str,
    settings: &Settings,
    agx: &HistoryItem,
) -> Result<Style> {
    ensure!(agx.operation == "agx", "not AgX: {}", agx.operation);
    ensure!(
        settings.values.len() == KNOBS.len(),
        "wrong number of settings"
    );
    let v = &settings.values;
    let mut agx_fields = agx.decode()?;
    set(&mut agx_fields, "look_brightness", v[0])?;
    set(&mut agx_fields, "curve_contrast_around_pivot", v[1])?;
    let agx_params =
        layouts().encode_params_onto("agx", agx.version, Some(&agx.params), &agx_fields)?;

    let mut cb = colorbalancergb_defaults();
    set(&mut cb, "chroma_global", v[2])?;
    let (sc, sh) = chroma_hue(v[3], v[4]);
    set(&mut cb, "shadows_C", sc)?;
    set(&mut cb, "shadows_H", sh)?;
    let (hc, hh) = chroma_hue(v[5], v[6]);
    set(&mut cb, "highlights_C", hc)?;
    set(&mut cb, "highlights_H", hh)?;
    let cb_params = layouts().encode_params("colorbalancergb", 5, &cb)?;

    let item = |num: u32, operation: &str, version: u32, params: Vec<u8>| HistoryItem {
        num,
        operation: operation.to_owned(),
        enabled: true,
        version,
        params,
        blend_version: agx.blend_version,
        blend_params: agx.blend_params.clone(),
        multi_priority: 0,
        multi_name: String::new(),
        multi_name_hand_edited: false,
    };
    let mut items = vec![
        item(0, "agx", agx.version, agx_params),
        item(1, "colorbalancergb", 5, cb_params),
    ];
    let darken = v[HIGHLIGHTS.start];
    if (darken as f32) != 0.0 {
        ensure!(
            agx.blend_version == 14,
            "the import's blending is version {}, the highlight mask needs 14",
            agx.blend_version
        );
        items.push(HistoryItem {
            multi_priority: 1,
            multi_name: "dtpilot highlights".to_owned(),
            multi_name_hand_edited: true,
            blend_params: highlight_mask(&agx.blend_params, v[HIGHLIGHTS.start + 1])?,
            ..item(
                2,
                "exposure",
                7,
                layouts().encode_params("exposure", 7, &exposure_instance(darken))?,
            )
        });
    }
    let saturations = &v[COLOR_EQUALIZER];
    if saturations.iter().any(|s| (*s as f32) != 1.0) {
        let mut ce = colorequal_defaults();
        for (node, s) in HUE_NODES.iter().zip(saturations) {
            set(&mut ce, &format!("sat_{node}"), *s)?;
        }
        items.push(item(
            items.len() as u32,
            "colorequal",
            4,
            layouts().encode_params("colorequal", 4, &ce)?,
        ));
    }
    let vignette = v[VIGNETTE.start];
    let grain = v[GRAIN.start];
    if (vignette as f32) != 0.0 || (grain as f32) != 0.0 {
        ensure!(
            agx.blend_version == 14,
            "the import's blending is version {}, vignette and grain need 14",
            agx.blend_version
        );
    }
    if (vignette as f32) != 0.0 {
        // Blending as darktable writes it for the vignette in the scene-referred workflow (the
        // owner's sidecars): scene-referred RGB, as AgX's.
        items.push(item(
            items.len() as u32,
            "vignette",
            4,
            layouts().encode_params("vignette", 4, &vignette_params(vignette))?,
        ));
    }
    if (grain as f32) != 0.0 {
        // Grain works in Lab (DEVELOP_BLEND_CS_LAB).
        items.push(HistoryItem {
            blend_params: default_blend(&agx.blend_params, 2)?,
            ..item(
                items.len() as u32,
                "grain",
                2,
                layouts().encode_params("grain", 2, &grain_params(grain))?,
            )
        });
    }
    Ok(Style {
        name: name.to_owned(),
        description: description.to_owned(),
        iop_list: None,
        items,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_color_equalizers_defaults_cover_its_layout() {
        let blob = layouts()
            .encode_params("colorequal", 4, &colorequal_defaults())
            .unwrap();
        assert_eq!(blob.len(), 128);
        let back = layouts().decode_params("colorequal", 4, &blob).unwrap();
        assert!((back.number("threshold").unwrap() - 0.1).abs() < 1e-6);
        assert_eq!(back.number("sat_magenta").unwrap(), 1.0);
        assert_eq!(back.number("bright_red").unwrap(), 1.0);
    }

    #[test]
    fn darktables_defaults_encode_and_tints_become_chroma_and_hue() {
        let blob = layouts()
            .encode_params("colorbalancergb", 5, &colorbalancergb_defaults())
            .unwrap();
        assert_eq!(blob.len(), 132);
        let back = layouts()
            .decode_params("colorbalancergb", 5, &blob)
            .unwrap();
        assert!((back.number("grey_fulcrum").unwrap() - 0.1845).abs() < 1e-6);
        assert_eq!(back.number("saturation_formula").unwrap(), 1.0);
        let (c, h) = chroma_hue(0.0, 0.1);
        assert!((c - 0.1).abs() < 1e-12 && (h - 90.0).abs() < 1e-9);
        let (_, h) = chroma_hue(0.0, -0.1);
        assert!((h - 270.0).abs() < 1e-9);
        let mut values = vec![9.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.5, 9.0];
        values.extend([1.0; 8]);
        values.extend([0.5, 80.0]);
        values[COLOR_EQUALIZER.start] = 0.0;
        let clamped = Settings::clamped(&values);
        assert_eq!(clamped.values[0], 2.5);
        assert_eq!(clamped.values[1], 1.0);
        assert_eq!(clamped.values[COLOR_EQUALIZER.start], 0.5);
        assert_eq!(clamped.values[HIGHLIGHTS], [0.0, 6.0]);
        assert_eq!(clamped.values[VIGNETTE.start..], [0.0, 60.0]);
        assert_eq!(Settings::neutral(3.0).values.len(), KNOBS.len());
        assert_eq!(TONE_AND_TINT.end, HIGHLIGHTS.start);
        assert_eq!(HIGHLIGHTS.end, COLOR_EQUALIZER.start);
        assert_eq!(COLOR_EQUALIZER.end, VIGNETTE.start);
        assert_eq!(VIGNETTE.end, GRAIN.start);
        assert_eq!(GRAIN.end, KNOBS.len());
        assert_eq!(saturation_penalty(&[1.0; 8]), 0.0);
        assert!((saturation_penalty(&[1.3, 0.8]) - 0.5 * 0.13).abs() < 1e-12);
    }

    #[test]
    fn the_style_carries_the_settings_on_the_import_agx() {
        let Some(path) = pe_testkit::reference_file("edited-examples/photo-66.ARW.xmp") else {
            return;
        };
        let sidecar = pe_darktable::Sidecar::load(&path).unwrap();
        let agx = sidecar
            .history
            .iter()
            .find(|h| h.operation == "agx")
            .unwrap()
            .clone();
        let mut values = vec![1.2, 2.5, 0.1, 0.0, -0.05, 0.03, 0.04, 0.0, 3.0];
        values.extend([1.0; 8]);
        values.extend([0.0, 0.0]);
        // Neutral hue nodes and highlights: no color equalizer, no second exposure.
        let plain = style(
            "Mimic test",
            "",
            &Settings {
                values: values.clone(),
            },
            &agx,
        )
        .unwrap();
        assert_eq!(plain.items.len(), 2);
        values[COLOR_EQUALIZER.start + 2] = 1.25;
        let settings = Settings { values };
        let style = style("Mimic test", "", &settings, &agx).unwrap();
        assert_eq!(style.items.len(), 3);
        let e = style.items[2].decode().unwrap();
        assert_eq!(style.items[2].operation, "colorequal");
        assert!((e.number("sat_yellow").unwrap() - 1.25).abs() < 1e-6);
        assert_eq!(e.number("sat_orange").unwrap(), 1.0);
        assert_eq!(e.number("hue_yellow").unwrap(), 0.0);
        assert!((e.number("chroma_size").unwrap() - 1.5).abs() < 1e-6);
        assert_eq!(e.number("use_filter").unwrap(), 1.0);
        let a = style.items[0].decode().unwrap();
        assert!((a.number("look_brightness").unwrap() - 1.2).abs() < 1e-6);
        assert!((a.number("curve_contrast_around_pivot").unwrap() - 2.5).abs() < 1e-6);
        // Everything else is the import's AgX.
        let base = agx.decode().unwrap();
        assert_eq!(
            a.number("range_black_relative_ev").unwrap(),
            base.number("range_black_relative_ev").unwrap()
        );
        let c = style.items[1].decode().unwrap();
        assert!((c.number("shadows_C").unwrap() - 0.05).abs() < 1e-6);
        assert!((c.number("shadows_H").unwrap() - 270.0).abs() < 1e-3);
        assert!((c.number("highlights_C").unwrap() - 0.05).abs() < 1e-6);
        // It is written as a .dtstyle and read back the same.
        let back = Style::parse(&style.to_dtstyle()).unwrap();
        assert_eq!(back, style);

        // The brightest areas darkened: a second exposure instance with a parametric mask.
        let mut values = settings.values.clone();
        values[HIGHLIGHTS].copy_from_slice(&[-1.5, 4.0]);
        let style = super::style("Mimic test", "", &Settings { values }, &agx).unwrap();
        assert_eq!(style.items.len(), 4);
        let x = &style.items[2];
        assert_eq!((x.operation.as_str(), x.version), ("exposure", 7));
        assert_eq!(
            (x.multi_priority, x.multi_name.as_str()),
            (1, "dtpilot highlights")
        );
        assert_eq!(style.items[3].num, 3);
        let p = x.decode().unwrap();
        assert!((p.number("exposure").unwrap() + 1.5).abs() < 1e-6);
        assert_eq!(p.number("compensate_exposure_bias").unwrap(), 0.0);
        assert_eq!(x.blend_version, 14);
        let b = layouts().decode_blend(14, &x.blend_params).unwrap();
        assert_eq!(b.number("mask_mode").unwrap(), 5.0);
        assert_eq!(b.number("blend_cst").unwrap(), 4.0);
        assert_eq!(b.number("blend_mode").unwrap(), 24.0);
        assert_eq!(b.number("blendif").unwrap(), 1.0);
        let t = b.numbers("blendif_parameters").unwrap();
        let boost = b.numbers("blendif_boost_factors").unwrap()[0];
        // Full strength from 4 EV over middle grey, nothing below 2 EV over it, open at the top.
        let full = t[1] * boost.exp2();
        assert!((full - 0.1845 * 16.0).abs() < 1e-4, "{full}");
        assert!((t[0] * boost.exp2() - 0.1845 * 4.0).abs() < 1e-4);
        assert_eq!((t[2], t[3]), (1.0, 1.0));
        // Every other channel and field as in darktable's default blending (the import's).
        let a = layouts().decode_blend(14, &agx.blend_params).unwrap();
        assert_eq!(t[4..], a.numbers("blendif_parameters").unwrap()[4..]);
        assert_eq!(
            b.number("feather_version").unwrap(),
            a.number("feather_version").unwrap()
        );
        let back = Style::parse(&style.to_dtstyle()).unwrap();
        assert_eq!(back, style);

        // Vignette and grain, after the rest, on darktable's defaults.
        let mut values = settings.values.clone();
        values[VIGNETTE.start] = -0.4;
        values[GRAIN.start] = 20.0;
        let style = super::style("Mimic test", "", &Settings { values }, &agx).unwrap();
        let ops: Vec<&str> = style.items.iter().map(|i| i.operation.as_str()).collect();
        assert_eq!(
            ops,
            ["agx", "colorbalancergb", "colorequal", "vignette", "grain"]
        );
        let v = style.items[3].decode().unwrap();
        assert!((v.number("brightness").unwrap() + 0.4).abs() < 1e-6);
        assert_eq!(v.number("saturation").unwrap(), 0.0);
        assert_eq!(v.number("scale").unwrap(), 80.0);
        assert_eq!(v.number("unbound").unwrap(), 1.0);
        let g = style.items[4].decode().unwrap();
        assert_eq!(g.number("strength").unwrap(), 20.0);
        assert!((g.number("scale").unwrap() - 7.5047).abs() < 1e-4);
        assert_eq!(style.items[3].blend_params, agx.blend_params);
        let b = layouts()
            .decode_blend(14, &style.items[4].blend_params)
            .unwrap();
        assert_eq!(b.number("blend_cst").unwrap(), 2.0);
        assert_eq!(b.number("mask_mode").unwrap(), 0.0);
        assert!(
            b.numbers("blendif_boost_factors")
                .unwrap()
                .iter()
                .all(|f| *f == 0.0)
        );
        assert_eq!(style.items[4].num, 4);
        let back = Style::parse(&style.to_dtstyle()).unwrap();
        assert_eq!(back, style);
    }
}
