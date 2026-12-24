//! CLAP host for Circolate.
//!
//! Loads `.clap` libraries once per process, lists the plugins inside
//! them, and hosts one plugin instance: audio in/out, note events,
//! parameters and state.  It exposes the same methods as `VstHost`, so
//! `hosting::plugin::PluginHost` can pick either backend by file type.

use anyhow::{anyhow, Result};
use clap_sys::audio_buffer::clap_audio_buffer;
use clap_sys::entry::clap_plugin_entry;
use clap_sys::events::{
    clap_event_header, clap_event_note, clap_event_param_value, clap_input_events,
    clap_output_events, CLAP_CORE_EVENT_SPACE_ID, CLAP_EVENT_IS_LIVE, CLAP_EVENT_NOTE_OFF,
    CLAP_EVENT_NOTE_ON, CLAP_EVENT_PARAM_VALUE,
};
use clap_sys::ext::audio_ports::{clap_audio_port_info, clap_plugin_audio_ports, CLAP_AUDIO_PORT_IS_MAIN, CLAP_EXT_AUDIO_PORTS};
use clap_sys::ext::log::{clap_host_log, CLAP_EXT_LOG};
use clap_sys::ext::params::{clap_param_info, clap_plugin_params, CLAP_EXT_PARAMS};
use clap_sys::ext::state::{clap_plugin_state, CLAP_EXT_STATE};
use clap_sys::host::clap_host;
use clap_sys::plugin::{clap_plugin, clap_plugin_descriptor};
use clap_sys::plugin_factory::{clap_plugin_factory, CLAP_PLUGIN_FACTORY_ID};
use clap_sys::plugin_features::{CLAP_PLUGIN_FEATURE_INSTRUMENT, CLAP_PLUGIN_FEATURE_SYNTHESIZER};
use clap_sys::process::{clap_process, CLAP_PROCESS_ERROR};
use clap_sys::stream::clap_istream;
use clap_sys::version::{clap_version_is_compatible, CLAP_VERSION};

use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_void};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// Largest block the host accepts.  The engine processes at most 512
/// frames per call; the extra room covers direct callers (`measure`).
const MAX_BLOCK: u32 = 8192;

// ── library registry ───────────────────────────────────────────────────
//
// One `init` per library file, for the life of the process.  Repeated
// `Library::new` on the same path shares one static state; calling the
// CLAP entry `init` twice could break the plugin.  Keeping the handle
// alive also keeps the factory and code pointers valid.

struct LoadedLibrary {
    factory: *const clap_plugin_factory,
    _lib: libloading::Library,
}

// The library is immutable code + function pointers; instances are
// created per host.  Sharing it across threads is the normal CLAP model.
unsafe impl Send for LoadedLibrary {}
unsafe impl Sync for LoadedLibrary {}

fn libraries() -> &'static Mutex<HashMap<PathBuf, Arc<LoadedLibrary>>> {
    static LIBS: OnceLock<Mutex<HashMap<PathBuf, Arc<LoadedLibrary>>>> = OnceLock::new();
    LIBS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn load_library(path: &Path) -> Result<Arc<LoadedLibrary>> {
    let key = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());

    let mut map = libraries()
        .lock()
        .map_err(|_| anyhow!("CLAP library map is poisoned"))?;
    if let Some(lib) = map.get(&key) {
        return Ok(Arc::clone(lib));
    }

    let lib = unsafe {
        libloading::Library::new(&key)
            .map_err(|e| anyhow!("loading {}: {e}", key.display()))?
    };

    let entry: clap_plugin_entry = unsafe {
        let sym: libloading::Symbol<*const clap_plugin_entry> = lib
            .get(b"clap_entry\0")
            .map_err(|e| anyhow!("no clap_entry in {}: {e}", key.display()))?;
        if sym.is_null() {
            return Err(anyhow!("clap_entry is null in {}", key.display()));
        }
        **sym
    };
    if !clap_version_is_compatible(entry.clap_version) {
        return Err(anyhow!(
            "{} uses an unsupported CLAP version {}.{}",
            key.display(),
            entry.clap_version.major,
            entry.clap_version.minor
        ));
    }

    let path_cstr = CString::new(key.to_string_lossy().as_ref())
        .map_err(|_| anyhow!("plugin path contains a NUL byte"))?;
    let init = entry
        .init
        .ok_or_else(|| anyhow!("{} has no clap_entry.init", key.display()))?;
    if !unsafe { init(path_cstr.as_ptr()) } {
        return Err(anyhow!("clap_entry.init failed for {}", key.display()));
    }

    let get_factory = entry
        .get_factory
        .ok_or_else(|| anyhow!("{} has no clap_entry.get_factory", key.display()))?;
    let factory = unsafe { get_factory(CLAP_PLUGIN_FACTORY_ID.as_ptr()) };
    if factory.is_null() {
        return Err(anyhow!("{} has no plugin factory", key.display()));
    }

    let loaded = Arc::new(LoadedLibrary {
        factory: factory as *const clap_plugin_factory,
        _lib: lib,
    });
    map.insert(key, Arc::clone(&loaded));
    Ok(loaded)
}

// ── descriptors ────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct ClapDescriptor {
    pub id: String,
    pub name: String,
    pub vendor: String,
    pub is_instrument: bool,
}

unsafe fn cstr_lossy(ptr: *const c_char) -> String {
    if ptr.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned()
    }
}

unsafe fn descriptor_of(desc: *const clap_plugin_descriptor) -> Option<ClapDescriptor> {
    if desc.is_null() {
        return None;
    }
    let d = unsafe { &*desc };
    let id = unsafe { cstr_lossy(d.id) };
    if id.is_empty() {
        return None;
    }
    let mut is_instrument = false;
    if !d.features.is_null() {
        let mut p = d.features;
        loop {
            let f = unsafe { *p };
            if f.is_null() {
                break;
            }
            let feature = unsafe { CStr::from_ptr(f) };
            if feature == CLAP_PLUGIN_FEATURE_INSTRUMENT || feature == CLAP_PLUGIN_FEATURE_SYNTHESIZER {
                is_instrument = true;
            }
            p = unsafe { p.add(1) };
        }
    }
    Some(ClapDescriptor {
        id,
        name: unsafe { cstr_lossy(d.name) },
        vendor: unsafe { cstr_lossy(d.vendor) },
        is_instrument,
    })
}

/// List every plugin inside one `.clap` file.  The file is loaded and
/// initialised once; later instances reuse the same library handle.
pub fn enumerate(path: &Path) -> Result<Vec<ClapDescriptor>> {
    let lib = load_library(path)?;
    let f = unsafe { &*lib.factory };
    let count_fn = f
        .get_plugin_count
        .ok_or_else(|| anyhow!("{}: factory has no get_plugin_count", path.display()))?;
    let desc_fn = f
        .get_plugin_descriptor
        .ok_or_else(|| anyhow!("{}: factory has no get_plugin_descriptor", path.display()))?;
    let n = unsafe { count_fn(lib.factory) };
    let mut out = Vec::with_capacity(n as usize);
    for i in 0..n {
        let desc = unsafe { desc_fn(lib.factory, i) };
        if let Some(d) = unsafe { descriptor_of(desc) } {
            out.push(d);
        }
    }
    Ok(out)
}

// ── host callbacks ─────────────────────────────────────────────────────

static HOST_LOG: clap_host_log = clap_host_log { log: Some(host_log) };

unsafe extern "C" fn host_get_extension(_host: *const clap_host, ext_id: *const c_char) -> *const c_void {
    if ext_id.is_null() {
        return std::ptr::null();
    }
    let id = unsafe { CStr::from_ptr(ext_id) };
    if id == CLAP_EXT_LOG {
        return &HOST_LOG as *const _ as *const c_void;
    }
    std::ptr::null()
}

unsafe extern "C" fn host_log(_host: *const clap_host, _severity: i32, msg: *const c_char) {
    if msg.is_null() {
        return;
    }
    let line = unsafe { CStr::from_ptr(msg) }.to_string_lossy();
    if !line.is_empty() {
        crate::log_event!("ffi.stderr", line: format!("clap: {line}"));
    }
}

unsafe extern "C" fn host_noop(_host: *const clap_host) {}

// ── event list / stream glue ───────────────────────────────────────────

struct InputEvents<'a> {
    notes: &'a [clap_event_note],
    params: &'a [clap_event_param_value],
    /// `(time, kind, index)`; kind 0 = note, 1 = param.
    order: Vec<(u32, u8, u32)>,
}

unsafe extern "C" fn input_events_size(list: *const clap_input_events) -> u32 {
    let q = unsafe { &*((*list).ctx as *const InputEvents<'_>) };
    q.order.len() as u32
}

unsafe extern "C" fn input_events_get(
    list: *const clap_input_events,
    index: u32,
) -> *const clap_event_header {
    let q = unsafe { &*((*list).ctx as *const InputEvents<'_>) };
    match q.order.get(index as usize) {
        Some(&(_, 0, i)) => q
            .notes
            .get(i as usize)
            .map_or(std::ptr::null(), |e| e as *const clap_event_note as *const clap_event_header),
        Some(&(_, _, i)) => q
            .params
            .get(i as usize)
            .map_or(std::ptr::null(), |e| e as *const clap_event_param_value as *const clap_event_header),
        None => std::ptr::null(),
    }
}

unsafe extern "C" fn output_events_try_push(
    _list: *const clap_output_events,
    _event: *const clap_event_header,
) -> bool {
    true
}

struct StateReader<'a> {
    data: &'a [u8],
    pos: usize,
}

unsafe extern "C" fn istream_read(
    stream: *const clap_istream,
    buffer: *mut c_void,
    size: u64,
) -> i64 {
    let r = unsafe { &mut *((*stream).ctx as *mut StateReader<'_>) };
    let remaining = r.data.len().saturating_sub(r.pos);
    let n = (size as usize).min(remaining);
    if n > 0 {
        unsafe {
            std::ptr::copy_nonoverlapping(r.data.as_ptr().add(r.pos), buffer as *mut u8, n);
        }
        r.pos += n;
    }
    n as i64
}

// ── host instance ──────────────────────────────────────────────────────

pub struct ClapHost {
    _lib: Arc<LoadedLibrary>,
    /// Must outlive the plugin: `init` gives the plugin this pointer.
    _host: Box<clap_host>,
    plugin: *const clap_plugin,
    in_channels: usize,
    out_channels: usize,
    params: Option<*const clap_plugin_params>,
    active: bool,
    activated: bool,
    pending_notes: Vec<clap_event_note>,
    pending_params: Vec<clap_event_param_value>,
    in_l: Vec<f32>,
    in_r: Vec<f32>,
    /// Frames of `in_l`/`in_r` already filled for the next `run`.
    in_copied: usize,
    steady_time: i64,
}

// Raw plugin/factory pointers are owned by this host and only touched
// from the thread that owns it (same contract as `VstHost`).
unsafe impl Send for ClapHost {}

fn normalized_key(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Channels of the main audio port (or the first port when none is
/// marked main).  Returns `fallback` when the plugin has no audio-ports
/// extension.
unsafe fn main_port_channels(
    ports: *const clap_plugin_audio_ports,
    plugin: *const clap_plugin,
    is_input: bool,
    fallback: usize,
) -> usize {
    if ports.is_null() {
        return fallback;
    }
    let p = unsafe { &*ports };
    let (Some(count), Some(get)) = (p.count, p.get) else {
        return fallback;
    };
    let n = unsafe { count(plugin, is_input) };
    if n == 0 {
        return fallback.min(2);
    }
    let mut first: Option<u32> = None;
    for i in 0..n {
        let mut info: clap_audio_port_info = unsafe { std::mem::zeroed() };
        if !unsafe { get(plugin, i, is_input, &mut info) } {
            continue;
        }
        if info.flags & CLAP_AUDIO_PORT_IS_MAIN != 0 {
            return info.channel_count as usize;
        }
        if first.is_none() {
            first = Some(info.channel_count);
        }
    }
    first.unwrap_or(fallback as u32) as usize
}

impl ClapHost {
    /// Load one plugin from a `.clap` library.
    ///
    /// `selector` is a plugin id or a display name.  `None` picks the
    /// first audio effect (or the first plugin if there is no effect).
    /// A selector that matches nothing is an error; the host never
    /// falls back to a different plugin than the one asked for.
    pub fn load(path: &Path, selector: Option<&str>, state: &[u8], sr: u32) -> Result<Self> {
        let lib = load_library(path)?;
        let f = unsafe { &*lib.factory };
        let count_fn = f
            .get_plugin_count
            .ok_or_else(|| anyhow!("{}: factory has no get_plugin_count", path.display()))?;
        let desc_fn = f
            .get_plugin_descriptor
            .ok_or_else(|| anyhow!("{}: factory has no get_plugin_descriptor", path.display()))?;
        let create_fn = f
            .create_plugin
            .ok_or_else(|| anyhow!("{}: factory has no create_plugin", path.display()))?;

        let n = unsafe { count_fn(lib.factory) };
        if n == 0 {
            return Err(anyhow!("{} contains no CLAP plugins", path.display()));
        }
        let mut descs = Vec::new();
        for i in 0..n {
            let desc = unsafe { desc_fn(lib.factory, i) };
            if let Some(d) = unsafe { descriptor_of(desc) } {
                descs.push(d);
            }
        }

        let chosen = match selector.filter(|s| !s.is_empty()) {
            None => descs
                .iter()
                .find(|d| !d.is_instrument)
                .or_else(|| descs.first()),
            Some(want) => {
                let key = normalized_key(want);
                descs
                    .iter()
                    .find(|d| d.id == want || d.id.eq_ignore_ascii_case(want))
                    .or_else(|| descs.iter().find(|d| normalized_key(&d.name) == key))
                    .or_else(|| descs.iter().find(|d| normalized_key(&d.id) == key))
            }
        };
        let Some(chosen) = chosen else {
            return Err(anyhow!(
                "{}: no CLAP plugin matches {:?}",
                path.display(),
                selector.unwrap_or("")
            ));
        };

        let host = Box::new(clap_host {
            clap_version: CLAP_VERSION,
            host_data: std::ptr::null_mut(),
            name: b"Circolate\0".as_ptr() as *const c_char,
            vendor: b"Cashmere\0".as_ptr() as *const c_char,
            url: b"https://github.com/Catruption/Circolate\0".as_ptr() as *const c_char,
            version: concat!(env!("CARGO_PKG_VERSION"), "\0").as_ptr() as *const c_char,
            get_extension: Some(host_get_extension),
            request_restart: Some(host_noop),
            request_process: Some(host_noop),
            request_callback: Some(host_noop),
        });
        let host_ptr: *const clap_host = &*host;

        let id_cstr = CString::new(chosen.id.as_str())
            .map_err(|_| anyhow!("plugin id contains a NUL byte"))?;
        let plugin = unsafe { create_fn(lib.factory, host_ptr, id_cstr.as_ptr()) };
        if plugin.is_null() {
            return Err(anyhow!(
                "{}: create_plugin returned null for {}",
                path.display(),
                chosen.id
            ));
        }

        let p = unsafe { &*plugin };
        let Some(init) = p.init else {
            if let Some(destroy) = p.destroy {
                unsafe { destroy(plugin) };
            }
            return Err(anyhow!("{}: plugin has no init", chosen.id));
        };
        if !unsafe { init(plugin) } {
            if let Some(destroy) = p.destroy {
                unsafe { destroy(plugin) };
            }
            return Err(anyhow!("{}: plugin init failed", chosen.id));
        }

        let get_ext = p.get_extension;
        let ext = |id: &CStr| -> *const c_void {
            match get_ext {
                Some(f) => unsafe { f(plugin, id.as_ptr()) },
                None => std::ptr::null(),
            }
        };

        let audio_ports_raw = ext(CLAP_EXT_AUDIO_PORTS) as *const clap_plugin_audio_ports;
        let audio_ports = if audio_ports_raw.is_null() { None } else { Some(audio_ports_raw) };
        let default_in = if chosen.is_instrument { 0 } else { 2 };
        let (in_channels, out_channels) = match audio_ports {
            Some(ap) => (
                unsafe { main_port_channels(ap, plugin, true, default_in) },
                unsafe { main_port_channels(ap, plugin, false, 2) },
            ),
            None => (default_in, 2),
        };
        let params_raw = ext(CLAP_EXT_PARAMS) as *const clap_plugin_params;
        let params = if params_raw.is_null() { None } else { Some(params_raw) };

        let mut host = Self {
            _lib: Arc::clone(&lib),
            _host: host,
            plugin,
            in_channels: in_channels.min(2),
            out_channels: out_channels.clamp(1, 2),
            params,
            active: false,
            activated: false,
            pending_notes: Vec::new(),
            pending_params: Vec::new(),
            in_l: vec![0.0; MAX_BLOCK as usize],
            in_r: vec![0.0; MAX_BLOCK as usize],
            in_copied: 0,
            steady_time: 0,
        };

        // State before activation, like the VST3 path.
        if !state.is_empty() {
            let state_ext = ext(CLAP_EXT_STATE) as *const clap_plugin_state;
            if state_ext.is_null() {
                return Err(anyhow!("{}: plugin has no clap.state extension", chosen.id));
            }
            let state_ext = unsafe { &*state_ext };
            let load = state_ext
                .load
                .ok_or_else(|| anyhow!("{}: clap.state has no load", chosen.id))?;
            let mut reader = StateReader { data: state, pos: 0 };
            let stream = clap_istream {
                ctx: &mut reader as *mut StateReader<'_> as *mut c_void,
                read: Some(istream_read),
            };
            if !unsafe { load(host.plugin, &stream) } {
                return Err(anyhow!("{}: plugin state load failed", chosen.id));
            }
        }

        if let Some(activate) = p.activate {
            if !unsafe { activate(host.plugin, sr as f64, 1, MAX_BLOCK) } {
                return Err(anyhow!("{}: activate failed", chosen.id));
            }
            host.activated = true;
        }
        if let Some(start) = p.start_processing {
            if !unsafe { start(host.plugin) } {
                return Err(anyhow!("{}: start_processing failed", chosen.id));
            }
        }
        host.active = true;
        Ok(host)
    }

    fn push_note(&mut self, type_: u16, note: u8, vel: u8, sample_offset: i32) {
        let key = note.min(127) as i16;
        self.pending_notes.push(clap_event_note {
            header: clap_event_header {
                size: std::mem::size_of::<clap_event_note>() as u32,
                time: sample_offset.max(0) as u32,
                space_id: CLAP_CORE_EVENT_SPACE_ID,
                type_,
                flags: CLAP_EVENT_IS_LIVE,
            },
            note_id: -1,
            port_index: 0,
            channel: 0,
            key,
            velocity: if type_ == CLAP_EVENT_NOTE_ON { vel as f64 / 127.0 } else { 0.0 },
        });
    }

    pub fn note_on_at(&mut self, note: u8, vel: u8, sample_offset: i32) {
        self.push_note(CLAP_EVENT_NOTE_ON, note, vel, sample_offset);
    }

    pub fn note_off_at(&mut self, note: u8, sample_offset: i32) {
        self.push_note(CLAP_EVENT_NOTE_OFF, note, 0, sample_offset);
    }

    pub fn note_on(&mut self, note: u8, vel: u8) {
        self.note_on_at(note, vel, 0);
    }

    pub fn note_off(&mut self, note: u8) {
        self.note_off_at(note, 0);
    }

    fn run(&mut self, out_l: &mut [f32], out_r: &mut [f32]) {
        if self.plugin.is_null() || !self.active {
            return;
        }
        let frames = out_l.len().min(out_r.len()).min(MAX_BLOCK as usize);
        if frames == 0 {
            return;
        }

        // `in_l`/`in_r` hold the plugin's input for this block: copied by
        // `process_inplace`, or zeroed by `process`.  The plugin reads
        // from this scratch and writes to the caller's buffers, so it
        // never has to support in-place port pairs.
        let in_ch = self.in_channels.min(2);
        for i in self.in_copied..frames.min(self.in_l.len()) {
            self.in_l[i] = 0.0;
            self.in_r[i] = 0.0;
        }
        self.in_copied = 0;

        let mut order: Vec<(u32, u8, u32)> =
            Vec::with_capacity(self.pending_notes.len() + self.pending_params.len());
        for (i, e) in self.pending_notes.iter().enumerate() {
            order.push((e.header.time, 0, i as u32));
        }
        for (i, e) in self.pending_params.iter().enumerate() {
            order.push((e.header.time, 1, i as u32));
        }
        order.sort_unstable_by_key(|e| e.0);

        let out_ch = self.out_channels.clamp(1, 2);
        let in_ptrs: [*const f32; 2] = [self.in_l.as_ptr(), self.in_r.as_ptr()];
        let out_ptrs: [*const f32; 2] = [out_l.as_mut_ptr(), out_r.as_mut_ptr()];

        let status = {
            let events = InputEvents {
                notes: &self.pending_notes,
                params: &self.pending_params,
                order,
            };
            let in_list = clap_input_events {
                ctx: &events as *const InputEvents<'_> as *mut c_void,
                size: Some(input_events_size),
                get: Some(input_events_get),
            };
            let out_list = clap_output_events {
                ctx: std::ptr::null_mut(),
                try_push: Some(output_events_try_push),
            };

            let mut in_bufs = [clap_audio_buffer {
                data32: std::ptr::null(),
                data64: std::ptr::null(),
                channel_count: 0,
                latency: 0,
                constant_mask: 0,
            }];
            let in_count = if in_ch > 0 {
                in_bufs[0] = clap_audio_buffer {
                    data32: in_ptrs.as_ptr(),
                    data64: std::ptr::null(),
                    channel_count: in_ch as u32,
                    latency: 0,
                    constant_mask: 0,
                };
                1u32
            } else {
                0u32
            };
            let mut out_bufs = [clap_audio_buffer {
                data32: out_ptrs.as_ptr(),
                data64: std::ptr::null(),
                channel_count: out_ch as u32,
                latency: 0,
                constant_mask: 0,
            }];

            let proc = clap_process {
                steady_time: self.steady_time,
                frames_count: frames as u32,
                transport: std::ptr::null(),
                audio_inputs: in_bufs.as_ptr(),
                audio_outputs: out_bufs.as_mut_ptr(),
                audio_inputs_count: in_count,
                audio_outputs_count: 1,
                in_events: &in_list,
                out_events: &out_list,
            };

            let plugin = unsafe { &*self.plugin };
            match plugin.process {
                Some(process) => unsafe { process(self.plugin, &proc) },
                None => CLAP_PROCESS_ERROR,
            }
        };

        self.pending_notes.clear();
        self.pending_params.clear();

        if status == CLAP_PROCESS_ERROR {
            for s in out_l[..frames].iter_mut() {
                *s = 0.0;
            }
            for s in out_r[..frames].iter_mut() {
                *s = 0.0;
            }
            return;
        }

        if out_ch == 1 {
            out_r[..frames].copy_from_slice(&out_l[..frames]);
        }
        self.steady_time += frames as i64;
    }

    pub fn process(&mut self, l: &mut [f32], r: &mut [f32]) {
        let n = l.len().min(r.len()).min(MAX_BLOCK as usize);
        self.in_l[..n].fill(0.0);
        self.in_r[..n].fill(0.0);
        self.in_copied = n;
        self.run(l, r);
    }

    pub fn process_inplace(&mut self, l: &mut [f32], r: &mut [f32]) {
        let frames = l.len().min(r.len()).min(MAX_BLOCK as usize);
        if self.in_channels >= 2 {
            self.in_l[..frames].copy_from_slice(&l[..frames]);
            self.in_r[..frames].copy_from_slice(&r[..frames]);
        } else if self.in_channels == 1 {
            for i in 0..frames {
                self.in_l[i] = 0.5 * (l[i] + r[i]);
            }
            self.in_r[..frames].fill(0.0);
        } else {
            self.in_l[..frames].fill(0.0);
            self.in_r[..frames].fill(0.0);
        }
        self.in_copied = frames;
        self.run(l, r);
    }

    pub fn set_param_by_index(&mut self, index: u32, normalized: f64) -> bool {
        let Some(pe) = self.params else { return false };
        let p = unsafe { &*pe };
        let (Some(get_info), Some(count)) = (p.get_info, p.count) else {
            return false;
        };
        if index >= unsafe { count(self.plugin) } {
            return false;
        }
        let mut info: clap_param_info = unsafe { std::mem::zeroed() };
        if !unsafe { get_info(self.plugin, index, &mut info) } {
            return false;
        }
        let n = normalized.clamp(0.0, 1.0);
        let value = if info.max_value > info.min_value {
            info.min_value + n * (info.max_value - info.min_value)
        } else {
            info.min_value
        };
        self.pending_params.push(clap_event_param_value {
            header: clap_event_header {
                size: std::mem::size_of::<clap_event_param_value>() as u32,
                time: 0,
                space_id: CLAP_CORE_EVENT_SPACE_ID,
                type_: CLAP_EVENT_PARAM_VALUE,
                flags: 0,
            },
            param_id: info.id,
            cookie: std::ptr::null_mut(),
            note_id: -1,
            port_index: -1,
            channel: -1,
            key: -1,
            value,
        });
        true
    }

    pub fn dump_params(&mut self) -> i32 {
        let Some(pe) = self.params else { return -1 };
        let p = unsafe { &*pe };
        let (Some(get_info), Some(count)) = (p.get_info, p.count) else {
            return -1;
        };
        let n = unsafe { count(self.plugin) };
        for i in 0..n {
            let mut info: clap_param_info = unsafe { std::mem::zeroed() };
            if !unsafe { get_info(self.plugin, i, &mut info) } {
                continue;
            }
            let title = unsafe { CStr::from_ptr(info.name.as_ptr()) }
                .to_string_lossy()
                .into_owned();
            let slot = crate::formats::halotext::spec::slot_to_greek(i + 1);
            let mut value = info.default_value;
            if let Some(get_value) = p.get_value {
                unsafe { get_value(self.plugin, info.id, &mut value) };
            }
            eprintln!(
                "param[{}] slot={} id={} title=\"{}\" value={:.4} range=[{:.4}, {:.4}] default={:.4}",
                i, slot, info.id, title, value, info.min_value, info.max_value, info.default_value
            );
        }
        n as i32
    }
}

impl Drop for ClapHost {
    fn drop(&mut self) {
        if self.plugin.is_null() {
            return;
        }
        unsafe {
            let p = &*self.plugin;
            if self.active {
                if let Some(stop) = p.stop_processing {
                    stop(self.plugin);
                }
            }
            if self.activated {
                if let Some(deactivate) = p.deactivate {
                    deactivate(self.plugin);
                }
            }
            if let Some(destroy) = p.destroy {
                destroy(self.plugin);
            }
        }
        self.plugin = std::ptr::null();
    }
}
