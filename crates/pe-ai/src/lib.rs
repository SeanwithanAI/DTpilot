//! Optional AI help behind a provider interface: one question with pictures, one JSON answer.
//!
//! Nothing here runs unless asked for. Only [`preview::Preview`]s (downscaled, metadata-free
//! JPEGs) are ever sent. The network clients are behind the `http` feature; without it only
//! the [`provider::MockProvider`] exists. dtpilot will use this for scene classification and
//! preview review (ROADMAP.md, Phase 4); every answer is checked by measurement before use.

#[cfg(feature = "http")]
pub mod claude_code;
#[cfg(feature = "http")]
pub mod http;
pub mod preview;
pub mod provider;

pub use preview::Preview;
pub use provider::{MockProvider, Picture, Provider, Reply, Request};
