//! The owner's taste, learned read-only from past darktable sidecars.
//!
//! - [`agx`]: AgX's range (black and white points, pivot), read from and written to entries.
//! - [`past`]: what one past edit did (exposure, white balance, AgX range, styles, modules used).
//! - [`taste`]: statistics over many past edits against each photo's measurements.
//! - [`usual`]: a module's usual settings (color balance rgb, tone equalizer).
//! - [`toneequal`]: darktable's tone equalizer mask pickers, checked against the owner's values.

pub mod agx;
pub mod changes;
pub mod nearest;
pub mod past;
pub mod taste;
pub mod toneequal;
pub mod usual;
pub mod whitebalance;

pub use agx::AgxRange;
pub use nearest::NearPhoto;
pub use past::{DTPILOT_TAG, LOOK_TAG, PastEdit};
pub use taste::{
    AgxEnd, AgxTaste, ExposureTaste, Features, MIDDLE_GREY, PhotoRecord, Sample, StyleTaste, Taste,
};
pub use toneequal::{MaskSetting, MaskTaste, auto_mask};
pub use usual::{USUAL_MODULES, UsualField, UsualModule};
