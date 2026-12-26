//! Per-photo decisions and the darktable sidecar that carries them.
//!
//! - [`decide`]: exposure (the owner's learned push, with highlight and shadow guards), white
//!   balance (darktable's detection kept), best-fit style (only when confident), confidence and
//!   flags.
//! - [`styles`]: the styles available to apply, found by their name inside `.dtstyle` files.
//! - [`sidecar`]: darktable's import sidecar for the photo plus the decided entries.
//! - [`outcome`]: one photo's result as written to `decisions.json`.
//! - [`looks`]: the look reference for a photo's scene, from the AI's labels and the rules.
//! - [`review`]: the AI's review of the result, for the report only.
//! - [`scene`]: the AI's scene classification (Phase 4), from a preview only.

pub mod decide;
pub mod feeling;
pub mod harmony;
pub mod looks;
pub mod outcome;
pub mod review;
pub mod scene;
pub mod sidecar;
pub mod styles;

pub use decide::{AgxDecision, Decision, ModuleDecision, StyleCheck, decide, style_check};
pub use harmony::HarmonyUse;
pub use looks::{LookPick, LookReference, PickedBy, Scene, pick_look};
pub use outcome::{LookMatch, Outcome, Previews, Run};
pub use sidecar::build_sidecar;
pub use styles::StyleLibrary;
