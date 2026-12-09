//! ASCII Reef for Windows.
//!
//! `core`, `cellbuffer`, `fish`, `anemone` and `scene` are a straight port of
//! the original macOS saver's Swift simulation (kept in parity/swift as the
//! reference) and have no Windows dependencies. `gpu` and `atlas` draw it
//! with Direct3D 11 and DirectWrite.

pub mod anemone;
pub mod cellbuffer;
pub mod core;
pub mod fish;
pub mod scene;
mod seabed;

#[cfg(windows)]
pub mod atlas;
#[cfg(windows)]
pub mod gpu;

pub use scene::ReefScene;

/// Version shown in the options window and the file properties.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
