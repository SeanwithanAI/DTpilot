//! What the owner did in one past edit, read from its sidecar: the final state of the entries in
//! effect (up to the history end), not the steps on the way.

use std::path::Path;

use anyhow::{Context, Result};
use pe_darktable::xmpdoc::{Document, Item};
use pe_darktable::{HistoryItem, Sidecar};
use serde::{Deserialize, Serialize};

use crate::agx::AgxRange;

/// darktable's import modules: present in every edit, not a choice of the owner's.
const IMPORT_MODULES: [&str; 7] = [
    "rawprepare",
    "demosaic",
    "colorin",
    "colorout",
    "gamma",
    "temperature",
    "highlights",
];

/// Framing and repairs: a photo with nothing else was not graded, and says nothing about the
/// owner's taste (its exposure is darktable's default).
const NOT_GRADING: [&str; 9] = [
    "crop",
    "clipping",
    "ashift",
    "lens",
    "flip",
    "rotatepixels",
    "retouch",
    "spots",
    "hotpixels",
];

/// `channelmixerrgb`'s illuminant "as shot in camera" (`DT_ILLUMINANT_CAMERA`).
pub const ILLUMINANT_CAMERA: u32 = 10;

/// The global exposure of an edit: the first, unmasked instance of the exposure module.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Exposure {
    /// The slider value, in EV.
    pub exposure: f64,
    /// Whether the camera's exposure compensation is taken back out.
    pub compensate_exposure_bias: bool,
}

/// Tag added to every sidecar dtpilot writes, so its photos can be found in darktable and are not
/// mistaken for the owner's own edits.
pub const DTPILOT_TAG: &str = "dtpilot|autopilot";
/// The tag of a result of dtpilot with a look, or made for a feeling.
pub const LOOK_TAG: &str = "dtpilot|look";

/// The white balance chosen in color calibration (the scene-referred way).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Calibration {
    /// darktable's `dt_illuminant_t`: 10 as shot, 0 D50, 1 A, 2 D, 3 E, 4 F, 5 LED, 6 black body,
    /// 7 custom, 8/9 detected.
    pub illuminant: u32,
    /// The illuminant's chromaticity and correlated temperature, as darktable stored them.
    pub x: f64,
    pub y: f64,
    pub temperature: f64,
}

/// What one past edit did.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PastEdit {
    /// The sidecar's file name, e.g. `Mountain-Middle-1-5-26.ARW.xmp`.
    pub sidecar: String,
    /// Styles applied, from darktable's `darktable|style|NAME` tags.
    pub styles: Vec<String>,
    /// Modules the owner enabled beyond darktable's import modules and default presets.
    pub modules: Vec<String>,
    /// `None` if the global exposure module is off or missing.
    pub exposure: Option<Exposure>,
    /// `None` if color calibration is off or missing.
    pub calibration: Option<Calibration>,
    /// Color calibration as darktable set it on import (its first entry), to compare against.
    pub import_calibration: Option<Calibration>,
    /// Whether the owner graded the photo: went past darktable's automatic import history with
    /// more than framing and repairs.
    pub edited: bool,
    /// Whether dtpilot wrote it (it carries [`DTPILOT_TAG`]). Such a sidecar is the owner's edit
    /// only if they changed it afterwards, which only `dtpilot learn` can tell.
    #[serde(default)]
    pub by_dtpilot: bool,
    /// Whether that result had a look or a feeling ([`LOOK_TAG`]), which is not the owner's usual edit.
    #[serde(default)]
    pub look: bool,
    /// Only what the owner changed on dtpilot's edit ([`PastEdit::keep_changed`]): the rest is not
    /// their choice.
    #[serde(default)]
    pub partial: bool,
    /// AgX's range in effect (first instance, enabled); `None` without AgX.
    #[serde(default)]
    pub agx: Option<AgxRange>,
    /// AgX's range as darktable's import set it (its first entry).
    #[serde(default)]
    pub import_agx: Option<AgxRange>,
    /// The final entries of the modules whose usual settings are learned
    /// ([`crate::usual::USUAL_MODULES`]): enabled, first instance, not masked.
    #[serde(skip)]
    pub usual_entries: Vec<HistoryItem>,
}

impl PastEdit {
    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("cannot read {}", path.display()))?;
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        Self::parse(&name, &text).with_context(|| format!("in {}", path.display()))
    }

    /// The edit in a sidecar's text; `name` is the sidecar's file name.
    pub fn parse(name: &str, text: &str) -> Result<Self> {
        Self::from_parts(
            name.to_owned(),
            &Sidecar::parse(text)?,
            &Document::parse(text)?,
        )
    }

    fn from_parts(sidecar_name: String, sidecar: &Sidecar, document: &Document) -> Result<Self> {
        let state = sidecar.modules();
        let enabled = |op: &str| -> Option<&HistoryItem> {
            state
                .iter()
                .find(|m| m.operation == op && m.multi_priority == 0 && m.enabled)
        };
        let exposure = match enabled("exposure") {
            Some(item) if !item.blending()?.is_local() => {
                let fields = item.decode()?;
                Some(Exposure {
                    exposure: fields.number("exposure")?,
                    compensate_exposure_bias: fields.number("compensate_exposure_bias")? != 0.0,
                })
            }
            _ => None,
        };
        let calibration = enabled("channelmixerrgb").map(calibration_of).transpose()?;
        let import_calibration = sidecar
            .active()
            .iter()
            .find(|m| m.operation == "channelmixerrgb" && m.multi_priority == 0 && m.enabled)
            .map(calibration_of)
            .transpose()?;
        let mut modules: Vec<String> = Vec::new();
        for item in sidecar.active() {
            let builtin = item.multi_name.starts_with("_builtin_");
            if IMPORT_MODULES.contains(&item.operation.as_str()) && item.num < 11 || builtin {
                continue;
            }
            if !modules.contains(&item.operation) {
                modules.push(item.operation.clone());
            }
        }
        let agx = enabled("agx").map(AgxRange::of).transpose()?;
        let mut usual_entries = Vec::new();
        for op in crate::usual::USUAL_MODULES {
            if let Some(item) = enabled(op)
                && !item.blending()?.is_local()
            {
                usual_entries.push(item.clone());
            }
        }
        let import_agx = sidecar
            .active()
            .iter()
            .find(|m| m.operation == "agx" && m.multi_priority == 0 && m.enabled)
            .map(AgxRange::of)
            .transpose()?;
        let tags = tags(document);
        let by_dtpilot = tags.iter().any(|t| t == DTPILOT_TAG);
        let look = tags.iter().any(|t| t == LOOK_TAG);
        let styles = tags
            .into_iter()
            .filter_map(|t| t.strip_prefix("darktable|style|").map(str::to_owned))
            .collect();
        Ok(Self {
            sidecar: sidecar_name,
            styles,
            edited: graded(&modules),
            by_dtpilot,
            look,
            partial: false,
            modules,
            exposure,
            calibration,
            import_calibration,
            agx,
            import_agx,
            usual_entries,
        })
    }

    /// Keeps only the modules the owner changed after dtpilot, so that dtpilot does not learn its
    /// own settings from a photo they fine-tuned.
    pub fn keep_changed(&mut self, changes: &[crate::changes::Change]) {
        let changed = |op: &str| changes.iter().any(|c| c.operation == op && c.instance == 0);
        self.partial = true;
        if !changed("exposure") {
            self.exposure = None;
        }
        if !changed("channelmixerrgb") {
            self.calibration = None;
            self.import_calibration = None;
        }
        if !changed("agx") {
            self.agx = None;
            self.import_agx = None;
        }
        self.usual_entries.retain(|e| changed(&e.operation));
        self.modules
            .retain(|m| changes.iter().any(|c| c.operation == *m));
        self.edited = graded(&self.modules);
    }

    /// Which ends of AgX's range the owner changed from darktable's import values (black, white):
    /// with the auto-tune picker, or by hand.
    pub fn agx_changed(&self) -> (bool, bool) {
        match (&self.agx, &self.import_agx) {
            (Some(now), Some(then)) => (
                (now.black_ev - then.black_ev).abs() > 1e-3,
                (now.white_ev - then.white_ev).abs() > 1e-3,
            ),
            _ => (false, false),
        }
    }

    /// The exposure change the edit applies to the camera's capture, in EV: the slider minus the
    /// camera's exposure compensation when that is taken back out. 0 without an exposure module.
    pub fn applied_exposure(&self, camera_bias: f64) -> f64 {
        match &self.exposure {
            Some(e) if e.compensate_exposure_bias => e.exposure - camera_bias,
            Some(e) => e.exposure,
            None => 0.0,
        }
    }
}

fn graded(modules: &[String]) -> bool {
    modules.iter().any(|m| !NOT_GRADING.contains(&m.as_str()))
}

fn calibration_of(item: &HistoryItem) -> Result<Calibration> {
    let fields = item.decode()?;
    Ok(Calibration {
        illuminant: fields.number("illuminant")? as u32,
        x: fields.number("x")?,
        y: fields.number("y")?,
        temperature: fields.number("temperature")?,
    })
}

/// The hierarchical tags of a sidecar (`lr:hierarchicalSubject`).
fn tags(document: &Document) -> Vec<String> {
    document
        .array("lr:hierarchicalSubject")
        .map(|a| {
            a.items
                .iter()
                .filter_map(|i| match i {
                    Item::Text { text, .. } => Some(text.clone()),
                    Item::Struct(_) => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::changes::{Change, What};

    #[test]
    fn framing_and_repairs_are_not_grading() {
        let of = |m: &[&str]| graded(&m.iter().map(|m| m.to_string()).collect::<Vec<_>>());
        assert!(!of(&[]));
        assert!(!of(&["crop", "ashift", "retouch"]));
        assert!(of(&["crop", "exposure"]));
    }

    #[test]
    fn only_what_the_owner_changed_is_kept() {
        let Some(path) = pe_testkit::reference_file("edited-examples/photo-24.ARW.xmp") else {
            return;
        };
        let whole = PastEdit::load(&path).unwrap();
        assert!(whole.exposure.is_some() && whole.agx.is_some() && !whole.partial);
        let change = |op: &str, instance| Change {
            operation: op.into(),
            instance,
            what: What::Settings(vec![]),
        };
        let mut one = whole.clone();
        one.keep_changed(&[change("exposure", 0), change("agx", 1)]);
        assert_eq!(one.exposure, whole.exposure);
        assert!(one.agx.is_none() && one.calibration.is_none() && one.usual_entries.is_empty());
        assert!(one.partial && one.edited);
        let mut framed = whole;
        framed.keep_changed(&[change("crop", 0)]);
        assert!(!framed.edited && framed.exposure.is_none());
    }
}
