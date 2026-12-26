//! darktable's auto color harmony for one photo: what its **auto** button would find, with a gentle
//! pull (the button itself leaves the pull strength at 0, which changes nothing).

use anyhow::{Context, Result};
use pe_analyze::harmony::Harmony;
use pe_darktable::write::{V50_ORDER, append_history, disable_modules};
use pe_darktable::xmpdoc::Document;
use pe_darktable::{Fields, HistoryItem, Sidecar, Value, layouts};
use serde::{Deserialize, Serialize};

/// How strongly colors are pulled toward the harmony: the owner's choice (2026-12-25).
pub const PULL_STRENGTH: f64 = 0.2;

/// The harmony a photo got, for the report.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HarmonyUse {
    /// darktable's name of the rule.
    pub rule: String,
    /// The anchor hue as darktable's slider shows it.
    pub anchor_degrees: f64,
    pub pull_strength: f64,
}

/// Whether the edit has color harmonizer on already.
pub fn sets_harmony(sidecar: &str) -> Result<bool> {
    Ok(Sidecar::parse(sidecar)?
        .modules()
        .iter()
        .any(|m| m.operation == "colorharmonizer" && m.enabled))
}

/// The sidecar with the harmony added at [`PULL_STRENGTH`].
pub fn add_harmony(sidecar: &str, harmony: &Harmony) -> Result<(String, HarmonyUse)> {
    let entry = harmony_entry(sidecar, harmony, PULL_STRENGTH)?;
    let mut document = Document::parse(sidecar).context("dtpilot's sidecar")?;
    append_history(&mut document, &[entry])?;
    let used = HarmonyUse {
        rule: harmony.rule_name().to_owned(),
        anchor_degrees: harmony.anchor_degrees().into(),
        pull_strength: PULL_STRENGTH,
    };
    Ok((document.to_xml(), used))
}

/// The sidecar with every module after color harmonizer off, except the ones that only write the
/// file: rendered scene-linear, it is what darktable's auto button measures.
pub fn before_harmony(sidecar: &str) -> Result<String> {
    let later: Vec<&str> = V50_ORDER
        .split(',')
        .step_by(2)
        .skip_while(|m| *m != "colorharmonizer")
        .filter(|m| !["finalscale", "colorout", "gamma"].contains(m))
        .collect();
    Ok(disable_modules(sidecar, &later)?.0)
}

/// Color harmonizer's history entry for a harmony, everything else at darktable's defaults.
fn harmony_entry(sidecar: &str, harmony: &Harmony, pull_strength: f64) -> Result<HistoryItem> {
    let modules = Sidecar::parse(sidecar)?.modules();
    let base = modules
        .iter()
        .find(|m| m.operation == "exposure" && m.multi_priority == 0)
        .context("the sidecar has no exposure module")?;
    let floats = |values: [f32; 4]| Value::List(values.map(Value::Float).to_vec());
    let fields = Fields(
        [
            ("rule", Value::Int(harmony.rule.into())),
            ("anchor_hue", Value::Float(harmony.anchor_hue)),
            ("pull_strength", Value::Float(pull_strength as f32)),
            ("neutral_protection", Value::Float(0.5)),
            ("pull_width", Value::Float(1.0)),
            ("custom_hue", floats([0.0, 0.25, 0.5, 0.75])),
            ("num_custom_nodes", Value::Int(4)),
            ("node_saturation", floats([1.0; 4])),
            ("smoothing", Value::Float(0.0)),
        ]
        .map(|(name, value)| (name.to_owned(), value))
        .to_vec(),
    );
    Ok(HistoryItem {
        num: 0,
        operation: "colorharmonizer".into(),
        enabled: true,
        version: 1,
        params: layouts().encode_params("colorharmonizer", 1, &fields)?,
        blend_version: base.blend_version,
        blend_params: base.blend_params.clone(),
        multi_priority: 0,
        multi_name: String::new(),
        multi_name_hand_edited: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const HARMONY: Harmony = Harmony {
        rule: 3,
        anchor_hue: 0.58,
        covered: 0.9,
    };

    #[test]
    fn the_harmony_is_added_once_and_left_out_of_its_own_measurement() {
        let Some(path) = pe_testkit::reference_file("edited-examples/photo-21.ARW.xmp") else {
            return;
        };
        let text = std::fs::read_to_string(path).unwrap();
        assert!(!sets_harmony(&text).unwrap(), "it is off in this edit");
        let (with, used) = add_harmony(&text, &HARMONY).unwrap();
        assert_eq!(used.rule, "complementary");
        assert!(sets_harmony(&with).unwrap());
        let modules = Sidecar::parse(&with).unwrap().modules();
        let fields = modules
            .iter()
            .find(|m| m.operation == "colorharmonizer")
            .unwrap()
            .decode()
            .unwrap();
        assert!((fields.number("anchor_hue").unwrap() - 0.58).abs() < 1e-6);
        assert!((fields.number("pull_strength").unwrap() - PULL_STRENGTH).abs() < 1e-6);

        let on = |text: &str| -> Vec<String> {
            let modules = Sidecar::parse(text).unwrap().modules();
            modules
                .into_iter()
                .filter(|m| m.enabled)
                .map(|m| m.operation)
                .collect()
        };
        let before = on(&before_harmony(&with).unwrap());
        assert!(before.contains(&"exposure".to_owned()));
        for later in ["colorharmonizer", "colorbalancergb", "agx"] {
            assert!(!before.contains(&later.to_owned()), "{later}: {before:?}");
        }
    }
}
