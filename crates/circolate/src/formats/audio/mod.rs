//! Plain audio input: decode, tempo analysis, and Halotext export.
//!
//! MP3/OGG/WAV/FLAC files are first-class sources. Conversion produces a
//! playable Halotext bundle whose `ƒTempo` shims follow the detected tempo.

pub mod analyze;
pub mod convert;
pub mod decode;
