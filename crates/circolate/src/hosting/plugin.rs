//! One host type for every plugin format Circolate loads.
//!
//! `.clap` files load through the CLAP host; every other bundle loads
//! through the VST3 shim.  The rest of the engine only sees this type,
//! so instruments, insert chains, shims and master effects all accept
//! both formats with no extra code.

use anyhow::{anyhow, Result};
use std::path::Path;

use crate::hosting::clap::ClapHost;
use crate::hosting::vst::ffi::VstHost;

pub fn is_clap_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("clap"))
}

pub enum PluginHost {
    Vst3(VstHost),
    Clap(ClapHost),
}

impl PluginHost {
    /// Load a plugin by path.
    ///
    /// For a `.clap` library, `plugin_name` selects one plugin inside
    /// it (id or display name).  `None` picks the first audio effect, or
    /// the first plugin when the library has no effect.  VST3 ignores
    /// the name.
    pub fn load(path: &Path, plugin_name: Option<&str>, state: &[u8], sr: u32) -> Result<Self> {
        if is_clap_path(path) {
            let id = crate::deps::plugins::PluginTable::get().clap_plugin_id(path, plugin_name);
            let selector = id.as_deref().or(plugin_name);
            ClapHost::load(path, selector, state, sr).map(PluginHost::Clap)
        } else {
            let path_str = path
                .to_str()
                .ok_or_else(|| anyhow!("non-UTF8 plugin path"))?;
            VstHost::load(path_str, state, sr).map(PluginHost::Vst3)
        }
    }

    pub fn note_on_at(&mut self, note: u8, vel: u8, sample_offset: i32) {
        match self {
            PluginHost::Vst3(h) => h.note_on_at(note, vel, sample_offset),
            PluginHost::Clap(h) => h.note_on_at(note, vel, sample_offset),
        }
    }

    pub fn note_off_at(&mut self, note: u8, sample_offset: i32) {
        match self {
            PluginHost::Vst3(h) => h.note_off_at(note, sample_offset),
            PluginHost::Clap(h) => h.note_off_at(note, sample_offset),
        }
    }

    pub fn note_on(&mut self, note: u8, vel: u8) {
        self.note_on_at(note, vel, 0);
    }

    pub fn note_off(&mut self, note: u8) {
        self.note_off_at(note, 0);
    }

    pub fn process(&mut self, l: &mut [f32], r: &mut [f32]) {
        match self {
            PluginHost::Vst3(h) => h.process(l, r),
            PluginHost::Clap(h) => h.process(l, r),
        }
    }

    pub fn process_inplace(&mut self, l: &mut [f32], r: &mut [f32]) {
        match self {
            PluginHost::Vst3(h) => h.process_inplace(l, r),
            PluginHost::Clap(h) => h.process_inplace(l, r),
        }
    }

    pub fn set_param_by_index(&mut self, index: u32, normalized: f64) -> bool {
        match self {
            PluginHost::Vst3(h) => h.set_param_by_index(index, normalized),
            PluginHost::Clap(h) => h.set_param_by_index(index, normalized),
        }
    }

    pub fn dump_params(&mut self) -> i32 {
        match self {
            PluginHost::Vst3(h) => h.dump_params(),
            PluginHost::Clap(h) => h.dump_params(),
        }
    }
}
