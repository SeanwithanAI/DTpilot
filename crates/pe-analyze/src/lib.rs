//! What a photo is and how it looks, for dtpilot's decisions.
//!
//! - [`analysis`]: both for one RAW, cached in the output folder's work area by checksum.
//! - [`exif`]: camera, lens and exposure data, read with exiv2 (print mode only).
//! - [`harmony`]: the color harmony darktable's own auto button would pick.
//! - [`measure`]: brightness, range, clipping, color cast and content cues on darktable's
//!   scene-linear render.
//! - [`scene`]: the rule-based scene classifier (the light, from EXIF).

pub mod analysis;
pub mod exif;
pub mod harmony;
pub mod measure;
pub mod scene;

pub use analysis::{Analysis, Support, analyze};
pub use exif::Exif;
pub use measure::{Measurements, measure};
pub use scene::{Lighting, lighting};
