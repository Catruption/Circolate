//! Command-line handlers and interactive entry points.
//!
//! Reusable application services live in sibling modules; this package
//! owns argument handling and command-specific orchestration.

pub mod bpm;
pub mod check;
pub mod dump;
pub mod export;
pub mod inspect;
pub mod measure;
pub mod pick;
pub mod play;
pub mod synth;
pub mod test;
