//! Look matching (Phase 3, `dtpilot autopilot --look`): the tone and color knobs of style mimic
//! ([`TONE_AND_TINT`] and [`COLOR_EQUALIZER`]), but on one photo's own edit. Where mimic starts
//! from darktable's defaults, a look edit starts from the photo's AgX, color balance rgb and color
//! equalizer as dtpilot's sidecar has them (the owner's usual chroma and saturation included), and
//! writes only the modules the search moved, as new history entries on top.

use anyhow::{Result, bail, ensure};
use pe_darktable::{HistoryItem, Value, layouts};

use super::{
    COLOR_EQUALIZER, GRAIN, HIGHLIGHTS, HUE_NODES, KNOBS, Settings, VIGNETTE, chroma_hue,
    colorbalancergb_defaults, colorequal_defaults, exposure_instance, highlight_mask, set,
};

/// The color equalizer's nodes whose hue [`Cast`] shifts: the cool ones.
pub const COOL_NODES: [&str; 3] = ["cyan", "blue", "lavender"];

/// The lean of the colors, as `--look-closest` moves it on top of the edit: color calibration's
/// illuminant (x, y) and the hue of the color equalizer's cool nodes, in degrees.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Cast {
    pub white_balance: [f64; 2],
    pub hues: [f64; 3],
    /// How far AgX's black point moves, in EV (negative: deeper shadows keep detail).
    pub black: f64,
    /// How much lighter than now the darkest black is on screen (AgX's target black, linear, a share
    /// of white). Look matching leaves it at 0: a feeling may ask for faded blacks.
    pub faded: f64,
}

/// The bounds of [`Cast::black`]: the owner's usual black point clips a night scene's shadows.
pub const BLACK_SHIFT: (f64, f64) = (-8.0, 0.0);

/// What each [`Cast`] value is called in the report, and its bounds. The white balance may move
/// little: it casts the whole photo.
pub const CAST_KNOBS: [super::Knob; 5] = [
    super::Knob {
        label: "white balance x",
        min: -0.03,
        max: 0.03,
    },
    super::Knob {
        label: "white balance y",
        min: -0.03,
        max: 0.03,
    },
    super::Knob {
        label: "color equalizer hue cyan",
        min: -60.0,
        max: 60.0,
    },
    super::Knob {
        label: "color equalizer hue blue",
        min: -60.0,
        max: 60.0,
    },
    super::Knob {
        label: "color equalizer hue lavender",
        min: -60.0,
        max: 60.0,
    },
];

impl Cast {
    /// From values in the order of [`CAST_KNOBS`].
    pub fn of(v: &[f64]) -> Self {
        Self {
            white_balance: [v[0], v[1]],
            hues: [v[2], v[3], v[4]],
            black: 0.0,
            faded: 0.0,
        }
    }
}

/// The modules of a photo's edit that a look edit changes, as they are in effect.
#[derive(Clone, Debug, PartialEq)]
pub struct LookBase {
    pub agx: HistoryItem,
    pub colorbalancergb: Option<HistoryItem>,
    pub colorequal: Option<HistoryItem>,
    /// Color calibration, if it is on, at the version (3) whose illuminant [`Cast`] knows.
    pub calibration: Option<HistoryItem>,
    /// The edit already has a second exposure instance: the highlight mask would replace it.
    pub second_exposure: bool,
}

impl LookBase {
    /// From the modules in effect in a sidecar (`Sidecar::modules`): the first instance of each,
    /// if enabled. AgX is required, at version 7; color balance rgb must be version 5 and the
    /// color equalizer version 4 (the layouts the knobs know).
    pub fn of(modules: &[HistoryItem]) -> Result<Self> {
        let first = |operation: &str| {
            modules
                .iter()
                .find(|m| m.operation == operation && m.multi_priority == 0 && m.enabled)
                .cloned()
        };
        let agx = first("agx").ok_or_else(|| {
            anyhow::anyhow!("the edit has no AgX (is the scene-referred AgX workflow on?)")
        })?;
        let colorbalancergb = first("colorbalancergb");
        let colorequal = first("colorequal");
        for (item, version) in [
            (Some(&agx), 7),
            (colorbalancergb.as_ref(), 5),
            (colorequal.as_ref(), 4),
        ] {
            if let Some(item) = item {
                ensure!(
                    item.version == version,
                    "{} is version {}, look matching knows {version}",
                    item.operation,
                    item.version
                );
            }
        }
        Ok(Self {
            agx,
            colorbalancergb,
            colorequal,
            calibration: first("channelmixerrgb").filter(|c| c.version == 3),
            second_exposure: modules
                .iter()
                .any(|m| m.operation == "exposure" && m.multi_priority > 0),
        })
    }

    /// The knobs as the edit has them: AgX's brightness and contrast, color balance rgb's global
    /// chroma and shadows' and highlights' tints, and the color equalizer's saturations (0 and 1
    /// for a module the edit lacks); the knobs look matching does not move are neutral.
    pub fn start(&self) -> Result<Settings> {
        let agx = self.agx.decode()?;
        let mut values = vec![0.0; KNOBS.len()];
        values[0] = agx.number("look_brightness")?;
        values[1] = agx.number("curve_contrast_around_pivot")?;
        if let Some(cb) = &self.colorbalancergb {
            let f = cb.decode()?;
            values[2] = f.number("chroma_global")?;
            let tint = |c: f64, h: f64| (c * h.to_radians().cos(), c * h.to_radians().sin());
            (values[3], values[4]) = tint(f.number("shadows_C")?, f.number("shadows_H")?);
            (values[5], values[6]) = tint(f.number("highlights_C")?, f.number("highlights_H")?);
        }
        values[HIGHLIGHTS.start + 1] = 3.0;
        match &self.colorequal {
            Some(ce) => {
                let f = ce.decode()?;
                for (i, node) in HUE_NODES.iter().enumerate() {
                    values[COLOR_EQUALIZER.start + i] = f.number(&format!("sat_{node}"))?;
                }
            }
            None => values[COLOR_EQUALIZER].fill(1.0),
        }
        Ok(Settings { values })
    }

    /// The history entries that give the edit `settings`: each module whose knobs differ from
    /// [`LookBase::start`], its other parameters and blending as the edit has them (darktable's
    /// defaults and AgX's blending for a module the edit lacks). Empty when nothing moved.
    pub fn entries(&self, settings: &Settings) -> Result<Vec<HistoryItem>> {
        self.entries_with(settings, &Cast::default())
    }

    /// [`LookBase::entries`] with the colors' lean moved by `cast`, and the brightest areas
    /// darkened if `settings` says so (mimic's masked exposure instance).
    pub fn entries_with(&self, settings: &Settings, cast: &Cast) -> Result<Vec<HistoryItem>> {
        ensure!(
            settings.values.len() == KNOBS.len(),
            "wrong number of settings"
        );
        let start = self.start()?;
        let v = &settings.values;
        let moved = |range: std::ops::Range<usize>| {
            range
                .clone()
                .any(|i| (v[i] as f32) != (start.values[i] as f32))
        };
        ensure!(
            !moved(VIGNETTE) && !moved(GRAIN),
            "look matching moves only tone, color and the brightest areas"
        );
        let entry = |base: Option<&HistoryItem>, operation: &str, version: u32, params| {
            let blend = base.unwrap_or(&self.agx);
            HistoryItem {
                num: 0,
                operation: operation.to_owned(),
                enabled: true,
                version,
                params,
                blend_version: blend.blend_version,
                blend_params: blend.blend_params.clone(),
                multi_priority: 0,
                multi_name: base.map(|b| b.multi_name.clone()).unwrap_or_default(),
                multi_name_hand_edited: base.is_some_and(|b| b.multi_name_hand_edited),
            }
        };
        let mut items = Vec::new();
        if cast.white_balance.iter().any(|d| (*d as f32) != 0.0) {
            let Some(cc) = &self.calibration else {
                bail!("the edit has no color calibration to shift");
            };
            let mut f = cc.decode()?;
            for (name, shift) in ["x", "y"].into_iter().zip(cast.white_balance) {
                let own = f.number(name)?;
                set(&mut f, name, own + shift)?;
            }
            // DT_ILLUMINANT_CUSTOM: the light is the x and y given.
            match f.0.iter_mut().find(|(n, _)| n == "illuminant") {
                Some((_, value)) => *value = Value::Int(7),
                None => bail!("color calibration has no illuminant"),
            }
            let params =
                layouts().encode_params_onto("channelmixerrgb", 3, Some(&cc.params), &f)?;
            items.push(entry(Some(cc), "channelmixerrgb", 3, params));
        }
        let darken = v[HIGHLIGHTS.start];
        if (darken as f32) != 0.0 {
            ensure!(
                !self.second_exposure && self.agx.blend_version == 14,
                "the edit cannot take a masked exposure instance"
            );
            let params = layouts().encode_params("exposure", 7, &exposure_instance(darken))?;
            items.push(HistoryItem {
                multi_priority: 1,
                multi_name: "dtpilot highlights".to_owned(),
                multi_name_hand_edited: true,
                blend_params: highlight_mask(&self.agx.blend_params, v[HIGHLIGHTS.start + 1])?,
                ..entry(None, "exposure", 7, params)
            });
        }
        if moved(0..2) || (cast.black as f32) != 0.0 || (cast.faded as f32) != 0.0 {
            let mut f = self.agx.decode()?;
            set(&mut f, "look_brightness", v[0])?;
            set(&mut f, "curve_contrast_around_pivot", v[1])?;
            if (cast.black as f32) != 0.0 {
                // The pivot stays at its own EV, as darktable's black picker keeps it.
                let black = f.number("range_black_relative_ev")?;
                let white = f.number("range_white_relative_ev")?;
                let pivot = black + f.number("curve_pivot_x")? * (white - black);
                let new = black + cast.black;
                set(&mut f, "range_black_relative_ev", new)?;
                set(&mut f, "curve_pivot_x", (pivot - new) / (white - new))?;
            }
            if (cast.faded as f32) != 0.0 {
                let own = f.number("curve_target_display_black_ratio")?;
                let new = own + cast.faded;
                // darktable's own range.
                ensure!(
                    (0.0..=0.15).contains(&new),
                    "AgX cannot fade its black to {new}"
                );
                set(&mut f, "curve_target_display_black_ratio", new)?;
            }
            let params = layouts().encode_params_onto("agx", 7, Some(&self.agx.params), &f)?;
            items.push(entry(Some(&self.agx), "agx", 7, params));
        }
        if moved(2..7) {
            let cb = self.colorbalancergb.as_ref();
            let mut f = match cb {
                Some(cb) => cb.decode()?,
                None => colorbalancergb_defaults(),
            };
            set(&mut f, "chroma_global", v[2])?;
            let (sc, sh) = chroma_hue(v[3], v[4]);
            set(&mut f, "shadows_C", sc)?;
            set(&mut f, "shadows_H", sh)?;
            let (hc, hh) = chroma_hue(v[5], v[6]);
            set(&mut f, "highlights_C", hc)?;
            set(&mut f, "highlights_H", hh)?;
            let params = layouts().encode_params_onto(
                "colorbalancergb",
                5,
                cb.map(|c| c.params.as_slice()),
                &f,
            )?;
            items.push(entry(cb, "colorbalancergb", 5, params));
        }
        let hue_moved = cast.hues.iter().any(|h| (*h as f32) != 0.0);
        if moved(COLOR_EQUALIZER) || hue_moved {
            let ce = self.colorequal.as_ref();
            let mut f = match ce {
                Some(ce) => ce.decode()?,
                None => colorequal_defaults(),
            };
            for (node, s) in HUE_NODES.iter().zip(&v[COLOR_EQUALIZER]) {
                set(&mut f, &format!("sat_{node}"), *s)?;
            }
            for (node, shift) in COOL_NODES.iter().zip(cast.hues) {
                let name = format!("hue_{node}");
                let own = f.number(&name)?;
                set(&mut f, &name, own + shift)?;
            }
            let params = layouts().encode_params_onto(
                "colorequal",
                4,
                ce.map(|c| c.params.as_slice()),
                &f,
            )?;
            items.push(entry(ce, "colorequal", 4, params));
        }
        for (i, item) in items.iter_mut().enumerate() {
            item.num = i as u32;
        }
        Ok(items)
    }
}

/// The bounds look matching searches in: the knobs' ranges, widened to hold the edit's own value.
pub fn bounds_around(start: &Settings) -> Vec<(f64, f64)> {
    KNOBS
        .iter()
        .zip(&start.values)
        .map(|(k, v)| (k.min.min(*v), k.max.max(*v)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Option<LookBase> {
        let path = pe_testkit::reference_file("edited-examples/photo-23.ARW.xmp")?;
        let sidecar = pe_darktable::Sidecar::load(&path).unwrap();
        Some(LookBase::of(&sidecar.modules()).unwrap())
    }

    #[test]
    fn the_edit_as_it_is_writes_nothing() {
        let Some(base) = base() else { return };
        let start = base.start().unwrap();
        assert!(base.entries(&start).unwrap().is_empty());
        let agx = base.agx.decode().unwrap();
        assert_eq!(
            start.values[1],
            agx.number("curve_contrast_around_pivot").unwrap()
        );
        // The bounds hold the edit's own values.
        for ((lo, hi), v) in bounds_around(&start).iter().zip(&start.values) {
            assert!(lo <= v && v <= hi);
        }
    }

    #[test]
    fn a_moved_knob_changes_only_its_module_and_keeps_the_rest_of_the_edit() {
        let Some(base) = base() else { return };
        let start = base.start().unwrap();
        let mut values = start.values.clone();
        values[2] += 0.1;
        values[COLOR_EQUALIZER.start + 1] = 0.8;
        let items = base.entries(&Settings { values }).unwrap();
        let ops: Vec<&str> = items.iter().map(|i| i.operation.as_str()).collect();
        assert_eq!(ops, ["colorbalancergb", "colorequal"]);
        assert_eq!(items[1].num, 1);
        let c = items[0].decode().unwrap();
        let before = base.colorbalancergb.as_ref().map(|c| c.decode().unwrap());
        let chroma = before
            .as_ref()
            .map_or(0.0, |b| b.number("chroma_global").unwrap());
        assert!((c.number("chroma_global").unwrap() - (chroma + 0.1)).abs() < 1e-6);
        if let Some(b) = &before {
            // Everything the knobs do not set is the edit's.
            for name in ["saturation_global", "vibrance", "contrast", "midtones_C"] {
                assert_eq!(c.number(name).unwrap(), b.number(name).unwrap(), "{name}");
            }
            assert_eq!(
                items[0].blend_params,
                base.colorbalancergb.as_ref().unwrap().blend_params
            );
        }
        let e = items[1].decode().unwrap();
        assert!((e.number("sat_orange").unwrap() - 0.8).abs() < 1e-6);
        // The tints round-trip through chroma and hue.
        let mut values = start.values.clone();
        values[3] = 0.02;
        values[4] = -0.05;
        let items = base.entries(&Settings { values }).unwrap();
        let with = LookBase {
            colorbalancergb: Some(items[0].clone()),
            ..base.clone()
        };
        let back = with.start().unwrap();
        assert!((back.values[3] - 0.02).abs() < 1e-5 && (back.values[4] + 0.05).abs() < 1e-5);
    }

    #[test]
    fn a_cast_and_darker_lights_add_their_modules_and_keep_the_rest() {
        let Some(base) = base() else { return };
        let start = base.start().unwrap();
        assert!(
            base.entries_with(&start, &Cast::default())
                .unwrap()
                .is_empty()
        );
        let mut values = start.values.clone();
        values[HIGHLIGHTS.start] = -2.0;
        let cast = Cast {
            white_balance: [0.01, -0.02],
            hues: [0.0, -20.0, 0.0],
            ..Cast::default()
        };
        let base = LookBase {
            second_exposure: false,
            ..base
        };
        let items = base
            .entries_with(
                &Settings {
                    values: values.clone(),
                },
                &cast,
            )
            .unwrap();
        let ops: Vec<_> = items
            .iter()
            .map(|i| (i.operation.as_str(), i.multi_priority))
            .collect();
        assert_eq!(
            ops,
            [("channelmixerrgb", 0), ("exposure", 1), ("colorequal", 0)]
        );
        let (own, new) = (
            base.calibration.as_ref().unwrap().decode().unwrap(),
            items[0].decode().unwrap(),
        );
        assert!((new.number("x").unwrap() - own.number("x").unwrap() - 0.01).abs() < 1e-6);
        assert!((new.number("y").unwrap() - own.number("y").unwrap() + 0.02).abs() < 1e-6);
        assert_eq!(new.numbers("red").unwrap(), own.numbers("red").unwrap());
        assert_eq!(items[1].decode().unwrap().number("exposure").unwrap(), -2.0);
        assert!(items[1].blending().unwrap().parametric_mask);
        assert_eq!(
            items[2].decode().unwrap().number("hue_blue").unwrap(),
            -20.0
        );
        // An edit with its own second exposure keeps it.
        let taken = LookBase {
            second_exposure: true,
            ..base
        };
        assert!(taken.entries_with(&Settings { values }, &cast).is_err());
    }

    #[test]
    fn a_deeper_black_point_keeps_the_pivot_at_its_ev() {
        let Some(base) = base() else { return };
        let cast = Cast {
            black: -5.0,
            ..Cast::default()
        };
        let items = base.entries_with(&base.start().unwrap(), &cast).unwrap();
        assert_eq!(items.len(), 1);
        let read = |item: &HistoryItem| {
            let f = item.decode().unwrap();
            let n = |name: &str| f.number(name).unwrap();
            let (black, white) = (n("range_black_relative_ev"), n("range_white_relative_ev"));
            (black, white, black + n("curve_pivot_x") * (white - black))
        };
        let (own, new) = (read(&base.agx), read(&items[0]));
        assert!((new.0 - own.0 + 5.0).abs() < 1e-5);
        assert_eq!(new.1, own.1);
        assert!((new.2 - own.2).abs() < 1e-5);
    }

    #[test]
    fn faded_blacks_change_only_agxs_target_black() {
        let Some(base) = base() else { return };
        let cast = Cast {
            faded: 0.01,
            ..Cast::default()
        };
        let items = base.entries_with(&base.start().unwrap(), &cast).unwrap();
        assert_eq!(items.len(), 1);
        let (own, new) = (base.agx.decode().unwrap(), items[0].decode().unwrap());
        for ((name, a), (_, b)) in own.0.iter().zip(&new.0) {
            assert_eq!(a != b, name == "curve_target_display_black_ratio", "{name}");
        }
        let too_much = Cast { faded: 0.5, ..cast };
        assert!(
            base.entries_with(&base.start().unwrap(), &too_much)
                .is_err()
        );
    }

    #[test]
    fn look_matching_refuses_the_other_knobs() {
        let Some(base) = base() else { return };
        let mut values = base.start().unwrap().values;
        values[VIGNETTE.start] = -0.5;
        assert!(base.entries(&Settings { values }).is_err());
    }
}
