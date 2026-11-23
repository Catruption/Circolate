//! Player: project loading, streaming, transport, offline render.

pub mod cache;
pub mod engine;
pub mod envelope;
pub mod lines;
pub mod loader;
pub mod notes;
pub mod project;
pub mod runtime;
pub mod render;
pub mod scope;
pub mod template;
pub mod transport;
pub mod types;
pub mod inserts;
pub mod analysis;
pub mod analysis_mir;
pub mod theory;
pub mod motion;

pub(crate) use engine::perf;

pub(crate) use cache::Cache;
pub(crate) use engine::{Engine, Msg};
pub(crate) use loader::Loader;
pub(crate) use project::{load_project, Project};
pub(crate) use render::{render_offline, write_render};
pub(crate) use transport::Transport;
pub(crate) use types::Sample;

/// The canonical key for faders, mute/solo, iid registration and note
/// scheduling.  A halotext call name is a *part name*, not a mixer key;
/// every audio-side lookup must go through this function.
pub(crate) fn mixer_key(part: &crate::formats::halotext::model::HalotextPart) -> &str {
    &part.sample_path
}
