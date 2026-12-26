//! One photo's outcome of an autopilot run, as written to `decisions.json` and read by the report.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use pe_taste::AgxRange;

use crate::decide::Decision;
use crate::harmony::HarmonyUse;
use crate::looks::LookPick;
use crate::review::Review;

/// darktable-cli's previews of a photo, relative to the output folder.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Previews {
    /// darktable's import sidecar: the photo as darktable shows it when first imported.
    pub before: PathBuf,
    /// dtpilot's sidecar.
    pub after: PathBuf,
}

/// A whole autopilot run, as written to `decisions.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Run {
    /// The input folder, absolute and resolved.
    pub folder: PathBuf,
    /// When the run happened (ISO 8601, UTC).
    pub generated: String,
    pub photos: Vec<Outcome>,
}

/// One photo's outcome.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Outcome {
    /// The RAW, relative to the input folder.
    pub raw: PathBuf,
    /// The RAW's SHA-256 when it was analysed, so `dtpilot apply` can tell it is the same photo.
    pub sha256: String,
    /// The sidecar written, relative to the output folder; `None` when skipped.
    pub sidecar: Option<PathBuf>,
    pub decision: Decision,
    /// Style modules applied and camera-specific ones left out.
    pub style_modules: Vec<String>,
    pub style_skipped_modules: Vec<String>,
    /// AgX's range as written; `None` when AgX was not changed.
    #[serde(default)]
    pub agx: Option<AgxRange>,
    /// Modules added with the owner's usual settings.
    #[serde(default)]
    pub modules: Vec<String>,
    /// Color calibration's illuminant temperature after the owner's white-balance shift, in K.
    #[serde(default)]
    pub white_balance_k: Option<f64>,
    /// darktable's auto color harmony; `None` with a look, or when a style brought its own.
    #[serde(default)]
    pub harmony: Option<HarmonyUse>,
    /// With `--look`: how the photo was matched to the look reference.
    #[serde(default)]
    pub look: Option<LookMatch>,
    /// With `--looks`: the reference picked for the photo's scene, or why none was.
    #[serde(default)]
    pub look_pick: Option<LookPick>,
    /// With `--review`: what the AI finds wrong with the result.
    #[serde(default)]
    pub review: Option<Review>,
    /// `None` when skipped.
    pub previews: Option<Previews>,
}

/// Look matching on one photo (Phase 3, `autopilot --look`): distances in look units (tone and
/// color only), lower is closer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LookMatch {
    /// The look reference, as given.
    pub reference: PathBuf,
    /// How far toward the reference's look the photo was moved (0 to 1).
    pub strength: f64,
    /// Distance to the reference of dtpilot's edit, and of the edit with the look settings.
    pub before: f64,
    pub after: f64,
    /// Distance of the look-matched edit to its target (the look `strength` of the way).
    pub to_target: f64,
    /// The settings that moved, in words ("AgX contrast 2.10 → 2.45").
    pub changes: Vec<String>,
    /// Renders the search spent.
    pub renders: usize,
}

impl Outcome {
    /// Whether nothing was written for this photo (for example an Apple ProRAW file).
    pub fn skipped(&self) -> bool {
        self.sidecar.is_none()
    }
}
