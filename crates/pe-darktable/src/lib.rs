//! darktable 5.6.2 interoperability: reading styles (`.dtstyle`) and edit sidecars (XMP),
//! decoding every module's parameters from layouts ported from darktable's source, and the
//! guarded `darktable-cli` runner that never touches the real darktable config.

pub mod dtstyle;
pub mod history;
pub mod layout;
pub mod runner;
pub mod write;
pub mod xmp;
pub mod xmpdoc;

pub use dtstyle::Style;
pub use history::{Blending, HistoryItem, final_state};
pub use layout::{Fields, Value, decode_blob, encode_blob, layouts};
pub use xmp::Sidecar;
