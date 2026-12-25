//! Insert effect chains: one ordered effect chain per mixer insert.
//!
//! Two-phase loading:
//!
//! * **Metadata** — `load_chain_metadata` reads `inserts/*.instrument`
//!   and `inserts/routing.json` via `AssetSource`, producing
//!   `ProjectInsertChain` records attached to `Project`.  No plugins
//!   are opened, so this works for `.tsz` archives and directory
//!   sources alike, and it makes chain info available to the views.
//! * **Audio** — `install_chains` walks `Project.chains`, prefers a
//!   Circolate-native `.synth` role effect by name, and otherwise opens
//!   a VST3 host by name via `PluginTable`.  Both slot kinds use the
//!   same `ShimEffect::process_inplace` path as Halotext shims.
//!
//! ## Plugin resolution
//!
//! **By name only.**  The `Plugin:` field is the canonical identifier;
//! `Path:` is ignored — stale, doxxing, and nothing depends on it.
//! `CIRCOLATE_VST_SHIMS=1` opts back into VST3 hosts where a `.synth`
//! role effect exists.
//!
//! ## State blobs
//!
//! Native `.synth` role effects and fallback VST substitutes do NOT
//! understand the original FL plugin's state blob.  Only exact VST
//! matches receive `state_bytes`; substitutes get empty state.

use std::collections::BTreeMap;
use std::path::Path;

use serde::Deserialize;

use crate::asset::AssetSource;
use crate::deps::plugins::PluginTable;
use crate::hosting::vst::ffi::VstHost;

use super::engine::{Engine, ShimEffect, VST_BLOCK};
use super::Project;

// ── metadata (portable, no plugin loading) ────────────────────────────

pub struct ProjectInsertSlot {
    pub name: String,
    pub replaces: Option<String>,
    pub gain: f32,
    pub is_fallback: bool,
    /// Populated during metadata load.  Empty for fallbacks and for
    /// slots whose sidecar had no `State:` field.
    pub state_bytes: Vec<u8>,
}

pub struct ProjectInsertChain {
    pub insert: u8,
    pub slots: Vec<ProjectInsertSlot>,
    pub volume: f32,
}

struct Sidecar {
    kind: String,
    plugin: String,
    replaces: Option<String>,
    state: Option<String>,
    gain: f32,
    volume: f32,
    unresolved: bool,
    is_fallback: bool,
}

fn parse_sidecar_text(text: &str) -> Sidecar {
    let mut s = Sidecar {
        kind: String::new(),
        plugin: String::new(),
        replaces: None,
        state: None,
        gain: 1.0,
        volume: 1.0,
        unresolved: false,
        is_fallback: false,
    };
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with("Instrument ") || line == "{" || line == "}" {
            continue;
        }
        let Some((k, v)) = line.split_once(':') else { continue };
        let v = v.trim().trim_end_matches(';').trim().trim_matches('\'').to_string();
        match k.trim() {
            "Kind" => s.kind = v,
            "Plugin" => s.plugin = v,
            "Replaces" => s.replaces = Some(v),
            "State" => s.state = Some(v),
            "Gain" => s.gain = v.parse().unwrap_or(1.0),
            "Volume" => s.volume = v.parse().unwrap_or(1.0),
            "Unresolved" => s.unresolved = v.eq_ignore_ascii_case("true"),
            "Fallback" => s.is_fallback = v.eq_ignore_ascii_case("true"),
            _ => {}
        }
    }
    s
}

fn parse_slot_filename(stem: &str) -> Option<(u8, u32)> {
    let rest = stem.strip_prefix("insert")?;
    let (nn, rest) = rest.split_once('_')?;
    let insert: u8 = nn.parse().ok()?;
    let rest = rest.strip_prefix("slot")?;
    let (mm, _) = rest.split_once('_')?;
    let slot: u32 = mm.parse().ok()?;
    Some((insert, slot))
}

#[derive(Deserialize, Default)]
struct RoutingFile {
    #[serde(default)]
    channel_to_insert: BTreeMap<String, u8>,
}

/// Read `inserts/*.instrument` and `inserts/routing.json` via
/// `AssetSource`.  No plugins are opened.  Missing `inserts/` returns
/// empty maps.
pub fn load_chain_metadata(
    source: &dyn AssetSource,
) -> (
    BTreeMap<u8, ProjectInsertChain>,
    BTreeMap<u16, u8>,
) {
    let mut chains: BTreeMap<u8, ProjectInsertChain> = BTreeMap::new();
    let mut routing: BTreeMap<u16, u8> = BTreeMap::new();

    let mut files = source.list("inserts", Some("instrument"));
    files.sort();

    for rel in files {
        let Some(stem) = Path::new(&rel).file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let Some((insert_idx, _slot_idx)) = parse_slot_filename(stem) else {
            continue;
        };
        let Ok(Some(text)) = source.read_text(&rel) else { continue };
        let side = parse_sidecar_text(&text);

        if side.unresolved || side.kind != "vst3" || side.plugin.is_empty() {
            continue;
        }

        // Only exact matches receive the original state blob.
        // Fallbacks load with empty state so the substitute plugin
        // doesn't try to parse foreign parameter bytes.
        let state_bytes = if side.is_fallback {
            Vec::new()
        } else {
            side.state
            .as_deref()
            .and_then(|r| source.read_bytes(r).ok().flatten())
            .unwrap_or_default()
        };

        chains
        .entry(insert_idx)
        .or_insert_with(|| ProjectInsertChain {
            insert: insert_idx,
            slots: Vec::new(),
                        volume: side.volume,
        })
        .slots
        .push(ProjectInsertSlot {
            name: side.plugin,
            replaces: side.replaces,
            gain: side.gain,
            is_fallback: side.is_fallback,
            state_bytes,
        });
    }

    if let Ok(Some(text)) = source.read_text("inserts/routing.json") {
        if let Ok(rf) = serde_json::from_str::<RoutingFile>(&text) {
            for (k, v) in rf.channel_to_insert {
                if let Ok(iid) = k.parse::<u16>() {
                    routing.insert(iid, v);
                }
            }
        }
    }

    (chains, routing)
}

// ── audio installation (opens VST hosts) ─────────────────────────────

/// Peak level (≈ -90 dBFS) below which a chain's input and output count
/// as silent for idle-gating purposes.
const IDLE_THRESHOLD: f32 = 3.0e-5;

/// How long a chain must stay silent (input AND output) before its plugins
/// stop being run.  Long enough to outlast reverb tails and tempo-synced
/// delay echoes; raise it if you use delays with more than 8 s of gap.
const IDLE_HOLD_SECS: f64 = 8.0;

pub struct InsertSlot {
    pub name: String,
    pub gain: f32,
    pub(crate) effect: ShimEffect,
}

pub struct InsertChain {
    pub insert: u8,
    pub slots: Vec<InsertSlot>,
    pub volume: f32,
    /// The chain's own in/out buffer.  Instruments mix into it, then
    /// `process_scratch` runs the plugins over it in place.  Owning it here
    /// lets chains be processed in parallel without aliasing.
    pub buf_l: Vec<f32>,
    pub buf_r: Vec<f32>,
    idle_blocks: u32,
    idle_hold_blocks: u32,
}

#[inline]
fn peak(l: &[f32], r: &[f32]) -> f32 {
    let mut m = 0.0f32;
    for &s in l {
        m = m.max(s.abs());
    }
    for &s in r {
        m = m.max(s.abs());
    }
    m
}

impl InsertChain {
    pub fn new(insert: u8, slots: Vec<InsertSlot>, volume: f32, sample_rate: u32) -> Self {
        let hold = (IDLE_HOLD_SECS * sample_rate.max(1) as f64 / VST_BLOCK as f64) as u32;
        InsertChain {
            insert,
            slots,
            volume,
            buf_l: vec![0.0; VST_BLOCK as usize],
            buf_r: vec![0.0; VST_BLOCK as usize],
            idle_blocks: 0,
            idle_hold_blocks: hold.max(1),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// Process caller-supplied buffers in place (offline / legacy path).
    pub fn process(&mut self, l: &mut [f32], r: &mut [f32]) {
        let n = l.len().min(r.len());
        for slot in &mut self.slots {
            slot.effect.process_inplace(&mut l[..n], &mut r[..n]);
            if (slot.gain - 1.0).abs() > 1e-4 {
                for i in 0..n {
                    l[i] *= slot.gain;
                    r[i] *= slot.gain;
                }
            }
        }
        if (self.volume - 1.0).abs() > 1e-4 {
            for i in 0..n {
                l[i] *= self.volume;
                r[i] *= self.volume;
            }
        }
    }

    /// Process the chain's own buffers in place for the first `n` frames.
    /// Skips the plugins entirely once input and output have been silent
    /// for `IDLE_HOLD_SECS`; any input wakes the chain immediately.
    pub fn process_scratch(&mut self, n: usize) {
        let n = n.min(self.buf_l.len()).min(self.buf_r.len());
        let in_peak = peak(&self.buf_l[..n], &self.buf_r[..n]);

        if in_peak > IDLE_THRESHOLD {
            self.idle_blocks = 0;
        } else if self.idle_blocks >= self.idle_hold_blocks {
            self.buf_l[..n].fill(0.0);
            self.buf_r[..n].fill(0.0);
            return;
        }

        let l = &mut self.buf_l[..n];
        let r = &mut self.buf_r[..n];
        for slot in &mut self.slots {
            slot.effect.process_inplace(&mut *l, &mut *r);
            if (slot.gain - 1.0).abs() > 1e-4 {
                for i in 0..n {
                    l[i] *= slot.gain;
                    r[i] *= slot.gain;
                }
            }
        }
        if (self.volume - 1.0).abs() > 1e-4 {
            for i in 0..n {
                l[i] *= self.volume;
                r[i] *= self.volume;
            }
        }

        let out_peak = peak(l, r);
        if in_peak <= IDLE_THRESHOLD && out_peak <= IDLE_THRESHOLD {
            self.idle_blocks = self.idle_blocks.saturating_add(1);
        } else {
            self.idle_blocks = 0;
        }
    }

    pub fn slot_count(&self) -> usize {
        self.slots.len()
    }
}

/// Walk `project.chains`, resolve each slot to a native `.synth` role effect
/// or a VST3 host, and register the resulting `InsertChain` on the engine.
/// Also installs channel→insert routing from `project.channel_to_insert`.
pub(crate) fn install_chains(engine: &mut Engine, project: &Project, sample_rate: u32) {
    if project.chains.is_empty() {
        return;
    }
    let index = PluginTable::get();

    for (&insert_idx, chain) in &project.chains {
        let mut slots: Vec<InsertSlot> = Vec::new();

        for slot in &chain.slots {
            // One effect vocabulary for Halotext shims and mixer inserts.
            // The original FL plugin reference stays intact in metadata;
            // native role effects never receive foreign state blobs.
            if let Some(def) = crate::synth::native_role_def(&slot.name) {
                let dsp = crate::synth::SynthChain::new(def, sample_rate as f32);
                crate::log_event!(
                    "player.install.insert_native",
                    insert: format!("{:02}", insert_idx),
                    role: def.name.clone(),
                    target: slot.name.clone(),
                );
                slots.push(InsertSlot {
                    name: slot.name.clone(),
                    gain: slot.gain,
                    effect: ShimEffect::Native(dsp),
                });
                continue;
            }

            let Some(plugin_path) = index.find_vst3(&slot.name).cloned() else {
                eprintln!(
                    "  insert {:02}: plugin '{}' not installed, skipping",
                    insert_idx, slot.name
                );
                continue;
            };
            let state = if slot.is_fallback {
                &[][..]
            } else {
                &slot.state_bytes[..]
            };
            match VstHost::load(plugin_path.to_str().unwrap_or(""), state, sample_rate) {
                Ok(host) => slots.push(InsertSlot {
                    name: slot.name.clone(),
                    gain: slot.gain,
                    effect: ShimEffect::Vst(host),
                }),
                Err(e) => eprintln!(
                    "  insert {:02}: failed to load '{}': {:#}",
                    insert_idx, slot.name, e
                ),
            }
        }

        if !slots.is_empty() {
            engine.install_insert_chain(
                insert_idx,
                InsertChain::new(insert_idx, slots, chain.volume, sample_rate),
            );
        }
    }

    for (&iid, &insert) in &project.channel_to_insert {
        engine.set_channel_insert(iid, insert);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mixer::state::MixerState;
    use std::sync::Arc;

    #[test]
    fn install_chains_uses_native_effect_and_ignores_foreign_state() {
        let mut project = Project::empty(48_000);
        project.chains.insert(3, ProjectInsertChain {
            insert: 3,
            slots: vec![ProjectInsertSlot {
                name: "Flipnote_Speaker".into(),
                replaces: Some("Flipnote Speaker".into()),
                gain: 1.0,
                is_fallback: true,
                state_bytes: vec![1, 2, 3],
            }],
            volume: 1.0,
        });
        project.channel_to_insert.insert(7, 3);

        let mut engine = Engine::new(&project, Arc::new(MixerState::default()));
        install_chains(&mut engine, &project, 48_000);
        assert_eq!(engine.channel_to_insert.get(&7), Some(&3));

        let chain = engine.insert_chains.get_mut(&3).expect("insert chain installed");
        assert_eq!(chain.slot_count(), 1);
        assert!(matches!(chain.slots[0].effect, ShimEffect::Native(_)));

        let signal: Vec<f32> = (0..VST_BLOCK as usize)
            .map(|i| (i as f32 * 0.07).sin() * 0.25)
            .collect();
        let (mut l, mut r) = (signal.clone(), signal);
        chain.process(&mut l, &mut r);
        assert!(l.iter().all(|s| s.is_finite()));
        assert!(r.iter().all(|s| s.is_finite()));
        assert!(l.iter().any(|s| *s != 0.0));
    }
}
