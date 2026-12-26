//! Shape editor application: timeline canvas, inspector, and editor actions.

use crate::audio::{downsample_waveform, AudioPlayer, LoadedAudio};
use crate::model::*;
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke, Vec2};
use std::path::PathBuf;
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scope {
    Shape,
    Pattern(usize),
}

/// Selected row in the left instrument tree.
#[derive(Clone, Debug, PartialEq, Eq)]
enum TreeSel {
    Instrument(String),
    Track(usize),
    Pattern(usize),
}

/// Actions from the tree rows and their right-click menus. They run after the
/// tree is drawn, so the tree never changes while it is being painted.
enum TreeAction {
    Select(TreeSel),
    Plug(String),
    NewTrack(String),
    NewPattern(usize),
    OpenPattern(usize),
    DuplicatePattern(usize),
    DeletePattern(usize),
    DeleteTrack(usize),
    DeleteInstrument(String),
}

/// Names offered by the "Plug instrument into project" popup. The real plugin
/// scan is not wired into the GUI yet.
const PLUG_INSTRUMENTS: &[&str] = &["default", "piano", "pluck", "3xOsc", "Sytrus", "Sampler"];
pub struct App {
    project: Project,
    scope: Scope,
    active_property: Property,
    selected: Option<usize>,
    selected_instance: Option<usize>,
    selected_section: Option<usize>,
    selected_split: Option<usize>,
    /// Transport speed: 0 = paused, positive = forward, negative = reverse.
    /// Magnitude is the speed multiplier (1, 4, 16), same as the player.
    speed: i64,
    /// Last arrow direction key press: (forward, when). Fast repeats speed up.
    last_dir: Option<(bool, Instant)>,
    playhead_t: f32,
    last_tick: Instant,
    snap: bool,
    status: String,
    show_waveform: bool,
    audio_path: String,
    project_path: String,
    fit_bars: i32,
    dup_bars: i32,
    loaded: Option<LoadedAudio>,
    audio: AudioPlayer,
    /// Visible timeline window, as normalized 0..1 positions.
    view_start: f32,
    view_end: f32,
    undo_stack: Vec<Project>,
    redo_stack: Vec<Project>,
    /// Project state at the last committed undo step.
    last_snapshot: Project,
    /// State before a drag or text edit that is still in progress.
    pending_undo: Option<Project>,
    /// True while a text field has keyboard focus.
    text_focus: bool,
    /// Segment index while left-dragging the curve body to bend it.
    curve_drag: Option<usize>,
    /// Unsnapped time position while dragging a node or a split, so grid snap
    /// rounds the shown position instead of eating small mouse steps.
    drag_raw_x: Option<f32>,
    /// Unsnapped left-split time while dragging a slice's middle node.
    slice_drag_raw: Option<f32>,
    /// Selected row in the left instrument tree.
    tree_sel: Option<TreeSel>,
}

impl App {
    pub fn new() -> Self {
        let project = Project::default();
        let last_snapshot = project.clone();
        let mut app = Self {
            project,
            scope: Scope::Shape,
            active_property: Property::Pitch,
            selected: Some(2),
            selected_instance: None,
            selected_section: None,
            selected_split: None,
            speed: 0,
            last_dir: None,
            playhead_t: 0.0,
            last_tick: Instant::now(),
            snap: true,
            status: "Left-drag nodes, curve, or split handles. Double-click curve adds a node. Right-click a node removes it, right-click a curve straightens it. Middle-click adds/removes splits; wheel between splits pushes a wall; Ctrl+wheel zooms. Space plays, arrows play/reverse and set speed (same as the player), Home stops, [ ] bars, Up/Down volume, M mute.".to_owned(),
            show_waveform: true,
            audio_path: String::new(),
            project_path: "shape-project.json".to_owned(),
            fit_bars: 4,
            dup_bars: 2,
            loaded: None,
            audio: AudioPlayer::new(),
            view_start: 0.0,
            view_end: 1.0,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            last_snapshot,
            pending_undo: None,
            text_focus: false,
            curve_drag: None,
            drag_raw_x: None,
            slice_drag_raw: None,
            tree_sel: None,
        };
        if let Some(e) = &app.audio.error {
            app.status = format!("{} (audio output unavailable: {e})", app.status);
        }
        app
    }

    // ── scope / model access ───────────────────────────────────────────

    fn active_curves(&self) -> &Vec<Curve> {
        match self.scope {
            Scope::Shape => &self.project.curves,
            Scope::Pattern(i) => self
                .project
                .patterns
                .get(i)
                .map(|p| &p.curves)
                .unwrap_or(&self.project.curves),
        }
    }

    fn active_splits(&self) -> &Vec<Split> {
        match self.scope {
            Scope::Shape => &self.project.splits,
            Scope::Pattern(i) => self
                .project
                .patterns
                .get(i)
                .map(|p| &p.splits)
                .unwrap_or(&self.project.splits),
        }
    }

    fn active_splits_mut(&mut self) -> &mut Vec<Split> {
        match self.scope {
            Scope::Shape => &mut self.project.splits,
            Scope::Pattern(i) => {
                if i < self.project.patterns.len() {
                    &mut self.project.patterns[i].splits
                } else {
                    &mut self.project.splits
                }
            }
        }
    }

    fn active_cycles(&self) -> &Vec<Cycle> {
        match self.scope {
            Scope::Shape => &self.project.cycles,
            Scope::Pattern(i) => self
                .project
                .patterns
                .get(i)
                .map(|p| &p.cycles)
                .unwrap_or(&self.project.cycles),
        }
    }

    fn active_curves_mut(&mut self) -> &mut Vec<Curve> {
        match self.scope {
            Scope::Shape => &mut self.project.curves,
            Scope::Pattern(i) => {
                if i < self.project.patterns.len() {
                    &mut self.project.patterns[i].curves
                } else {
                    &mut self.project.curves
                }
            }
        }
    }

    fn active_cycles_mut(&mut self) -> &mut Vec<Cycle> {
        match self.scope {
            Scope::Shape => &mut self.project.cycles,
            Scope::Pattern(i) => {
                if i < self.project.patterns.len() {
                    &mut self.project.patterns[i].cycles
                } else {
                    &mut self.project.cycles
                }
            }
        }
    }

    fn scope_bars(&self) -> f32 {
        match self.scope {
            Scope::Shape => self.project.bars.max(1) as f32,
            Scope::Pattern(i) => self
                .project
                .patterns
                .get(i)
                .map(|p| p.length_bars.max(1.0))
                .unwrap_or(1.0),
        }
    }

    fn scope_label(&self) -> String {
        match self.scope {
            Scope::Shape => "song shape".to_owned(),
            Scope::Pattern(i) => self
                .project
                .patterns
                .get(i)
                .map(|p| p.name.clone())
                .unwrap_or_else(|| "pattern".to_owned()),
        }
    }

    // ── geometry ───────────────────────────────────────────────────────

    fn timeline_rect(&self, avail: Rect) -> Rect {
        let left = avail.left() + 62.0;
        let right = avail.right() - 24.0;
        let top = avail.top() + 32.0;
        let bottom = avail.bottom() - 32.0;
        Rect::from_min_max(
            Pos2::new(left, top),
            Pos2::new(right, bottom.max(top + 120.0)),
        )
    }

    /// Instrument name and time range of the slice that holds normalized x.
    fn slice_at(&self, x: f32) -> (String, f32, f32) {
        let splits = self.active_splits();
        let mut instrument = String::new();
        let mut start = 0.0;
        let mut end = 1.0;
        for (i, s) in splits.iter().enumerate() {
            if s.x <= x + 1e-6 {
                instrument = s.instrument.clone();
                start = s.x;
                end = splits.get(i + 1).map(|n| n.x).unwrap_or(1.0);
            }
        }
        (instrument, start, end)
    }

    fn view_span(&self) -> f32 {
        (self.view_end - self.view_start).clamp(0.01, 1.0)
    }

    fn fit_view(&mut self) {
        self.view_start = 0.0;
        self.view_end = 1.0;
    }

    /// Zoom by `factor` (<1 zooms in) while keeping `focus` (normalized) in place.
    fn zoom_at(&mut self, focus: f32, factor: f32) {
        let old_span = self.view_span();
        let span = (old_span * factor).clamp(0.01, 1.0);
        let focus = focus.clamp(0.0, 1.0);
        let rel = ((focus - self.view_start) / old_span).clamp(0.0, 1.0);
        let start = (focus - rel * span).clamp(0.0, 1.0 - span);
        self.view_start = start;
        self.view_end = start + span;
    }

    fn pan_by(&mut self, delta: f32) {
        let span = self.view_span();
        let start = (self.view_start + delta).clamp(0.0, 1.0 - span);
        self.view_start = start;
        self.view_end = start + span;
    }

    fn frame_x(&mut self, x0: f32, x1: f32) {
        let (a, b) = if x0 <= x1 { (x0, x1) } else { (x1, x0) };
        let pad = ((b - a) * 0.15).max(0.02);
        let start = (a - pad).clamp(0.0, 1.0);
        let end = (b + pad).clamp(0.0, 1.0);
        let span = (end - start).clamp(0.02, 1.0);
        let center = (start + end) * 0.5;
        let start = (center - span * 0.5).clamp(0.0, 1.0 - span);
        self.view_start = start;
        self.view_end = start + span;
    }

    fn frame_selection(&mut self) {
        if matches!(self.scope, Scope::Shape) {
            if let Some(ii) = self.selected_instance {
                if let Some(inst) = self.project.instances.get(ii) {
                    let bars = self.project.bars.max(1) as f32;
                    let len = self
                        .project
                        .patterns
                        .get(inst.pattern)
                        .map(|p| p.length_bars)
                        .unwrap_or(1.0);
                    self.frame_x(inst.start_bar / bars, (inst.start_bar + len) / bars);
                    self.status = format!("Framed instance #{}.", ii + 1);
                    return;
                }
            }
        }
        let prop = self.active_property;
        let points = self.active_curves()[prop.index()].points.clone();
        if let Some(i) = self.selected.filter(|&i| i < points.len()) {
            let x0 = points[i.saturating_sub(1)].x;
            let x1 = points[(i + 1).min(points.len().saturating_sub(1))].x;
            self.frame_x(x0, x1);
            self.status = "Framed selection.".to_owned();
        } else if let Some(first) = points.first() {
            let mut x0 = first.x;
            let mut x1 = first.x;
            for p in &points {
                x0 = x0.min(p.x);
                x1 = x1.max(p.x);
            }
            self.frame_x(x0, x1);
            self.status = format!("Framed {} curve.", prop.name());
        }
    }

    /// Screen x to normalized timeline position (clamped to the visible view).
    fn x_to_norm(&self, plot: Rect, x: f32) -> f32 {
        (self.view_start + ((x - plot.left()) / plot.width()).clamp(0.0, 1.0) * self.view_span())
            .clamp(0.0, 1.0)
    }

    fn y_to_norm(&self, plot: Rect, y: f32) -> f32 {
        ((y - plot.top()) / plot.height()).clamp(0.0, 1.0)
    }

    /// Normalized timeline position to screen x (not clamped; clipped by the painter).
    fn norm_to_x(&self, plot: Rect, x: f32) -> f32 {
        plot.left() + (x - self.view_start) / self.view_span() * plot.width()
    }

    fn norm_to_pos(&self, plot: Rect, x: f32, y: f32) -> Pos2 {
        Pos2::new(
            plot.left() + x * plot.width(),
            plot.top() + y.clamp(0.0, 1.0) * plot.height(),
        )
    }

    fn curve_polyline(&self, plot: Rect, curve: &Curve) -> Vec<Pos2> {
        let bars = self.scope_bars();
        curve
            .polyline(bars, 28)
            .into_iter()
            .map(|(x, y)| self.norm_to_pos(plot, x, y))
            .collect()
    }

    fn modulated_polyline(&self, plot: Rect, curve: &Curve, cycle: &Cycle, bars: f32, bpm: f32) -> Vec<Pos2> {
        let cycles = (cycle.cycles_at_bar(self.view_end * bars, bpm)
            - cycle.cycles_at_bar(self.view_start * bars, bpm))
            .abs();
        let n = ((cycles * 24.0).max(240.0) as usize).clamp(240, 2000);
        let mut out = Vec::with_capacity(n + 1);
        for i in 0..=n {
            let x = self.view_start + (i as f32 / n as f32) * self.view_span();
            let y = (curve.eval(x, bars) + cycle.offset_at(x, bars, bpm)).clamp(0.0, 1.0);
            out.push(self.norm_to_pos(plot, x, y));
        }
        out
    }

    // ── transport ──────────────────────────────────────────────────────

    /// Tempo in effect at normalized time t, from the project's tempo events.
    fn bpm_at(&self, t: f32) -> f32 {
        let bar = t * self.scope_bars().max(1.0);
        let mut bpm = self.project.bpm;
        let mut best = f32::NEG_INFINITY;
        for ev in &self.project.events {
            if ev.bar <= bar + 1e-4 && ev.bar >= best {
                best = ev.bar;
                bpm = ev.bpm;
            }
        }
        bpm.max(1.0)
    }

    /// Metronome pulse: (brightness 0..1 that fades after each beat, true on
    /// beat 1 of the bar). Zero when paused.
    fn beat_pulse(&self) -> (f32, bool) {
        if self.speed == 0 {
            return (0.0, false);
        }
        let beats = self.playhead_t * self.scope_bars().max(1.0) * 4.0;
        let frac = beats - beats.floor();
        let beat_in_bar = (beats.floor() as i64).rem_euclid(4);
        ((1.0 - frac).powf(2.5), beat_in_bar == 0)
    }

    fn total_seconds(&self) -> f32 {
        if let Some(a) = &self.loaded {
            return a.duration_s as f32;
        }
        let beats = self.project.bars as f32 * 4.0;
        beats * 60.0 / self.project.bpm.max(1.0)
    }

    fn current_seconds(&self) -> f32 {
        self.playhead_t * self.total_seconds()
    }

    fn audio_ready(&self) -> bool {
        self.loaded.is_some() && self.audio.stream.is_some()
    }

    fn advance_playhead(&mut self, dt: f32) {
        if self.speed == 0 {
            return;
        }
        if self.audio_ready() {
            self.playhead_t = self.audio.position_norm();
            return;
        }
        let total = self.total_seconds().max(0.001);
        self.playhead_t = (self.playhead_t + self.speed as f32 * dt / total).rem_euclid(1.0);
    }

    /// Player arrow-key rule: right = play forward, left = reverse. Pressing the
    /// same direction again pauses; pressing quickly again steps the speed up
    /// (1x, 4x, 16x). Changing direction starts at 1x in the new direction.
    fn handle_direction(&mut self, forward: bool) {
        const SPEED_STEPS: [i64; 3] = [1, 4, 16];
        const HOLD_WINDOW_MS: u128 = 250;
        let now = Instant::now();
        let is_hold = matches!(
            self.last_dir,
            Some((last, t)) if last == forward && now.duration_since(t).as_millis() < HOLD_WINDOW_MS
        );
        self.last_dir = Some((forward, now));
        let cur = self.speed;
        let sign: i64 = if forward { 1 } else { -1 };
        let next = if is_hold {
            let mag = if cur.signum() == sign { cur.unsigned_abs() as i64 } else { 0 };
            SPEED_STEPS
                .iter()
                .copied()
                .find(|s| *s > mag)
                .unwrap_or(*SPEED_STEPS.last().unwrap())
                * sign
        } else if cur.signum() == sign {
            0
        } else {
            sign
        };
        self.apply_speed(next);
    }

    fn apply_speed(&mut self, speed: i64) {
        self.speed = speed;
        if self.audio_ready() {
            self.audio.set_speed(speed as f32);
        }
        self.status = if speed == 0 {
            "Paused.".to_owned()
        } else if speed > 0 {
            format!("Playing forward at {speed}x.")
        } else {
            format!("Playing reverse at {}x.", speed.abs())
        };
    }

    fn pause_playback(&mut self) {
        self.last_dir = None;
        self.apply_speed(0);
        if self.audio_ready() {
            self.audio.pause();
        }
    }

    /// Space and the Play button: play forward, or pause when already moving.
    fn toggle_play(&mut self) {
        if self.speed != 0 {
            self.pause_playback();
        } else {
            self.last_dir = None;
            self.handle_direction(true);
        }
    }

    /// Home and Stop: stop at the start of the song, like the player.
    fn stop_playback(&mut self) {
        self.last_dir = None;
        self.speed = 0;
        self.audio.stop();
        self.playhead_t = 0.0;
    }

    /// Up/Down volume step, 5% like the player.
    fn step_volume(&mut self, delta: f32) {
        let v = (self.audio.volume() + delta).clamp(0.0, 1.0);
        self.audio.set_volume(v);
        self.status = format!(
            "Volume {:.0}%{}",
            v * 100.0,
            if self.audio.muted() { " (muted)" } else { "" }
        );
    }

    fn toggle_mute(&mut self) {
        let muted = !self.audio.muted();
        self.audio.set_muted(muted);
        self.status = if muted { "Muted.".to_owned() } else { "Unmuted.".to_owned() };
    }

    /// [ and ] seek to the previous or next bar, like the player's measures.
    fn seek_bar(&mut self, forward: bool) {
        let bars = self.scope_bars().max(1.0);
        let cur_bar = (self.playhead_t * bars).floor();
        let target = if forward {
            (cur_bar + 1.0).min(bars)
        } else {
            (cur_bar - 1.0).max(0.0)
        };
        self.set_playhead((target / bars).clamp(0.0, 1.0));
        self.status = format!("Bar {:.0} of {:.0}.", target.min(bars - 1.0) + 1.0, bars);
    }

    fn set_playhead(&mut self, t: f32) {
        self.playhead_t = t.clamp(0.0, 1.0);
        if self.audio_ready() {
            self.audio.seek_norm(self.playhead_t);
        }
    }

    fn load_audio(&mut self, path: PathBuf) {
        match circolate::formats::audio::decode::decode_file(&path) {
            Ok(decoded) => {
                let duration_s = decoded.duration_s;
                let rate = decoded.rate;
                let (mins, maxs) = downsample_waveform(&decoded.mono, 900);
                self.audio.set_samples(decoded.mono.clone(), rate);

                // Tempo analysis -> events (use detected BPM for bar mapping).
                let analysis = circolate::formats::audio::analyze::analyze_mono(
                    &decoded.mono,
                    rate as f64,
                    circolate::formats::audio::analyze::DEFAULT_MIN_BPM,
                    circolate::formats::audio::analyze::DEFAULT_MAX_BPM,
                    decoded.duration_s,
                );
                if let Some(first) = analysis.splits.first() {
                    self.project.bpm = first.bpm as f32;
                }

                let beats = duration_s as f32 * self.project.bpm / 60.0;
                self.project.bars = ((beats / 4.0).ceil() as usize).clamp(1, 512);

                self.project.events.clear();
                for split in &analysis.splits {
                    let bar = (split.time_s as f32 * self.project.bpm / 60.0) / 4.0;
                    let label = match split.kind {
                        circolate::formats::audio::analyze::SplitKind::Start => "start".to_owned(),
                        circolate::formats::audio::analyze::SplitKind::Reset => "reset".to_owned(),
                        circolate::formats::audio::analyze::SplitKind::Loop => "loop".to_owned(),
                    };
                    self.project.events.push(TempoEvent {
                        bar: bar.clamp(0.0, self.project.bars as f32),
                        bpm: split.bpm as f32,
                        label,
                    });
                }
                if self.project.events.is_empty() {
                    self.project.events.push(TempoEvent {
                        bar: 0.0,
                        bpm: self.project.bpm,
                        label: "tempo".to_owned(),
                    });
                }

                let mut status = format!(
                    "Loaded {} ({:.2}s, {} Hz) — {} tempo markers",
                    path.display(),
                    duration_s,
                    rate,
                    self.project.events.len()
                );
                if let Some(e) = &self.audio.error {
                    status.push_str(&format!(" (preview audio unavailable: {e})"));
                }
                self.status = status;
                self.audio_path = path.display().to_string();
                self.loaded = Some(LoadedAudio {
                    path,
                    duration_s,
                    rate,
                    waveform_min: mins,
                    waveform_max: maxs,
                });
                self.scope = Scope::Shape;
                self.fit_view();
                self.selected_section = None;
                self.last_dir = None;
                self.speed = 0;
                self.playhead_t = 0.0;
            }
            Err(e) => {
                self.status = format!("Audio load failed: {e:#}");
            }
        }
    }

    // ── project save / load ────────────────────────────────────────────

    fn save_project(&mut self) {
        let path = self.project_path.trim().to_owned();
        if path.is_empty() {
            self.status = "Set a project path first.".to_owned();
            return;
        }
        self.project.version = FORMAT_VERSION;
        match self.project.to_json() {
            Ok(json) => match std::fs::write(&path, json) {
                Ok(()) => self.status = format!("Saved project to {path}"),
                Err(e) => self.status = format!("Save failed: {e}"),
            },
            Err(e) => self.status = format!("Save failed: {e}"),
        }
    }

    fn load_project(&mut self) {
        let path = self.project_path.trim().to_owned();
        if path.is_empty() {
            self.status = "Set a project path first.".to_owned();
            return;
        }
        match std::fs::read_to_string(&path) {
            Ok(text) => match Project::from_json(&text) {
                Ok(project) => {
                    self.project = project;
                    self.scope = Scope::Shape;
                    self.active_property = Property::Pitch;
                    self.selected = None;
                    self.selected_instance = None;
                    self.speed = 0;
                    self.last_dir = None;
                    self.playhead_t = 0.0;
                    self.audio.stop();
                    self.fit_view();
                    self.selected_section = None;
                    self.undo_stack.clear();
                    self.redo_stack.clear();
                    self.pending_undo = None;
                    self.curve_drag = None;
                    self.drag_raw_x = None;
                    self.slice_drag_raw = None;
                    self.selected_split = None;
                    self.tree_sel = None;
                    self.last_snapshot = self.project.clone();
                    self.status = format!("Loaded project from {path}");
                }
                Err(e) => self.status = format!("Load failed: {e}"),
            },
            Err(e) => self.status = format!("Load failed: {e}"),
        }
    }

    // ── editing actions ────────────────────────────────────────────────

    fn add_point_at(&mut self, plot: Rect, pos: Pos2) {
        let prop = self.active_property;
        let bars = self.scope_bars();
        let mut x = self.x_to_norm(plot, pos.x);
        let y = self.y_to_norm(plot, pos.y);
        if self.snap {
            let step = 1.0 / (bars * 4.0);
            x = (x / step).round() * step;
        }
        let x = x.clamp(0.0, 1.0);
        let mut curve = self.active_curves()[prop.index()].clone();
        curve.points.push(Point::new(x, y));
        curve.sort();
        curve.touch();
        let sel = curve
            .points
            .iter()
            .enumerate()
            .min_by(|a, b| (a.1.x - x).abs().partial_cmp(&(b.1.x - x).abs()).unwrap())
            .map(|(i, _)| i);
        self.active_curves_mut()[prop.index()] = curve;
        self.selected = sel;
        self.status = format!(
            "Added {} point at bar {:.2}",
            prop.name(),
            x * bars + 1.0
        );
    }

    fn delete_selected_point(&mut self) {
        let Some(i) = self.selected else { return };
        let prop = self.active_property;
        let mut curve = self.active_curves()[prop.index()].clone();
        if curve.points.len() <= 2 || i == 0 || i + 1 >= curve.points.len() {
            self.status = "Endpoints stay; select a middle point to delete.".to_owned();
            return;
        }
        curve.points.remove(i);
        curve.sort();
        curve.touch();
        self.active_curves_mut()[prop.index()] = curve;
        self.selected = None;
        self.status = format!("Deleted {} point {}.", prop.name(), i + 1);
    }

    fn reset_curve(&mut self) {
        let prop = self.active_property;
        self.active_curves_mut()[prop.index()].reset(prop);
        self.selected = None;
        self.status = format!("Reset {} to its default.", prop.name());
    }

    fn transpose(&mut self, semis: f32) {
        if self.active_property != Property::Pitch {
            return;
        }
        let dy = -semis / 24.0; // canvas spans two octaves
        let curve = &mut self.active_curves_mut()[Property::Pitch.index()];
        for p in &mut curve.points {
            p.y = (p.y + dy).clamp(0.0, 1.0);
        }
        curve.touch();
        self.status = format!("Transposed pitch {semis:+.0} semitones.");
    }

    fn mirror_contour(&mut self) {
        let prop = self.active_property;
        let def = prop.default_y();
        let curve = &mut self.active_curves_mut()[prop.index()];
        for p in &mut curve.points {
            p.y = (2.0 * def - p.y).clamp(0.0, 1.0);
        }
        curve.touch();
        self.status = format!("Mirrored {} contour.", prop.name());
    }

    fn scale_energy(&mut self, k: f32) {
        let prop = self.active_property;
        let def = prop.default_y();
        let curve = &mut self.active_curves_mut()[prop.index()];
        for p in &mut curve.points {
            p.y = (def + (p.y - def) * k).clamp(0.0, 1.0);
        }
        curve.touch();
        self.status = format!("Scaled {} energy x{k:.2}.", prop.name());
    }

    fn fit_to_bars(&mut self, n: f32) {
        let n = n.round().clamp(1.0, 512.0);
        let current = self.scope_bars();
        let scale = current / n;
        match self.scope {
            Scope::Shape => self.project.bars = n as usize,
            Scope::Pattern(i) => {
                if let Some(p) = self.project.patterns.get_mut(i) {
                    p.length_bars = n;
                }
            }
        }
        let prop = self.active_property;
        let curve = &mut self.active_curves_mut()[prop.index()];
        for p in &mut curve.points {
            p.x = (p.x * scale).clamp(0.0, 1.0);
        }
        curve.sort();
        curve.touch();
        self.selected = None;
        self.status = format!("Fitted {} to {n:.0} bars.", prop.name());
    }

    fn duplicate_every(&mut self, n_bars: f32) {
        let total = self.scope_bars();
        if n_bars <= 0.0 || n_bars >= total {
            self.status = format!("Duplicate period must be shorter than the scope ({total:.0} bars).");
            return;
        }
        let prop = self.active_property;
        let orig = self.active_curves()[prop.index()].clone();
        let period = n_bars / total;
        let steps = ((n_bars * 4.0).round() as usize).max(4);
        let repeats = (total / n_bars).ceil() as usize;
        let mut pts: Vec<Point> = Vec::new();
        for r in 0..repeats {
            for i in 0..steps {
                let x = (r as f32 + i as f32 / steps as f32) * period;
                if x > 1.0 + 1e-4 {
                    break;
                }
                let src_x = (i as f32 / steps as f32) * period;
                let y = orig.eval(src_x, total);
                pts.push(Point::flat(x.clamp(0.0, 1.0), y));
            }
        }
        if pts.len() < 2 {
            return;
        }
        let last_y = pts.last().unwrap().y;
        if pts.last().unwrap().x < 0.999 {
            pts.push(Point::flat(1.0, last_y));
        } else {
            pts.last_mut().unwrap().x = 1.0;
        }
        let curve = &mut self.active_curves_mut()[prop.index()];
        curve.points = pts;
        curve.deviated = true;
        curve.baked = false;
        curve.pre_bake = None;
        self.selected = None;
        self.status = format!(
            "Duplicated the first {n_bars:.0} bars of {} across the scope.",
            prop.name()
        );
    }

    fn make_unique(&mut self, ii: usize) {
        let Some(inst) = self.project.instances.get(ii).cloned() else { return };
        let Some(pat) = self.project.patterns.get(inst.pattern).cloned() else { return };
        let mut new_pat = pat.clone();
        new_pat.name = format!("{} (unique)", pat.name);
        self.project.patterns.push(new_pat);
        let new_idx = self.project.patterns.len() - 1;
        if let Some(inst_mut) = self.project.instances.get_mut(ii) {
            inst_mut.pattern = new_idx;
        }
        self.status = format!(
            "Made instance #{} unique with new pattern {}.",
            ii + 1,
            self.project.patterns[new_idx].name
        );
    }

    fn push_overrides_to_pattern(&mut self, ii: usize) {
        let Some(inst) = self.project.instances.get(ii).cloned() else { return };
        let Some(pat) = self.project.patterns.get_mut(inst.pattern) else { return };
        let mut touched = false;
        if let Some(t) = inst.overrides.transpose {
            let c = &mut pat.curves[Property::Pitch.index()];
            for p in &mut c.points {
                p.y = (p.y - t / 24.0).clamp(0.0, 1.0);
            }
            c.deviated = true;
            touched = true;
        }
        if let Some(v) = inst.overrides.volume {
            let c = &mut pat.curves[Property::Volume.index()];
            for p in &mut c.points {
                p.y = (p.y - v / 40.0).clamp(0.0, 1.0);
            }
            c.deviated = true;
            touched = true;
        }
        if let Some(cu) = inst.overrides.cutoff {
            let c = &mut pat.curves[Property::Cutoff.index()];
            for p in &mut c.points {
                p.y = (p.y - cu / 100.0).clamp(0.0, 1.0);
            }
            c.deviated = true;
            touched = true;
        }
        if let Some(pn) = inst.overrides.pan {
            let c = &mut pat.curves[Property::Pan.index()];
            for p in &mut c.points {
                p.y = (p.y - pn * 0.4).clamp(0.0, 1.0);
            }
            c.deviated = true;
            touched = true;
        }
        let not_curve_data = inst.overrides.instrument.is_some()
            || inst.overrides.sample.is_some()
            || !inst.overrides.attachments.is_empty();
        if let Some(inst_mut) = self.project.instances.get_mut(ii) {
            inst_mut.overrides.reset();
        }
        self.status = match (touched, not_curve_data) {
            (true, true) => "Pushed transpose/volume/pan/cutoff into the pattern curves. Instrument/sample/attachment overrides cannot live on a pattern, so they were cleared.".to_owned(),
            (true, false) => "Pushed transpose/volume/pan/cutoff overrides into the pattern; overrides cleared.".to_owned(),
            (false, true) => "Cleared overrides (instrument/sample/attachments are not curve data, so there was nothing to push).".to_owned(),
            (false, false) => "No overrides to push.".to_owned(),
        };
    }

    fn delete_pattern(&mut self, i: usize) {
        if i >= self.project.patterns.len() {
            return;
        }
        let name = self.project.patterns[i].name.clone();
        self.project.patterns.remove(i);
        let before = self.project.instances.len();
        self.project.instances.retain(|inst| inst.pattern != i);
        for inst in &mut self.project.instances {
            if inst.pattern > i {
                inst.pattern -= 1;
            }
        }
        for track in &mut self.project.tracks {
            track.patterns.retain(|&p| p != i);
            for p in &mut track.patterns {
                if *p > i {
                    *p -= 1;
                }
            }
        }
        self.tree_sel = match self.tree_sel.clone() {
            Some(TreeSel::Pattern(k)) if k == i => None,
            Some(TreeSel::Pattern(k)) if k > i => Some(TreeSel::Pattern(k - 1)),
            other => other,
        };
        let removed_instances = before - self.project.instances.len();
        self.scope = Scope::Shape;
        self.selected = None;
        self.selected_instance = None;
        self.fit_view();
        self.status = format!(
            "Deleted pattern '{name}' ({removed_instances} instance(s) removed)."
        );
    }

    // ── instrument tree actions ────────────────────────────────────────

    fn open_pattern(&mut self, pi: usize) {
        if pi >= self.project.patterns.len() {
            return;
        }
        self.tree_sel = Some(TreeSel::Pattern(pi));
        self.scope = Scope::Pattern(pi);
        self.selected = None;
        self.selected_split = None;
        self.selected_section = None;
        self.fit_view();
        let name = self.project.patterns[pi].name.clone();
        self.status = format!("Editing pattern {name}.");
    }

    fn create_track(&mut self, instrument: &str) {
        if !self
            .project
            .instruments
            .iter()
            .any(|i| i.name == instrument)
        {
            self.project.instruments.push(Instrument {
                name: instrument.to_owned(),
            });
        }
        let n = self
            .project
            .tracks
            .iter()
            .filter(|t| t.instrument == instrument)
            .count()
            + 1;
        let name = format!("Track {n}");
        self.project.tracks.push(Track {
            name: name.clone(),
            instrument: instrument.to_owned(),
            patterns: Vec::new(),
        });
        let ti = self.project.tracks.len() - 1;
        self.tree_sel = Some(TreeSel::Track(ti));
        self.status = format!(
            "Created {name} on {instrument}. Add a pattern with the blank pattern row."
        );
    }

    fn create_pattern(&mut self, ti: usize) {
        let Some(track) = self.project.tracks.get(ti).cloned() else {
            return;
        };
        let n = track.patterns.len() + 1;
        let name = format!("Pattern {n}");
        let mut pat = Pattern::new(name.clone(), 4.0);
        pat.splits = vec![Split {
            x: 0.0,
            instrument: track.instrument.clone(),
            retrigger: true,
        }];
        let pi = self.project.patterns.len();
        self.project.patterns.push(pat);
        if let Some(t) = self.project.tracks.get_mut(ti) {
            t.patterns.push(pi);
        }
        self.open_pattern(pi);
        self.status = format!("Added {name} to {}.", track.name);
    }

    fn apply_tree_action(&mut self, action: TreeAction) {
        match action {
            TreeAction::Select(sel) => match sel {
                TreeSel::Pattern(pi) => self.open_pattern(pi),
                other => self.tree_sel = Some(other),
            },
            TreeAction::Plug(name) => {
                if !self.project.instruments.iter().any(|i| i.name == name) {
                    self.project.instruments.push(Instrument {
                        name: name.clone(),
                    });
                }
                self.tree_sel = Some(TreeSel::Instrument(name.clone()));
                self.status = format!(
                    "Plugged in instrument '{name}'. Right-click it to create a track."
                );
            }
            TreeAction::NewTrack(inst) => self.create_track(&inst),
            TreeAction::NewPattern(ti) => self.create_pattern(ti),
            TreeAction::OpenPattern(pi) => self.open_pattern(pi),
            TreeAction::DuplicatePattern(pi) => {
                if let Some(pat) = self.project.patterns.get(pi).cloned() {
                    let mut copy = pat;
                    copy.name = format!("{} copy", copy.name);
                    let ni = self.project.patterns.len();
                    self.project.patterns.push(copy);
                    if let Some(ti) =
                        self.project.tracks.iter().position(|t| t.patterns.contains(&pi))
                    {
                        let slots = &mut self.project.tracks[ti].patterns;
                        let pos = slots
                            .iter()
                            .position(|&p| p == pi)
                            .unwrap_or(slots.len().saturating_sub(1));
                        slots.insert(pos + 1, ni);
                    }
                    self.open_pattern(ni);
                    self.status = "Duplicated pattern.".to_owned();
                }
            }
            TreeAction::DeletePattern(pi) => self.delete_pattern(pi),
            TreeAction::DeleteTrack(ti) => {
                if ti < self.project.tracks.len() {
                    let tr = self.project.tracks.remove(ti);
                    match self.tree_sel.clone() {
                        Some(TreeSel::Track(k)) if k == ti => {
                            self.tree_sel = Some(TreeSel::Instrument(tr.instrument.clone()));
                        }
                        Some(TreeSel::Track(k)) if k > ti => {
                            self.tree_sel = Some(TreeSel::Track(k - 1));
                        }
                        _ => {}
                    }
                    self.status = format!(
                        "Deleted track '{}'. Its patterns stay in the project.",
                        tr.name
                    );
                }
            }
            TreeAction::DeleteInstrument(name) => {
                if self.project.tracks.iter().any(|t| t.instrument == name) {
                    self.status = format!(
                        "Tracks still use '{name}'. Delete those tracks first."
                    );
                } else if let Some(ii) =
                    self.project.instruments.iter().position(|i| i.name == name)
                {
                    self.project.instruments.remove(ii);
                    self.tree_sel = None;
                    self.status = format!("Removed instrument '{name}'.");
                }
            }
        }
    }

    // ── undo / redo ────────────────────────────────────────────────────

    fn after_history(&mut self) {
        self.pending_undo = None;
        if let Scope::Pattern(i) = self.scope {
            if i >= self.project.patterns.len() {
                self.scope = Scope::Shape;
                self.selected = None;
            }
        }
        let n = self.active_curves()[self.active_property.index()].points.len();
        if self.selected.is_some_and(|i| i >= n) {
            self.selected = None;
        }
        if self.selected_instance.is_some_and(|i| i >= self.project.instances.len()) {
            self.selected_instance = None;
        }
        if self.selected_section.is_some_and(|i| i >= self.project.sections.len()) {
            self.selected_section = None;
        }
        match &self.tree_sel {
            Some(TreeSel::Track(ti)) if *ti >= self.project.tracks.len() => self.tree_sel = None,
            Some(TreeSel::Pattern(pi)) if *pi >= self.project.patterns.len() => self.tree_sel = None,
            Some(TreeSel::Instrument(n))
                if !self.project.instruments.iter().any(|i| &i.name == n) =>
            {
                self.tree_sel = None;
            }
            _ => {}
        }
    }

    fn undo(&mut self) {
        let before = if let Some(pending) = self.pending_undo.take() {
            Some(pending)
        } else {
            self.undo_stack.pop()
        };
        let Some(before) = before else {
            self.status = "Nothing to undo.".to_owned();
            return;
        };
        let current = std::mem::replace(&mut self.project, before);
        self.redo_stack.push(current);
        self.last_snapshot = self.project.clone();
        self.after_history();
        self.status = "Undo.".to_owned();
    }

    fn redo(&mut self) {
        let Some(next) = self.redo_stack.pop() else {
            self.status = "Nothing to redo.".to_owned();
            return;
        };
        let current = std::mem::replace(&mut self.project, next);
        self.undo_stack.push(current);
        self.last_snapshot = self.project.clone();
        self.after_history();
        self.status = "Redo.".to_owned();
    }

    /// Turn every finished edit (including drags and text edits) into one undo step.
    fn commit_undo(&mut self, ctx: &egui::Context) {
        if self.project == self.last_snapshot {
            return;
        }
        let in_progress = ctx.input(|i| {
            i.pointer.any_down()
                || i.events.iter().any(|e| {
                    matches!(e, egui::Event::Text(_) | egui::Event::Key { pressed: true, .. })
                })
        });
        if in_progress {
            if self.pending_undo.is_none() {
                self.pending_undo = Some(self.last_snapshot.clone());
            }
        } else {
            let before = self
                .pending_undo
                .take()
                .unwrap_or_else(|| self.last_snapshot.clone());
            self.undo_stack.push(before);
            if self.undo_stack.len() > 128 {
                self.undo_stack.remove(0);
            }
            self.redo_stack.clear();
            self.last_snapshot = self.project.clone();
        }
    }

    // ── drawing: static layers ─────────────────────────────────────────

    fn draw_grid(&self, ui: &mut egui::Ui, plot: Rect, bars: usize) {
        let painter = ui.painter_at(plot.expand2(Vec2::new(70.0, 40.0)));
        let grid = Color32::from_rgb(42, 49, 56);
        let sub_col = Color32::from_rgb(33, 39, 45);
        let beat_col = Color32::from_rgb(62, 72, 83);
        let bar = Color32::from_rgb(96, 110, 126);
        let ruler_bg = Color32::from_rgb(20, 24, 28);
        let text = Color32::from_rgb(150, 163, 174);
        let ruler_text = Color32::from_rgb(205, 216, 226);

        let bars = bars.max(1);
        let bar_px = plot.width() / (bars as f32 * self.view_span());
        let beat_px = bar_px / 4.0;
        let ruler_top = plot.top() - 26.0;

        // Measure bands: every other bar is a little lighter, and the bar under
        // the playhead is warm, so measures are easy to count at a glance.
        let cur_bar = (self.playhead_t * bars as f32).floor() as usize;
        for b in 0..bars {
            let x0 = self
                .norm_to_x(plot, b as f32 / bars as f32)
                .max(plot.left());
            let x1 = self
                .norm_to_x(plot, (b + 1) as f32 / bars as f32)
                .min(plot.right());
            if x1 <= x0 {
                continue;
            }
            let fill = if b == cur_bar {
                Some(Color32::from_rgba_unmultiplied(255, 220, 120, 12))
            } else if b % 2 == 1 {
                Some(Color32::from_rgba_unmultiplied(255, 255, 255, 8))
            } else {
                None
            };
            if let Some(c) = fill {
                painter.rect_filled(
                    Rect::from_min_max(Pos2::new(x0, plot.top()), Pos2::new(x1, plot.bottom())),
                    0.0,
                    c,
                );
            }
        }

        // 16th-note lines, only when they are far enough apart to read.
        if beat_px >= 36.0 {
            for b in 0..bars {
                for beat in 0..4 {
                    for sub in 1..4 {
                        let t = (b as f32
                            + beat as f32 / 4.0
                            + sub as f32 / 16.0)
                            / bars as f32;
                        let x = self.norm_to_x(plot, t);
                        if x < plot.left() || x > plot.right() {
                            continue;
                        }
                        painter.line_segment(
                            [Pos2::new(x, plot.top()), Pos2::new(x, plot.bottom())],
                            Stroke::new(1.0_f32, sub_col),
                        );
                    }
                }
            }
        }

        // Horizontal note lines.
        let note_names = ["C6", "B5", "A5", "G5", "F5", "E5", "D5", "C5", "C4"];
        for i in 0..=8 {
            let t = i as f32 / 8.0;
            let y = plot.top() + t * plot.height();
            painter.line_segment(
                [Pos2::new(plot.left(), y), Pos2::new(plot.right(), y)],
                Stroke::new(1.0_f32, grid),
            );
            painter.text(
                Pos2::new(plot.left() - 38.0, y - 7.0),
                egui::Align2::LEFT_TOP,
                note_names[i],
                egui::FontId::proportional(10.0),
                text,
            );
        }

        // Ruler strip above the plot: bar numbers, beat ticks, bar lines.
        painter.rect_filled(
            Rect::from_min_max(
                Pos2::new(plot.left(), ruler_top),
                Pos2::new(plot.right(), plot.top() - 1.0),
            ),
            0.0,
            ruler_bg,
        );
        painter.line_segment(
            [
                Pos2::new(plot.left(), plot.top() - 1.0),
                Pos2::new(plot.right(), plot.top() - 1.0),
            ],
            Stroke::new(1.0_f32, bar),
        );
        let mut last_label_x = f32::NEG_INFINITY;
        for b in 0..=bars {
            let x = self.norm_to_x(plot, b as f32 / bars as f32);
            if x < plot.left() - 1.0 || x > plot.right() + 1.0 {
                continue;
            }
            // Bar line runs through the ruler and the plot.
            painter.line_segment(
                [Pos2::new(x, ruler_top), Pos2::new(x, plot.bottom())],
                Stroke::new(1.3_f32, bar),
            );
            if x - last_label_x >= 20.0 {
                painter.text(
                    Pos2::new(x + 4.0, ruler_top + 3.0),
                    egui::Align2::LEFT_TOP,
                    format!("{}", b + 1),
                    egui::FontId::proportional(11.5),
                    ruler_text,
                );
                last_label_x = x;
            }
            // Bottom labels stay as before for quick measure reading.
            if x >= plot.left() && x <= plot.right() {
                painter.text(
                    Pos2::new(x + 4.0, plot.bottom() + 4.0),
                    egui::Align2::LEFT_TOP,
                    format!("{}", b + 1),
                    egui::FontId::proportional(11.0),
                    text,
                );
            }
            if b < bars && beat_px >= 9.0 {
                for beat in 1..4 {
                    let beat_x =
                        self.norm_to_x(plot, (b as f32 + beat as f32 / 4.0) / bars as f32);
                    if beat_x < plot.left() || beat_x > plot.right() {
                        continue;
                    }
                    // Beat line: clearer than the grid, weaker than a bar line.
                    painter.line_segment(
                        [Pos2::new(beat_x, plot.top()), Pos2::new(beat_x, plot.bottom())],
                        Stroke::new(1.0_f32, beat_col),
                    );
                    // Beat tick on the ruler.
                    painter.line_segment(
                        [Pos2::new(beat_x, plot.top() - 8.0), Pos2::new(beat_x, plot.top() - 2.0)],
                        Stroke::new(1.2_f32, beat_col),
                    );
                }
            }
        }
    }

    fn draw_waveform(&self, ui: &mut egui::Ui, plot: Rect) {
        if !self.show_waveform || !matches!(self.scope, Scope::Shape) {
            return;
        }
        let painter = ui.painter_at(plot);
        let mid = plot.center().y;
        let amp = plot.height() * 0.36;

        if let Some(audio) = &self.loaded {
            let n = audio.waveform_min.len().max(1);
            let color = Color32::from_rgba_unmultiplied(126, 160, 122, 70);
            for i in 0..n {
                let t0 = i as f32 / n as f32;
                let t1 = (i + 1) as f32 / n as f32;
                let x0 = self.norm_to_x(plot, t0);
                let x1 = self.norm_to_x(plot, t1);
                if x1 < plot.left() || x0 > plot.right() {
                    continue;
                }
                let x0 = x0.max(plot.left());
                let x1 = x1.min(plot.right());
                let y0 = mid - audio.waveform_max[i] * amp;
                let y1 = mid - audio.waveform_min[i] * amp;
                painter.rect_filled(
                    Rect::from_min_max(
                        Pos2::new(x0, y0.min(y1)),
                        Pos2::new(x1.max(x0 + 1.0), y0.max(y1)),
                    ),
                    0.0,
                    color,
                );
            }
            painter.text(
                Pos2::new(plot.left() + 6.0, plot.top() + 6.0),
                egui::Align2::LEFT_TOP,
                format!(
                    "waveform: {}",
                    audio
                        .path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("audio")
                ),
                egui::FontId::proportional(10.0),
                Color32::from_rgba_unmultiplied(170, 190, 170, 170),
            );
        } else {
            // placeholder
            let n = 400;
            let span = self.view_span();
            let mut pts = Vec::with_capacity(n);
            for i in 0..n {
                let t = self.view_start + (i as f32 / (n - 1) as f32) * span;
                let a = 18.0
                    + 22.0 * (t * std::f32::consts::PI * 1.2).sin()
                    + 8.0 * (t * std::f32::consts::PI * 9.0).sin();
                let y = mid
                    + (t * std::f32::consts::PI * 56.0).sin()
                        * a
                        * (0.45 + 0.55 * (t * std::f32::consts::PI * 2.0).sin());
                let x = self.norm_to_x(plot, t);
                pts.push(Pos2::new(x, y.clamp(plot.top() + 8.0, plot.bottom() - 8.0)));
            }
            painter.add(egui::Shape::line(
                pts,
                Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(126, 139, 122, 70)),
            ));
            painter.text(
                Pos2::new(plot.left() + 6.0, plot.top() + 6.0),
                egui::Align2::LEFT_TOP,
                "faint waveform/context behind (load audio to replace)",
                egui::FontId::proportional(10.0),
                Color32::from_rgba_unmultiplied(150, 163, 174, 140),
            );
        }
    }

    /// Active curve drawn per slice: solid in the instrument colour, or dashed
    /// white for silence. The shape runs through silence, it is only not played.
    fn draw_sliced_curve(&self, painter: &egui::Painter, plot: Rect, curve: &Curve, bars: f32) {
        let splits = self.active_splits().clone();
        if splits.is_empty() {
            let samples = self.curve_polyline(plot, curve);
            let [r, g, b] = self.active_property.rgb();
            painter.add(egui::Shape::line(
                samples,
                Stroke::new(2.5_f32, Color32::from_rgb(r, g, b)),
            ));
            return;
        }
        for (i, s) in splits.iter().enumerate() {
            let x0 = s.x;
            let x1 = splits.get(i + 1).map(|n| n.x).unwrap_or(1.0);
            if x1 <= x0 + 1e-5 {
                continue;
            }
            let n = (((x1 - x0) * 420.0).ceil() as usize).max(2);
            let mut pts = Vec::with_capacity(n + 1);
            for k in 0..=n {
                let x = x0 + (x1 - x0) * (k as f32 / n as f32);
                let y = curve.eval(x, bars).clamp(0.0, 1.0);
                pts.push(self.norm_to_pos(plot, x, y));
            }
            if s.is_silence() {
                draw_dashed_polyline(
                    painter,
                    &pts,
                    Stroke::new(2.0_f32, Color32::from_rgb(240, 243, 246)),
                );
            } else {
                let color = instrument_color(&s.instrument);
                painter.add(egui::Shape::line(pts, Stroke::new(2.5_f32, color)));
            }
        }
    }

    // ── drawing: splits ────────────────────────────────────────────────

    fn draw_splits(&mut self, ui: &mut egui::Ui, plot: Rect) {
        let painter = ui.painter_at(plot.expand(14.0));
        let splits = self.active_splits().clone();
        let bars = self.scope_bars();
        let span = self.view_span();
        let white = Color32::from_rgb(240, 243, 246);
        let curve = self.active_curves()[self.active_property.index()].clone();
        // Split line shape: the edge node sits this far above the curve, and the
        // line ends this far below the curve.
        const HANDLE_LIFT: f32 = 28.0;
        const TICK_DROP: f32 = 8.0;
        let mut remove: Option<usize> = None;
        if let Some(sel) = self.selected_split {
            if sel >= splits.len() {
                self.selected_split = None;
            }
        }
        for (i, s) in splits.iter().enumerate() {
            let x = self.norm_to_pos(plot, s.x, 0.0).x;
            if x < plot.left() - 12.0 || x > plot.right() + 12.0 {
                continue;
            }
            let slice_color = instrument_color(&s.instrument);
            // Split marker: a short vertical line that crosses the curve, a little
            // below it and farther above it. The edge node sits on top of the line.
            let y_norm = curve.eval(s.x, bars).clamp(0.0, 1.0);
            let curve_y = self.norm_to_pos(plot, s.x, y_norm).y;
            let marker_top = (curve_y - HANDLE_LIFT).max(plot.top() + 4.0);
            let marker_bottom = (curve_y + TICK_DROP).min(plot.bottom() - 2.0);
            // Grab strip: left-drag moves the split, left click selects it,
            // middle click removes it.
            let strip = Rect::from_min_max(
                Pos2::new(x - 6.0, marker_top - 8.0),
                Pos2::new(x + 6.0, marker_bottom + 4.0),
            );
            let resp = ui.interact(strip, ui.id().with(("split", i)), Sense::click_and_drag());
            let selected = self.selected_split == Some(i);
            if resp.drag_started_by(egui::PointerButton::Primary) {
                if i == 0 {
                    self.status = "The first split stays at the start of the pattern.".to_owned();
                } else {
                    self.drag_raw_x = Some(s.x);
                }
            }
            if resp.dragged_by(egui::PointerButton::Primary) && i > 0 {
                let d = resp.drag_delta();
                let lo = splits[i - 1].x;
                let hi = splits.get(i + 1).map(|n| n.x).unwrap_or(1.0);
                let raw = self.drag_raw_x.get_or_insert(s.x);
                *raw = (*raw + d.x / plot.width() * span).clamp(lo + 1e-4, hi - 1e-4);
                let mut nx = *raw;
                if self.snap {
                    let step = 0.25 / bars;
                    nx = ((nx / step).round() * step).clamp(lo + 1e-4, hi - 1e-4);
                }
                nx = nx.clamp(0.0, 1.0);
                if let Some(sm) = self.active_splits_mut().get_mut(i) {
                    sm.x = nx;
                }
                self.status = format!("Split {} at bar {:.2}.", i + 1, nx * bars + 1.0);
            }
            if resp.drag_stopped_by(egui::PointerButton::Primary) {
                self.drag_raw_x = None;
            }
            if resp.clicked() {
                self.selected_split = Some(i);
                self.status = if s.is_silence() {
                    format!("Split {} at bar {:.2}: silence.", i + 1, s.x * bars + 1.0)
                } else {
                    format!("Split {} at bar {:.2}: {}.", i + 1, s.x * bars + 1.0, s.instrument)
                };
            }
            if resp.clicked_by(egui::PointerButton::Middle) {
                if i == 0 {
                    self.status = "The first split stays at the start of the pattern.".to_owned();
                } else {
                    remove = Some(i);
                }
            }
            let hovered = resp.hovered();
            // Short split line: white at the curve, fading to the instrument
            // colour at the edge node on top. It crosses the curve a little.
            let steps = 8;
            for k in 0..steps {
                let t0 = k as f32 / steps as f32;
                let t1 = (k + 1) as f32 / steps as f32;
                // t = 0 at the header (instrument colour), t = 1 at the curve (white).
                let c = lerp_color(slice_color, white, (t0 + t1) * 0.5);
                painter.line_segment(
                    [
                        Pos2::new(x, marker_top + t0 * (marker_bottom - marker_top)),
                        Pos2::new(x, marker_top + t1 * (marker_bottom - marker_top)),
                    ],
                    Stroke::new(
                        if hovered || selected { 2.0_f32 } else { 1.6_f32 },
                        if hovered || selected {
                            c
                        } else {
                            Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), 225)
                        },
                    ),
                );
            }
            // Coloured node on top of the line: the owner of the slice that starts here.
            let handle_pos = Pos2::new(x, marker_top);
            painter.circle_filled(handle_pos, 5.5, slice_color);
            painter.circle_stroke(
                handle_pos,
                if selected { 7.0 } else { 5.5 },
                Stroke::new(
                    if selected { 2.0_f32 } else { 1.5_f32 },
                    if selected {
                        Color32::from_rgb(255, 235, 170)
                    } else {
                        white
                    },
                ),
            );
            // The edge node connects to the next split's edge node with a dotted
            // line that follows the curve. The two splits bound one slice. A middle
            // node on that line shifts the whole slice; the name (header) sits
            // above the middle node.
            let name = if s.is_silence() {
                "silence".to_owned()
            } else {
                s.instrument.clone()
            };
            let font = egui::FontId::proportional(14.0);
            let label_color = lerp_color(slice_color, white, 0.45);
            if let Some(next_split) = splits.get(i + 1) {
                let next_x = self.norm_to_pos(plot, next_split.x, 0.0).x;
                let y_at = |sx: f32| -> f32 {
                    let xn = ((sx - plot.left()) / plot.width()).clamp(0.0, 1.0);
                    let cy = self
                        .norm_to_pos(plot, xn, curve.eval(xn, bars).clamp(0.0, 1.0))
                        .y;
                    (cy - HANDLE_LIFT).max(plot.top() + 4.0)
                };
                let x0 = x.max(plot.left() - 4.0);
                let x1 = next_x.min(plot.right() + 4.0);
                if x1 - x0 > 2.0 {
                    let n = (((x1 - x0) / 6.0).ceil() as usize).clamp(2, 400);
                    let mut dots = Vec::with_capacity(n + 1);
                    for k in 0..=n {
                        let sx = x0 + (x1 - x0) * (k as f32 / n as f32);
                        dots.push(Pos2::new(sx, y_at(sx)));
                    }
                    draw_dotted_polyline(
                        &painter,
                        &dots,
                        Stroke::new(
                            2.0_f32,
                            Color32::from_rgba_unmultiplied(
                                slice_color.r(),
                                slice_color.g(),
                                slice_color.b(),
                                230,
                            ),
                        ),
                    );
                }
                // Middle node: drag shifts both splits of this slice together.
                let mid_x = (x + next_x) * 0.5;
                let mid_y = y_at(mid_x);
                let mid_pos = Pos2::new(mid_x, mid_y);
                let mid_rect = Rect::from_center_size(mid_pos, Vec2::splat(18.0));
                let mid_resp = ui.interact(
                    mid_rect,
                    ui.id().with(("slice_mid", i)),
                    Sense::click_and_drag(),
                );
                let slice_selected = self.selected_split == Some(i);
                if mid_resp.drag_started_by(egui::PointerButton::Primary) {
                    if i == 0 {
                        self.status = "The first split stays at the start. Drag the edge nodes to resize this slice.".to_owned();
                        self.slice_drag_raw = None;
                    } else {
                        self.slice_drag_raw = Some(s.x);
                    }
                }
                if mid_resp.dragged_by(egui::PointerButton::Primary)
                    && i > 0
                    && self.slice_drag_raw.is_some()
                {
                    let d = mid_resp.drag_delta();
                    let width = splits[i + 1].x - splits[i].x;
                    let lo = splits[i - 1].x + 1e-4;
                    let hi = splits.get(i + 2).map(|n| n.x).unwrap_or(1.0);
                    let max_left = (hi - width - 1e-4).max(lo);
                    let raw = self.slice_drag_raw.get_or_insert(splits[i].x);
                    *raw = (*raw + d.x / plot.width() * span).clamp(lo, max_left);
                    let mut nx = *raw;
                    if self.snap {
                        let step = 0.25 / bars;
                        nx = ((nx / step).round() * step).clamp(lo, max_left);
                    }
                    let splits_mut = self.active_splits_mut();
                    if i + 1 < splits_mut.len() {
                        splits_mut[i].x = nx;
                        splits_mut[i + 1].x = (nx + width).min(1.0);
                    }
                    self.selected_split = Some(i);
                    self.status = format!(
                        "Slice {} moved to bar {:.2}.",
                        i + 1,
                        nx * bars + 1.0
                    );
                }
                if mid_resp.drag_stopped_by(egui::PointerButton::Primary) {
                    self.slice_drag_raw = None;
                }
                if mid_resp.clicked() {
                    self.selected_split = Some(i);
                    self.status = if s.is_silence() {
                        format!("Slice {}: silence (bar {:.2}).", i + 1, s.x * bars + 1.0)
                    } else {
                        format!(
                            "Slice {}: {} (bar {:.2}).",
                            i + 1,
                            s.instrument,
                            s.x * bars + 1.0
                        )
                    };
                }
                let mid_hot = mid_resp.hovered() || mid_resp.dragged();
                let mr = if mid_hot || slice_selected { 6.0_f32 } else { 4.6_f32 };
                painter.circle_filled(mid_pos, mr, slice_color);
                painter.circle_stroke(
                    mid_pos,
                    mr,
                    Stroke::new(
                        if mid_hot || slice_selected { 2.0_f32 } else { 1.3_f32 },
                        if slice_selected {
                            Color32::from_rgb(255, 235, 170)
                        } else {
                            white
                        },
                    ),
                );
                // Header above the middle node.
                let text_w = ui.fonts(|f| {
                    f.layout_no_wrap(name.clone(), font.clone(), label_color)
                        .size()
                        .x
                });
                let slice_left = x.max(plot.left());
                let slice_right = next_x.min(plot.right());
                if text_w + 8.0 <= slice_right - slice_left || slice_selected {
                    let tx = mid_x.clamp(
                        plot.left() + text_w * 0.5 + 2.0,
                        plot.right() - text_w * 0.5 - 2.0,
                    );
                    painter.text(
                        Pos2::new(tx, mid_y - 11.0),
                        egui::Align2::CENTER_BOTTOM,
                        name,
                        font,
                        label_color,
                    );
                }
            } else {
                // Last slice (open to the end): name above the curve, no nodes.
                let left = x.max(plot.left());
                let right = plot.right();
                if right - left > 20.0 {
                    let mid_x = (left + right) * 0.5;
                    let xn = ((mid_x - plot.left()) / plot.width()).clamp(0.0, 1.0);
                    let mid_y = (self
                        .norm_to_pos(plot, xn, curve.eval(xn, bars).clamp(0.0, 1.0))
                        .y
                        - HANDLE_LIFT)
                        .max(plot.top() + 16.0);
                    let text_w = ui.fonts(|f| {
                        f.layout_no_wrap(name.clone(), font.clone(), label_color)
                            .size()
                            .x
                    });
                    if text_w + 8.0 <= right - left || selected {
                        let tx = mid_x.clamp(
                            plot.left() + text_w * 0.5 + 2.0,
                            plot.right() - text_w * 0.5 - 2.0,
                        );
                        painter.text(
                            Pos2::new(tx, mid_y),
                            egui::Align2::CENTER_BOTTOM,
                            name,
                            font,
                            label_color,
                        );
                    }
                }
            }
        }
        if let Some(i) = remove {
            let splits = self.active_splits_mut();
            if i < splits.len() {
                let x = splits.remove(i).x;
                self.status = format!("Removed split at bar {:.2}.", x * bars + 1.0);
            }
            self.selected_split = None;
        }
    }

    // ── drawing: curves ────────────────────────────────────────────────

    fn draw_curves(&mut self, ui: &mut egui::Ui, plot: Rect) {
        let bars = self.scope_bars();
        let bpm = self.project.bpm;
        let span = self.view_span();
        let active = self.active_property;
        let painter = ui.painter_at(plot.expand(10.0));

        let curves_snapshot: Vec<Curve> = Property::ALL
            .iter()
            .map(|&p| self.active_curves()[p.index()].clone())
            .collect();
        let cycles_snapshot: Vec<Cycle> = Property::ALL
            .iter()
            .map(|&p| self.active_cycles()[p.index()].clone())
            .collect();

        // Ghosts: non-active changed properties.
        for prop in Property::ALL {
            let show = prop != active && curves_snapshot[prop.index()].deviated;
            if !show {
                continue;
            }
            if prop == Property::Resonance {
                let cutoff = &curves_snapshot[Property::Cutoff.index()];
                let cutoff_samples = self.curve_polyline(plot, cutoff);
                draw_resonance_glow(&painter, &cutoff_samples, &curves_snapshot[prop.index()], bars, 0.4);
            } else {
                let samples = self.curve_polyline(plot, &curves_snapshot[prop.index()]);
                draw_property_shape(&painter, plot, prop, &samples, 0.35);
            }
        }

        let idx = active.index();
        let mut curve = curves_snapshot[idx].clone();
        let cycle = cycles_snapshot[idx].clone();

        // Active property in its own visual language.
        if active == Property::Resonance {
            let cutoff = &curves_snapshot[Property::Cutoff.index()];
            let cutoff_samples = self.curve_polyline(plot, cutoff);
            painter.add(egui::Shape::line(
                cutoff_samples.clone(),
                Stroke::new(1.5_f32, Color32::from_rgba_unmultiplied(190, 150, 255, 90)),
            ));
            draw_resonance_glow(&painter, &cutoff_samples, &curve, bars, 1.0);
        } else {
            if active == Property::Pan {
                let mid = plot.center().y;
                let [r, g, b] = active.rgb();
                painter.line_segment(
                    [Pos2::new(plot.left(), mid), Pos2::new(plot.right(), mid)],
                    Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(r, g, b, 70)),
                );
            }
            self.draw_sliced_curve(&painter, plot, &curve, bars);
        }

        // Procedural cycle preview (when not baked into points).
        if cycle.enabled && !curve.baked {
            let mod_samples = self.modulated_polyline(plot, &curve, &cycle, bars, bpm);
            let [r, g, b] = active.rgb();
            painter.add(egui::Shape::line(
                mod_samples,
                Stroke::new(1.5_f32, Color32::from_rgba_unmultiplied(r, g, b, 190)),
            ));
            painter.text(
                Pos2::new(plot.right() - 60.0, plot.bottom() - 18.0),
                egui::Align2::LEFT_TOP,
                format!("cycle ({})", cycle.mode.name()),
                egui::FontId::proportional(10.0),
                Color32::from_rgba_unmultiplied(r, g, b, 200),
            );
        }

        let n = curve.points.len();
        let mut changed = false;
        let mut remove_node: Option<usize> = None;
        for i in 0..n {
            let p = curve.points[i];
            let ppos = self.norm_to_pos(plot, p.x, p.y);
            let selected = self.selected == Some(i);
            if ppos.x < plot.left() - 16.0 || ppos.x > plot.right() + 16.0 {
                continue;
            }

            let pr = Rect::from_center_size(ppos, Vec2::splat(18.0));
            let resp = ui.interact(pr, ui.id().with(("pt", i)), Sense::click_and_drag());
            if resp.drag_started_by(egui::PointerButton::Primary) {
                self.drag_raw_x = Some(curve.points[i].x);
            }
            if resp.dragged_by(egui::PointerButton::Primary) {
                self.selected = Some(i);
                let d = resp.drag_delta();
                let raw = self.drag_raw_x.get_or_insert(curve.points[i].x);
                *raw = (*raw + d.x / plot.width() * span).clamp(0.0, 1.0);
                let mut nx = *raw;
                if self.snap && !resp.dragged_by(egui::PointerButton::Secondary) {
                    let step = 1.0 / (bars * 8.0);
                    nx = (nx / step).round() * step;
                }
                if i == 0 {
                    nx = 0.0;
                    *raw = 0.0;
                }
                if i + 1 == n {
                    nx = 1.0;
                    *raw = 1.0;
                }
                curve.points[i].x = nx.clamp(0.0, 1.0);
                curve.points[i].y =
                    (curve.points[i].y + d.y / plot.height()).clamp(0.0, 1.0);
                changed = true;
            }
            if resp.drag_stopped_by(egui::PointerButton::Primary) {
                self.drag_raw_x = None;
            }
            if resp.clicked() {
                self.selected = Some(i);
            }
            if resp.secondary_clicked() {
                remove_node = Some(i);
            }
            let node_r = if selected { 7.0_f32 } else { 6.0_f32 };
            painter.circle_filled(ppos, node_r, Color32::from_rgb(248, 250, 252));
            painter.circle_stroke(
                ppos,
                node_r,
                Stroke::new(
                    if selected { 2.0_f32 } else { 1.5_f32 },
                    if selected {
                        Color32::from_rgb(255, 235, 170)
                    } else {
                        Color32::from_rgb(20, 28, 34)
                    },
                ),
            );
        }

        // One grip per segment at the arc's middle; drag it up/down to set the
        // bend in radians per bar. No end handles, time only goes forward.
        for i in 0..n.saturating_sub(1) {
            let a = curve.points[i];
            let b = curve.points[i + 1];
            let limit = bend_limit(&a, &b, bars);
            let k = a.bend.clamp(-limit, limit);
            let (mx, my) = bend_point(&a, &b, bars, k, 0.5);
            let mpos = self.norm_to_pos(plot, mx, my);
            if mpos.x < plot.left() - 16.0 || mpos.x > plot.right() + 16.0 {
                continue;
            }
            let seg_selected = self.selected == Some(i);
            let r = Rect::from_center_size(mpos, Vec2::splat(16.0));
            let resp = ui.interact(r, ui.id().with(("bend", i)), Sense::click_and_drag());
            if resp.dragged_by(egui::PointerButton::Primary) && limit > 1e-4 {
                self.selected = Some(i);
                let d = resp.drag_delta();
                let chord = 2.0 / limit;
                let d_up = -d.y / plot.height();
                let new_k = (k + 8.0 * d_up / (chord * chord)).clamp(-limit, limit);
                curve.points[i].bend = new_k;
                changed = true;
            }
            if resp.clicked() {
                self.selected = Some(i);
            }
            // Right click on the grip straightens the segment.
            if resp.clicked_by(egui::PointerButton::Secondary) {
                curve.points[i].bend = 0.0;
                self.status = format!(
                    "Straightened {} segment {} -> {}.",
                    active.name(),
                    i + 1,
                    i + 2
                );
                changed = true;
            }
            let (inst, _, _) = self.slice_at((a.x + b.x) * 0.5);
            let base = instrument_color(&inst);
            let color = if seg_selected || resp.hovered() {
                Color32::from_rgb(
                    (base.r() as u16 + 50).min(255) as u8,
                    (base.g() as u16 + 50).min(255) as u8,
                    (base.b() as u16 + 50).min(255) as u8,
                )
            } else {
                base
            };
            painter.add(egui::Shape::convex_polygon(
                vec![
                    Pos2::new(mpos.x, mpos.y - 6.0),
                    Pos2::new(mpos.x + 6.0, mpos.y),
                    Pos2::new(mpos.x, mpos.y + 6.0),
                    Pos2::new(mpos.x - 6.0, mpos.y),
                ],
                color,
                Stroke::new(1.5_f32, Color32::from_rgb(20, 28, 34)),
            ));
            if seg_selected || resp.hovered() {
                painter.text(
                    mpos + Vec2::new(10.0, -10.0),
                    egui::Align2::LEFT_BOTTOM,
                    format!("{:+.2} rad/bar", curve.points[i].bend),
                    egui::FontId::monospace(11.0),
                    color,
                );
            }
        }

        if let Some(i) = remove_node {
            if i == 0 || i + 1 >= n {
                self.status = "Endpoints stay; right-click a middle node to remove it.".to_owned();
            } else {
                let x = curve.points[i].x;
                curve.points.remove(i);
                curve.sort();
                self.selected = None;
                self.status = format!(
                    "Removed {} node at bar {:.2}.",
                    active.name(),
                    x * bars + 1.0
                );
                changed = true;
            }
        }

        if changed {
            curve.touch();
        }
        if ui.input(|i| i.pointer.any_released()) {
            if let Some(sel) = self.selected {
                let sx = curve.points.get(sel).map(|p| p.x).unwrap_or(0.0);
                curve.sort();
                self.selected = curve
                    .points
                    .iter()
                    .enumerate()
                    .min_by(|a, b| {
                        (a.1.x - sx)
                            .abs()
                            .partial_cmp(&(b.1.x - sx).abs())
                            .unwrap_or(std::cmp::Ordering::Equal)
                    })
                    .map(|(i, _)| i);
            } else {
                curve.sort();
            }
        }
        self.active_curves_mut()[idx] = curve;
    }

    fn draw_playhead(&mut self, ui: &mut egui::Ui, plot: Rect) {
        let x = self.norm_to_x(plot, self.playhead_t);
        if x < plot.left() - 10.0 || x > plot.right() + 10.0 {
            return;
        }
        let painter = ui.painter_at(Rect::from_min_max(
            Pos2::new(plot.left() - 10.0, plot.top() - 30.0),
            Pos2::new(plot.right() + 10.0, plot.bottom() + 20.0),
        ));
        let (pulse, downbeat) = self.beat_pulse();
        let accent = if downbeat {
            Color32::from_rgb(255, 214, 110)
        } else {
            Color32::from_rgb(255, 240, 200)
        };
        // Soft glow on the playhead line that grows on each beat, so the
        // metronome is visible while the song plays.
        if pulse > 0.01 {
            painter.line_segment(
                [Pos2::new(x, plot.top()), Pos2::new(x, plot.bottom())],
                Stroke::new(
                    6.0_f32 + 6.0 * pulse,
                    Color32::from_rgba_unmultiplied(
                        255,
                        220,
                        120,
                        (26.0 + 44.0 * pulse) as u8,
                    ),
                ),
            );
        }
        painter.line_segment(
            [Pos2::new(x, plot.top() + 2.0), Pos2::new(x, plot.bottom() + 16.0)],
            Stroke::new(
                1.8_f32,
                Color32::from_rgba_unmultiplied(255, 224, 130, (170.0 + 85.0 * pulse) as u8),
            ),
        );
        // Beat lamp on the ruler, brighter on beat 1.
        if self.speed != 0 {
            painter.circle_filled(
                Pos2::new(x, plot.top() - 14.0),
                9.0 + if downbeat { 6.0 * pulse } else { 4.0 * pulse },
                Color32::from_rgba_unmultiplied(
                    accent.r(),
                    accent.g(),
                    accent.b(),
                    (20.0 + 120.0 * pulse) as u8,
                ),
            );
        }
        // Playhead pointer in the ruler.
        let tip = plot.top() - 11.0;
        let base = plot.top() - 24.0;
        let half = 6.0 + 1.5 * pulse;
        let tri = vec![
            Pos2::new(x - half, base),
            Pos2::new(x + half, base),
            Pos2::new(x, tip),
        ];
        painter.add(egui::Shape::convex_polygon(
            tri,
            accent,
            Stroke::new(1.0_f32, Color32::from_rgb(24, 28, 32)),
        ));
        // Position tag beside the pointer ("3.2" = bar 3, beat 2).
        let bars = self.scope_bars().max(1.0);
        let bp = self.playhead_t * bars;
        let bar_no = bp.floor() as usize + 1;
        let beat_no = ((bp - bp.floor()) * 4.0).floor() as usize + 1;
        let tag = format!("{bar_no}.{beat_no}");
        let font = egui::FontId::proportional(10.0);
        let tag_w = ui.fonts(|f| {
            f.layout_no_wrap(tag.clone(), font.clone(), accent)
                .size()
                .x
        });
        let tx = if x + 12.0 + tag_w <= plot.right() {
            x + 10.0
        } else {
            x - tag_w - 10.0
        };
        painter.text(
            Pos2::new(tx, plot.top() - 25.0),
            egui::Align2::LEFT_TOP,
            tag,
            font,
            accent,
        );

        let handle =
            Rect::from_center_size(Pos2::new(x, plot.top() - 14.0), Vec2::new(22.0, 26.0));
        let resp = ui.interact(handle, ui.id().with("playhead"), Sense::drag());
        if resp.dragged() {
            if let Some(pos) = resp.interact_pointer_pos() {
                self.set_playhead(self.x_to_norm(plot, pos.x));
            }
        }
    }

    fn handle_canvas_input(&mut self, ui: &mut egui::Ui, plot: Rect) {
        // Wheel: Ctrl+wheel zooms, Shift+wheel or horizontal wheel pans. In Shape mode a
        // plain wheel over the plot pushes the wall of the slice under the pointer.
        if ui.rect_contains_pointer(plot) {
            let (scroll, shift, ctrl, pointer) = ui.input(|i| {
                (
                    i.raw_scroll_delta,
                    i.modifiers.shift,
                    i.modifiers.ctrl || i.modifiers.command,
                    i.pointer.hover_pos(),
                )
            });
            if scroll.y.abs() > 0.01 {
                if shift {
                    self.pan_by(-scroll.y / plot.width() * self.view_span());
                } else if ctrl {
                    if let Some(pos) = pointer {
                        let focus = self.x_to_norm(plot, pos.x);
                        let factor = if scroll.y > 0.0 { 0.85 } else { 1.18 };
                        self.zoom_at(focus, factor);
                    }
                } else if let Some(pos) = pointer {
                    if pos.y >= plot.top() + 12.0 {
                        self.wheel_push_split(plot, pos, scroll.y > 0.0);
                    }
                }
            } else if scroll.x.abs() > 0.01 {
                self.pan_by(scroll.x / plot.width() * self.view_span());
            }
        }

        // The ruler above the plot is part of the canvas for clicks and drags,
        // so a click on a bar number or a beat tick moves the playhead.
        let canvas = Rect::from_min_max(
            Pos2::new(plot.left(), plot.top() - 26.0),
            plot.max,
        );
        let resp = ui.interact(canvas, ui.id().with("canvas"), Sense::click_and_drag());
        // Right click on a curve straightens that segment.
        if resp.secondary_clicked() {
            if let Some(pos) = resp.interact_pointer_pos() {
                if pos.y >= plot.top() + 12.0 {
                    self.straighten_at(plot, pos);
                }
            }
        }
        // Middle click adds a split (splits themselves remove on middle click in draw_splits).
        if resp.clicked_by(egui::PointerButton::Middle) {
            if let Some(pos) = resp.interact_pointer_pos() {
                if pos.y >= plot.top() + 12.0 {
                    self.add_split_at(plot, pos);
                }
            }
        }
        // Left-drag on the curve body bends the segment under the press point.
        // Nodes, grips and split handles take their own drags first.
        if resp.drag_started_by(egui::PointerButton::Primary) {
            self.curve_drag = ui.input(|i| i.pointer.press_origin()).and_then(|origin| {
                if origin.y < plot.top() {
                    return None;
                }
                let prop = self.active_property;
                let bars = self.scope_bars();
                let curve = self.active_curves()[prop.index()].clone();
                self.nearest_segment(plot, &curve, bars, origin, 9.0)
            });
            if let Some(i) = self.curve_drag {
                self.selected = Some(i);
            }
        }
        if resp.dragged_by(egui::PointerButton::Primary) {
            if let Some(i) = self.curve_drag {
                let d = resp.drag_delta();
                let prop = self.active_property;
                let bars = self.scope_bars();
                let mut curve = self.active_curves()[prop.index()].clone();
                if i + 1 < curve.points.len() {
                    let a = curve.points[i];
                    let b = curve.points[i + 1];
                    let limit = bend_limit(&a, &b, bars);
                    if limit > 1e-4 {
                        let chord = 2.0 / limit;
                        let k = a.bend.clamp(-limit, limit);
                        let d_up = -d.y / plot.height();
                        let new_k = (k + 8.0 * d_up / (chord * chord)).clamp(-limit, limit);
                        curve.points[i].bend = new_k;
                        curve.touch();
                        self.active_curves_mut()[prop.index()] = curve;
                        self.status = format!(
                            "{} segment {} -> {}: {:+.2} rad/bar.",
                            prop.name(),
                            i + 1,
                            i + 2,
                            new_k
                        );
                    }
                }
            }
        }
        if resp.drag_stopped_by(egui::PointerButton::Primary) {
            self.curve_drag = None;
        }
        if resp.double_clicked() {
            if let Some(pos) = resp.interact_pointer_pos() {
                if pos.y >= plot.top() {
                    self.add_point_at(plot, pos);
                } else {
                    let t = self.x_to_norm(plot, pos.x);
                    self.set_playhead(t);
                }
            }
        } else if resp.clicked() {
            if let Some(pos) = resp.interact_pointer_pos() {
                if pos.y <= plot.top() + 12.0 {
                    let t = self.x_to_norm(plot, pos.x);
                    self.set_playhead(t);
                    self.status = format!(
                        "Playhead: bar {:.2}",
                        t * self.scope_bars() + 1.0
                    );
                } else {
                    self.selected = None;
                    self.selected_instance = None;
                    self.selected_section = None;
                }
            }
        }
    }

    /// Create a split at normalized x in the current pattern (or song shape).
    fn commit_split(&mut self, x: f32) {
        let x = x.clamp(0.001, 0.999);
        let bars = self.scope_bars();
        if self.active_splits().iter().any(|s| (s.x - x).abs() < 0.004) {
            self.status = "A split already exists there.".to_owned();
            return;
        }
        let splits = self.active_splits_mut();
        splits.push(Split { x, instrument: DEFAULT_INSTRUMENT.to_owned(), retrigger: true });
        splits.sort_by(|a, b| a.x.partial_cmp(&b.x).unwrap_or(std::cmp::Ordering::Equal));
        self.selected_split = splits.iter().position(|s| (s.x - x).abs() < 1e-6);
        self.status = format!("Added split at bar {:.2}.", x * bars + 1.0);
    }

    /// Index of the curve segment nearest to screen `pos`, if within `max_px`.
    fn nearest_segment(
        &self,
        plot: Rect,
        curve: &Curve,
        bars: f32,
        pos: Pos2,
        max_px: f32,
    ) -> Option<usize> {
        let n = curve.points.len();
        if n < 2 {
            return None;
        }
        let mut best = max_px;
        let mut best_seg = None;
        for i in 0..n - 1 {
            let samples = bend_polyline(&[curve.points[i], curve.points[i + 1]], bars, 28);
            for w in samples.windows(2) {
                let p0 = self.norm_to_pos(plot, w[0].0, w[0].1);
                let p1 = self.norm_to_pos(plot, w[1].0, w[1].1);
                let d = segment_dist(pos, p0, p1);
                if d < best {
                    best = d;
                    best_seg = Some(i);
                }
            }
        }
        best_seg
    }

    /// Middle click on the grid or curve: add a split at the pointer time.
    fn add_split_at(&mut self, plot: Rect, pos: Pos2) {
        let bars = self.scope_bars();
        let mut x = self.x_to_norm(plot, pos.x);
        if self.snap {
            let step = 0.25 / bars;
            x = (x / step).round() * step;
        }
        let x = x.clamp(0.0, 1.0);
        if x <= 0.0 || x >= 1.0 {
            self.status = "A split needs to be inside the pattern.".to_owned();
            return;
        }
        self.commit_split(x);
    }

    /// Wheel between splits: grow the slice under the pointer by one grid step.
    /// Wheel up pushes the split on the left of the slice left; wheel down pushes
    /// the split on the right of the slice right. The slice ends are fixed walls.
    fn wheel_push_split(&mut self, plot: Rect, pos: Pos2, up: bool) {
        let bars = self.scope_bars();
        let step = 0.25 / bars; // one beat grid step
        let x = self.x_to_norm(plot, pos.x);
        let splits = self.active_splits().clone();
        // Find the slice [left split, right split] that holds x.
        let mut left: Option<usize> = None;
        let mut right: Option<usize> = None;
        for (i, s) in splits.iter().enumerate() {
            if s.x <= x {
                left = Some(i);
            } else if right.is_none() {
                right = Some(i);
            }
        }
        let (which, dir) = if up {
            match left {
                Some(i) => (i, -1.0_f32),
                None => {
                    self.status = "No split on the left to push.".to_owned();
                    return;
                }
            }
        } else {
            match right {
                Some(i) => (i, 1.0_f32),
                None => {
                    self.status = "No split on the right to push.".to_owned();
                    return;
                }
            }
        };
        let cur = splits[which].x;
        let g = cur / step;
        // Off grid: land on the nearest grid line in the push direction.
        let target = if (g - g.round()).abs() > 0.02 {
            (if dir > 0.0 { g.ceil() } else { g.floor() }) * step
        } else {
            (g.round() + dir) * step
        };
        let lo = if which > 0 { splits[which - 1].x } else { 0.0 };
        let hi = if which + 1 < splits.len() {
            splits[which + 1].x
        } else {
            1.0
        };
        if target <= lo + 1e-4 || target >= hi - 1e-4 {
            self.status = "Split cannot move past the next split or the pattern end.".to_owned();
            return;
        }
        self.active_splits_mut()[which].x = target;
        self.status = format!("Split {} at bar {:.2}.", which + 1, target * bars + 1.0);
    }

    /// Right click on a curve: straighten the nearest segment (bend = 0).
    fn straighten_at(&mut self, plot: Rect, pos: Pos2) {
        let prop = self.active_property;
        let bars = self.scope_bars();
        let mut curve = self.active_curves()[prop.index()].clone();
        let Some(i) = self.nearest_segment(plot, &curve, bars, pos, 9.0) else {
            return;
        };
        if effective_bend(&curve.points[i], &curve.points[i + 1], bars).abs() < 0.005 {
            self.status = "That segment is already straight.".to_owned();
            return;
        }
        curve.points[i].bend = 0.0;
        curve.touch();
        self.active_curves_mut()[prop.index()] = curve;
        self.status = format!(
            "Straightened {} segment {} -> {}.",
            prop.name(),
            i + 1,
            i + 2
        );
    }

    // ── inspector ──────────────────────────────────────────────────────

    fn instrument_tree(&mut self, ui: &mut egui::Ui) {
        let mut actions: Vec<TreeAction> = Vec::new();
        ui.horizontal(|ui| {
            ui.strong("Instruments");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let menu = ui.menu_button("+", |ui| {
                    ui.label(egui::RichText::new("Plug instrument into project").strong());
                    ui.separator();
                    let existing: Vec<String> =
                        self.project.instruments.iter().map(|i| i.name.clone()).collect();
                    for name in PLUG_INSTRUMENTS {
                        let installed = existing.iter().any(|e| e == name);
                        let btn = ui.add_enabled(!installed, egui::Button::new(*name));
                        if btn
                            .on_hover_text(if installed {
                                "Already in the project"
                            } else {
                                "Plug in this instrument"
                            })
                            .clicked()
                        {
                            actions.push(TreeAction::Plug((*name).to_owned()));
                            ui.close_menu();
                        }
                    }
                    ui.separator();
                    ui.small("Built-in names for now; the plugin scan is not wired yet.");
                });
                menu.response.on_hover_text("Plug instrument into project");
            });
        });
        ui.separator();

        if self.project.instruments.is_empty() {
            ui.small("No instruments yet. Press + to plug one in.");
        }
        let instruments = self.project.instruments.clone();
        let tracks = self.project.tracks.clone();
        let patterns = self.project.patterns.clone();
        let mut used_patterns: Vec<usize> = Vec::new();
        for inst in &instruments {
            let sel = matches!(&self.tree_sel, Some(TreeSel::Instrument(n)) if n == &inst.name);
            let resp = ui.selectable_label(sel, format!("▾ {}", inst.name));
            if resp.clicked() {
                actions.push(TreeAction::Select(TreeSel::Instrument(inst.name.clone())));
            }
            resp.context_menu(|ui| {
                if ui.button("Create new track").clicked() {
                    actions.push(TreeAction::NewTrack(inst.name.clone()));
                    ui.close_menu();
                }
                ui.separator();
                if ui.button("Remove from project").clicked() {
                    actions.push(TreeAction::DeleteInstrument(inst.name.clone()));
                    ui.close_menu();
                }
            });
            let inst_tracks: Vec<usize> = tracks
                .iter()
                .enumerate()
                .filter(|(_, t)| t.instrument == inst.name)
                .map(|(i, _)| i)
                .collect();
            if inst_tracks.is_empty() {
                ui.indent(("empty_inst", &inst.name), |ui| {
                    ui.small("  no tracks");
                });
            }
            for ti in inst_tracks {
                let track = &tracks[ti];
                ui.indent(("inst_tracks", &inst.name), |ui| {
                    let sel_t = self.tree_sel == Some(TreeSel::Track(ti));
                    let resp = ui.selectable_label(sel_t, format!("▾ {}", track.name));
                    if resp.clicked() {
                        actions.push(TreeAction::Select(TreeSel::Track(ti)));
                    }
                    resp.context_menu(|ui| {
                        if ui.button("Create new pattern").clicked() {
                            actions.push(TreeAction::NewPattern(ti));
                            ui.close_menu();
                        }
                        if ui.button("Track properties").clicked() {
                            actions.push(TreeAction::Select(TreeSel::Track(ti)));
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui.button("Delete track").clicked() {
                            actions.push(TreeAction::DeleteTrack(ti));
                            ui.close_menu();
                        }
                    });
                    ui.indent(("track_patterns", ti), |ui| {
                        for &pi in &track.patterns {
                            used_patterns.push(pi);
                            let pname = patterns
                                .get(pi)
                                .map(|p| p.name.clone())
                                .unwrap_or_else(|| "?".to_owned());
                            let sel_p = self.tree_sel == Some(TreeSel::Pattern(pi));
                            let resp = ui.selectable_label(sel_p, format!("▾ {pname}"));
                            if resp.clicked() {
                                actions.push(TreeAction::OpenPattern(pi));
                            }
                            resp.context_menu(|ui| {
                                if ui.button("Open in editor").clicked() {
                                    actions.push(TreeAction::OpenPattern(pi));
                                    ui.close_menu();
                                }
                                if ui.button("Duplicate").clicked() {
                                    actions.push(TreeAction::DuplicatePattern(pi));
                                    ui.close_menu();
                                }
                                ui.separator();
                                if ui.button("Delete").clicked() {
                                    actions.push(TreeAction::DeletePattern(pi));
                                    ui.close_menu();
                                }
                            });
                        }
                        let blank = ui.add(
                            egui::Button::new(
                                egui::RichText::new("+ blank pattern (loops last)").weak(),
                            )
                            .frame(false),
                        );
                        if blank
                            .on_hover_text(
                                "Click to add a pattern in the next slot. A blank slot loops the last pattern.",
                            )
                            .clicked()
                        {
                            actions.push(TreeAction::NewPattern(ti));
                        }
                    });
                });
            }
        }

        // Patterns that are not in any track (for example from older files).
        let orphans: Vec<usize> = (0..patterns.len())
            .filter(|pi| !used_patterns.contains(pi))
            .collect();
        if !orphans.is_empty() {
            ui.separator();
            ui.small("Patterns not in a track");
            for pi in orphans {
                let pname = &patterns[pi].name;
                let sel_p = self.tree_sel == Some(TreeSel::Pattern(pi));
                let resp = ui.selectable_label(sel_p, format!("▾ {pname}"));
                if resp.clicked() {
                    actions.push(TreeAction::OpenPattern(pi));
                }
                resp.context_menu(|ui| {
                    if ui.button("Open in editor").clicked() {
                        actions.push(TreeAction::OpenPattern(pi));
                        ui.close_menu();
                    }
                    if ui.button("Duplicate").clicked() {
                        actions.push(TreeAction::DuplicatePattern(pi));
                        ui.close_menu();
                    }
                    ui.separator();
                    if ui.button("Delete").clicked() {
                        actions.push(TreeAction::DeletePattern(pi));
                        ui.close_menu();
                    }
                });
            }
        }

        for action in actions {
            self.apply_tree_action(action);
        }
    }

    fn inspector_tree_selection(&mut self, ui: &mut egui::Ui) {
        let Some(sel) = self.tree_sel.clone() else {
            return;
        };
        match sel {
            TreeSel::Instrument(name) => {
                let Some(ii) = self
                    .project
                    .instruments
                    .iter()
                    .position(|i| i.name == name)
                else {
                    self.tree_sel = None;
                    return;
                };
                ui.label("Instrument");
                let mut rename: Option<String> = None;
                ui.horizontal(|ui| {
                    ui.label("name");
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut self.project.instruments[ii].name)
                            .desired_width(140.0),
                    );
                    if resp.has_focus() {
                        self.text_focus = true;
                    }
                    if resp.changed() {
                        let new = self.project.instruments[ii].name.trim().to_owned();
                        if !new.is_empty() && new != name {
                            rename = Some(new);
                        }
                    }
                });
                if let Some(new) = rename {
                    if !self.project.instruments.iter().any(|i| i.name == new) {
                        for t in &mut self.project.tracks {
                            if t.instrument == name {
                                t.instrument = new.clone();
                            }
                        }
                        self.tree_sel = Some(TreeSel::Instrument(new.clone()));
                        self.status = format!("Renamed instrument '{name}' to '{new}'.");
                    } else {
                        self.status = format!("Instrument '{new}' already exists.");
                    }
                }
                let current = self.project.instruments[ii].name.clone();
                let used = self
                    .project
                    .tracks
                    .iter()
                    .filter(|t| t.instrument == current)
                    .count();
                ui.small(format!("{used} track(s) use this instrument."));
                ui.small(
                    "Instrument settings (synth, sample, default chain) will live here once the host is wired.",
                );
                if ui.button("Create new track").clicked() {
                    self.create_track(&current);
                }
            }
            TreeSel::Track(ti) => {
                if ti >= self.project.tracks.len() {
                    self.tree_sel = None;
                    return;
                }
                ui.label("Track");
                ui.horizontal(|ui| {
                    ui.label("name");
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut self.project.tracks[ti].name)
                            .desired_width(140.0),
                    );
                    if resp.has_focus() {
                        self.text_focus = true;
                    }
                });
                let mut changed_inst = false;
                let inst_now = self.project.tracks[ti].instrument.clone();
                let names: Vec<String> = self
                    .project
                    .instruments
                    .iter()
                    .map(|i| i.name.clone())
                    .collect();
                ui.horizontal(|ui| {
                    ui.label("instrument");
                    egui::ComboBox::from_id_source("track_instrument")
                        .selected_text(inst_now.clone())
                        .show_ui(ui, |ui| {
                            for n in &names {
                                if ui.selectable_label(n == &inst_now, n).clicked()
                                    && n != &inst_now
                                {
                                    self.project.tracks[ti].instrument = n.clone();
                                    changed_inst = true;
                                }
                            }
                        });
                });
                if changed_inst {
                    let now = self.project.tracks[ti].instrument.clone();
                    self.status = format!("Track instrument set to '{now}'.");
                }
                ui.small("4/4. Track defaults and effect chain are copied into each new pattern.");
                let slots: Vec<(usize, String)> = self.project.tracks[ti]
                    .patterns
                    .iter()
                    .filter_map(|&pi| {
                        self.project
                            .patterns
                            .get(pi)
                            .map(|p| (pi, p.name.clone()))
                    })
                    .collect();
                ui.label(format!("Patterns ({})", slots.len()));
                for (pi, pname) in slots {
                    if ui.selectable_label(false, format!("  {pname}")).clicked() {
                        self.open_pattern(pi);
                    }
                }
                if ui.button("+ Create new pattern").clicked() {
                    self.create_pattern(ti);
                }
            }
            TreeSel::Pattern(pi) => {
                if pi >= self.project.patterns.len() {
                    self.tree_sel = None;
                    return;
                }
                ui.label("Pattern");
                let place = self
                    .project
                    .tracks
                    .iter()
                    .find_map(|t| {
                        t.patterns.iter().position(|&p| p == pi).map(|slot| {
                            format!("{} / {} / slot {}", t.instrument, t.name, slot + 1)
                        })
                    })
                    .unwrap_or_else(|| "not in a track".to_owned());
                ui.small(place);
                ui.small("Pattern settings are below under Edit scope.");
            }
        }
    }

    fn inspector(&mut self, ui: &mut egui::Ui) {
        ui.heading("Inspector");
        ui.label("Left-drag nodes, curve (bend), or split handles; double-click curve adds a node. Right-click node removes it, right-click curve straightens it. Middle-click adds/removes a split; wheel between splits pushes the wall of that slice (Ctrl+wheel zooms). One active property at a time; defaults stay hidden until changed.");
        ui.separator();

        // Project save / load.
        ui.label("Project (editor-native JSON)");
        ui.horizontal(|ui| {
            let resp = ui.add(
                egui::TextEdit::singleline(&mut self.project_path)
                    .desired_width(170.0)
                    .hint_text("shape-project.json"),
            );
            if resp.has_focus() {
                self.text_focus = true;
            }
            if ui.button("Save").clicked() {
                self.save_project();
            }
            if ui.button("Load").clicked() {
                self.load_project();
            }
        });
        ui.small(format!(
            "v{}  {} bars  {:.0} BPM  {} patterns  {} instances",
            FORMAT_VERSION,
            self.project.bars,
            self.project.bpm,
            self.project.patterns.len(),
            self.project.instances.len()
        ));
        ui.horizontal(|ui| {
            ui.label("BPM");
            ui.add(
                egui::DragValue::new(&mut self.project.bpm)
                    .clamp_range(30.0..=300.0)
                    .speed(0.2),
            );
            if matches!(self.scope, Scope::Shape) {
                ui.label("Bars");
                let mut bars = self.project.bars as i32;
                if ui
                    .add(egui::DragValue::new(&mut bars).clamp_range(1..=512))
                    .changed()
                {
                    self.project.bars = bars.clamp(1, 512) as usize;
                }
            }
        });
        ui.separator();

        // Selected tree item: instrument, track, or pattern settings.
        self.inspector_tree_selection(ui);
        ui.separator();

        // Audio.
        ui.label("Audio (decode + BPM analysis via circolate core)");
        ui.horizontal(|ui| {
            let resp = ui.add(
                egui::TextEdit::singleline(&mut self.audio_path)
                    .desired_width(180.0)
                    .hint_text("path/to/audio.ogg"),
            );
            if resp.has_focus() {
                self.text_focus = true;
            }
            if ui.button("Load").clicked() {
                let p = PathBuf::from(self.audio_path.trim());
                if !self.audio_path.trim().is_empty() {
                    self.load_audio(p);
                }
            }
        });
        if let Some(a) = &self.loaded {
            ui.small(format!("{} Hz  {:.2}s", a.rate, a.duration_s));
            let mut volume = self.audio.volume();
            if ui
                .add(egui::Slider::new(&mut volume, 0.0..=1.0).text("preview volume"))
                .changed()
            {
                self.audio.set_volume(volume);
            }
        }
        if let Some(e) = &self.audio.error {
            ui.small(format!("audio preview: {e}"));
        }
        ui.separator();

        // Transport: same keys as the player (Right = forward, Left = reverse,
        // Home = stop, Up/Down = volume, M = mute).
        ui.horizontal_wrapped(|ui| {
            if ui
                .button(if self.speed > 0 { "Pause" } else { "Play (Right)" })
                .on_hover_text("Right arrow: play forward. Press again to pause. Press fast again for 4x or 16x.")
                .clicked()
            {
                if self.speed > 0 {
                    self.pause_playback();
                } else {
                    self.last_dir = None;
                    self.handle_direction(true);
                }
            }
            if ui
                .button("Reverse (Left)")
                .on_hover_text("Left arrow: play reverse. Press again to pause. Press fast again for 4x or 16x.")
                .clicked()
            {
                if self.speed < 0 {
                    self.pause_playback();
                } else {
                    self.last_dir = None;
                    self.handle_direction(false);
                }
            }
            if ui
                .button("Stop (Home)")
                .on_hover_text("Home: stop and go back to the start")
                .clicked()
            {
                self.stop_playback();
                self.status = "Stopped at start.".to_owned();
            }
            ui.small(match self.speed {
                0 => "paused".to_owned(),
                s if s > 0 => format!("forward {s}x"),
                s => format!("reverse {}x", s.abs()),
            });
            if ui.button("vol -").on_hover_text("Down arrow").clicked() {
                self.step_volume(-0.05);
            }
            if ui.button("vol +").on_hover_text("Up arrow").clicked() {
                self.step_volume(0.05);
            }
            ui.small(format!(
                "{:.0}%{}",
                self.audio.volume() * 100.0,
                if self.audio.muted() { " (muted)" } else { "" }
            ));
            if ui
                .button(if self.audio.muted() { "unmute (M)" } else { "mute (M)" })
                .clicked()
            {
                self.toggle_mute();
            }
            if ui
                .add_enabled(!self.undo_stack.is_empty(), egui::Button::new("Undo"))
                .on_hover_text("Ctrl+Z")
                .clicked()
            {
                self.undo();
            }
            if ui
                .add_enabled(!self.redo_stack.is_empty(), egui::Button::new("Redo"))
                .on_hover_text("Ctrl+Shift+Z / Ctrl+Y")
                .clicked()
            {
                self.redo();
            }
            ui.checkbox(&mut self.snap, "snap");
            ui.checkbox(&mut self.show_waveform, "waveform");
        });
        let bars = self.scope_bars();
        let beat = self.playhead_t * bars * 4.0;
        let bar = (beat / 4.0).floor() as usize + 1;
        let beat_in_bar = (beat % 4.0).floor() as usize + 1;
        let tick = ((beat % 1.0) * 4.0).floor() as usize;
        let seconds = if matches!(self.scope, Scope::Shape) {
            self.current_seconds()
        } else {
            self.playhead_t * (bar.max(1) as f32 * 4.0) * 60.0 / self.project.bpm.max(1.0)
        };
        ui.monospace(format!(
            "pos {:03}.{}.{}  {:06.2}s  {:.1} BPM",
            bar, beat_in_bar, tick, seconds, self.project.bpm
        ));
        ui.horizontal_wrapped(|ui| {
            let focus = self.playhead_t;
            if ui.button("-").on_hover_text("Zoom out").clicked() {
                self.zoom_at(focus, 1.25);
            }
            if ui.button("+").on_hover_text("Zoom in").clicked() {
                self.zoom_at(focus, 0.8);
            }
            if ui.button("Fit").on_hover_text("Show the whole scope (0)").clicked() {
                self.fit_view();
            }
            if ui.button("Frame").on_hover_text("Frame the selection (F)").clicked() {
                self.frame_selection();
            }
            ui.small(format!(
                "bars {:.1}-{:.1} ({:.1}x)",
                self.view_start * bars + 1.0,
                self.view_end * bars + 1.0,
                1.0 / self.view_span()
            ));
        });

        self.inspector_shape(ui);

        ui.separator();
        ui.small("Notes: splits own the slices and their instruments; song-wide things belong on the measure event strip. Halotext import/export is still a next step.");
    }

    fn inspector_shape(&mut self, ui: &mut egui::Ui) {
        ui.separator();
        // Scope selector.
        ui.label("Edit scope");
        ui.horizontal_wrapped(|ui| {
            if ui
                .selectable_label(self.scope == Scope::Shape, "song shape")
                .clicked()
            {
                self.scope = Scope::Shape;
                self.tree_sel = None;
                self.selected = None;
                self.selected_section = None;
                self.fit_view();
            }
            for i in 0..self.project.patterns.len() {
                let name = self.project.patterns[i].name.clone();
                if ui
                    .selectable_label(self.scope == Scope::Pattern(i), name)
                    .clicked()
                {
                    self.scope = Scope::Pattern(i);
                    self.tree_sel = Some(TreeSel::Pattern(i));
                    self.selected = None;
                    self.selected_section = None;
                    self.fit_view();
                }
            }
        });
        if let Scope::Pattern(i) = self.scope {
            if i < self.project.patterns.len() {
                ui.horizontal_wrapped(|ui| {
                    ui.label("Pattern name");
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut self.project.patterns[i].name)
                            .desired_width(120.0),
                    );
                    if resp.has_focus() {
                        self.text_focus = true;
                    }
                    ui.label("bars");
                    ui.add(
                        egui::DragValue::new(&mut self.project.patterns[i].length_bars)
                            .clamp_range(1.0..=64.0)
                            .speed(0.25),
                    );
                });
                if ui.button("Delete pattern").clicked() {
                    self.delete_pattern(i);
                }
            }
        }

        // Property selector.
        ui.separator();
        ui.label("Property (one active; others are ghosts when changed)");
        let prop_info: Vec<(Property, bool, bool)> = Property::ALL
            .iter()
            .map(|&p| {
                let c = &self.active_curves()[p.index()];
                (p, c.deviated, c.baked)
            })
            .collect();
        ui.horizontal_wrapped(|ui| {
            for (prop, deviated, baked) in prop_info {
                let mut label = prop.name().to_owned();
                if deviated {
                    label.push_str(" •");
                }
                if baked {
                    label.push_str(" (baked)");
                }
                if ui
                    .selectable_label(self.active_property == prop, label)
                    .clicked()
                {
                    self.active_property = prop;
                    self.selected = None;
                }
            }
        });

        // Point readout + macros.
        if let Some(i) = self.selected {
            if let Some(p) = self.active_curves()[self.active_property.index()]
                .points
                .get(i)
            {
                let scope_bars = self.scope_bars();
                ui.small(format!(
                    "Selected point {}: bar {:.2}, value {:.2}",
                    i + 1,
                    p.x * scope_bars + 1.0,
                    1.0 - p.y
                ));
            }
        }

        // Bend number for the selected point's outgoing segment (rad/bar).
        let prop = self.active_property;
        if let Some(i) = self.selected {
            let bars = self.scope_bars();
            let pts = self.active_curves()[prop.index()].points.clone();
            if i + 1 < pts.len() {
                let a = pts[i];
                let b = pts[i + 1];
                let limit = bend_limit(&a, &b, bars);
                let mut k = a.bend.clamp(-limit, limit);
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!("Bend point {} -> {} (rad/bar)", i + 1, i + 2));
                    if ui
                        .add(egui::DragValue::new(&mut k).speed(0.01).max_decimals(2))
                        .changed()
                    {
                        let curve = &mut self.active_curves_mut()[prop.index()];
                        curve.points[i].bend = k.clamp(-limit, limit);
                        curve.touch();
                    }
                    if ui.button("Flip sign").clicked() {
                        let curve = &mut self.active_curves_mut()[prop.index()];
                        curve.points[i].bend = -curve.points[i].bend;
                        curve.touch();
                    }
                });
                ui.small(format!(
                    "limit ±{:.2} rad/bar (semicircle); positive bends up",
                    limit
                ));
            } else {
                ui.small(
                    "Bend lives on the segment after a point; select a point that has a next point.",
                );
            }
        } else {
            ui.small("Select a point or a diamond grip on the curve to edit its bend number.");
        }
        ui.horizontal_wrapped(|ui| {
            if self.active_property == Property::Pitch {
                if ui.button("Transpose -1").clicked() {
                    self.transpose(-1.0);
                }
                if ui.button("Transpose +1").clicked() {
                    self.transpose(1.0);
                }
            }
            if ui.button("Mirror contour").clicked() {
                self.mirror_contour();
            }
            if ui.button("Energy x0.8").clicked() {
                self.scale_energy(0.8);
            }
            if ui.button("Energy x1.25").clicked() {
                self.scale_energy(1.25);
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Fit to");
            ui.add(egui::DragValue::new(&mut self.fit_bars).clamp_range(1..=64));
            if ui.button("bars").clicked() {
                self.fit_to_bars(self.fit_bars as f32);
            }
            ui.label("Dup every");
            ui.add(egui::DragValue::new(&mut self.dup_bars).clamp_range(1..=32));
            if ui.button("bars").clicked() {
                self.duplicate_every(self.dup_bars as f32);
            }
        });
        ui.horizontal_wrapped(|ui| {
            if ui.button("Add point").clicked() {
                let prop = self.active_property;
                let bars = self.scope_bars();
                let mut curve = self.active_curves()[prop.index()].clone();
                curve.points.push(Point::new(0.5, prop.default_y()));
                curve.sort();
                curve.touch();
                self.active_curves_mut()[prop.index()] = curve;
                self.status = format!("Added {} point at bar {:.2}", prop.name(), bars * 0.5 + 1.0);
            }
            if ui.button("Reset curve").clicked() {
                self.reset_curve();
            }
        });

        // Cycles / modulation.
        ui.separator();
        let prop = self.active_property;
        let idx = prop.index();
        ui.label(format!("Cycles / modulation — {}", prop.name()));
        let mut cyc = self.active_cycles()[idx].clone();
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut cyc.enabled, "enabled");
            egui::ComboBox::from_id_source("cycle_mode")
                .selected_text(cyc.mode.name())
                .show_ui(ui, |ui| {
                    for m in CycleMode::ALL {
                        ui.selectable_value(&mut cyc.mode, m, m.name());
                    }
                });
            egui::ComboBox::from_id_source("cycle_unit")
                .selected_text(cyc.rate_unit.name())
                .show_ui(ui, |ui| {
                    for u in [RateUnit::Beats, RateUnit::Hz] {
                        ui.selectable_value(&mut cyc.rate_unit, u, u.name());
                    }
                });
        });
        if cyc.rate_unit != self.active_cycles()[idx].rate_unit {
            // Keep roughly the same speed when switching between beats and Hz.
            let bpm = self.project.bpm.max(1.0);
            cyc.rate_beats = match cyc.rate_unit {
                RateUnit::Hz => (bpm / (60.0 * cyc.rate_beats.max(0.01))).clamp(0.05, 20.0),
                RateUnit::Beats => (bpm / (60.0 * cyc.rate_beats.max(0.001))).clamp(0.25, 16.0),
            };
        }
        match cyc.rate_unit {
            RateUnit::Beats => {
                ui.add(egui::Slider::new(&mut cyc.rate_beats, 0.25..=16.0).text("rate (beats per cycle)"));
            }
            RateUnit::Hz => {
                ui.add(egui::Slider::new(&mut cyc.rate_beats, 0.05..=20.0).text("rate (Hz)"));
            }
        }
        ui.add(egui::Slider::new(&mut cyc.depth, 0.0..=0.5).text("depth"));
        ui.add(egui::Slider::new(&mut cyc.phase, 0.0..=1.0).text("phase"));
        ui.add(egui::Slider::new(&mut cyc.asymmetry, 0.05..=0.95).text("asymmetry"));
        ui.horizontal_wrapped(|ui| {
            let scope_bars = self.scope_bars();
            let mut use_end = cyc.end_bar.is_some();
            if ui.checkbox(&mut use_end, "end bar").changed() {
                cyc.end_bar = if use_end { Some(scope_bars) } else { None };
            }
            if let Some(end) = cyc.end_bar.as_mut() {
                ui.add(egui::DragValue::new(end).clamp_range(0.0..=scope_bars).speed(0.1));
            }
            ui.checkbox(&mut cyc.fade_out, "fade-out");
        });
        self.active_cycles_mut()[idx] = cyc.clone();
        let baked = self.active_curves()[idx].baked;
        ui.horizontal_wrapped(|ui| {
            if !baked {
                let can_bake = cyc.enabled;
                if ui
                    .add_enabled(can_bake, egui::Button::new("Bake to points"))
                    .clicked()
                {
                    let bars = self.scope_bars();
                    let bpm = self.project.bpm;
                    let name = self.active_property.name();
                    {
                        let curve = &mut self.active_curves_mut()[idx];
                        curve.bake(&cyc, bars, bpm);
                    }
                    self.selected = None;
                    self.status = format!(
                        "Baked {name} cycles into editable points (non-destructive; Unbake restores)."
                    );
                }
            } else if ui.button("Unbake").clicked() {
                self.active_curves_mut()[idx].unbake();
                self.selected = None;
                self.status = format!("Unbaked {}: original points restored.", prop.name());
            }
            if baked {
                ui.small("baked: cycle is kept but not applied");
            }
        });

        // Patterns & instances.
        ui.separator();
        ui.label("Patterns & instances");
        ui.horizontal_wrapped(|ui| {
            if ui.button("+ Pattern").clicked() {
                let idx = self.project.patterns.len();
                let name = format!("pattern {}", (b'A' + (idx as u8 % 26)) as char);
                self.project.patterns.push(Pattern::new(name, 4.0));
                self.scope = Scope::Pattern(idx);
                self.selected = None;
                self.selected_section = None;
                self.fit_view();
                self.status = format!("Added pattern #{} and switched to it.", idx + 1);
            }
            if ui.button("+ Instance").clicked() {
                let pat = match self.scope {
                    Scope::Pattern(i) => i,
                    Scope::Shape => 0,
                };
                if self.project.patterns.is_empty() {
                    self.status = "Add a pattern first.".to_owned();
                } else {
                    let start = (self.playhead_t * self.project.bars as f32).round()
                        .clamp(0.0, (self.project.bars as f32 - 1.0).max(0.0));
                    let lane = self.project.lanes().first().cloned().unwrap_or_else(|| "piano".to_owned());
                    self.project.instances.push(Instance {
                        pattern: pat.min(self.project.patterns.len() - 1),
                        lane,
                        start_bar: start,
                        overrides: Overrides::default(),
                    });
                    self.selected_instance = Some(self.project.instances.len() - 1);
                    self.status = format!(
                        "Placed instance #{} at bar {:.0}.",
                        self.project.instances.len(),
                        start + 1.0
                    );
                }
            }
            ui.small(format!(
                "{} patterns, {} instances",
                self.project.patterns.len(),
                self.project.instances.len()
            ));
        });

        if let Some(ii) = self.selected_instance {
            if let Some(inst) = self.project.instances.get(ii).cloned() {
                ui.separator();
                ui.label(format!("Instance #{} on {} — overrides are non-destructive", ii + 1, inst.lane));
                let mut edited = inst.clone();
                ui.horizontal_wrapped(|ui| {
                    ui.label("pattern");
                    let selected_name = self
                        .project
                        .patterns
                        .get(edited.pattern)
                        .map(|p| p.name.clone())
                        .unwrap_or_else(|| "?".to_owned());
                    egui::ComboBox::from_id_source("inst_pattern")
                        .selected_text(selected_name)
                        .show_ui(ui, |ui| {
                            for (pi, pat) in self.project.patterns.iter().enumerate() {
                                ui.selectable_value(&mut edited.pattern, pi, pat.name.as_str());
                            }
                        });
                    ui.label("lane");
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut edited.lane).desired_width(90.0),
                    );
                    if resp.has_focus() {
                        self.text_focus = true;
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("start");
                    let max_start = (self.project.bars as f32 - 1.0).max(0.0);
                    ui.add(
                        egui::DragValue::new(&mut edited.start_bar)
                            .clamp_range(0.0..=max_start)
                            .speed(0.25)
                            .suffix(" bar"),
                    );
                });
                ui.label("Overrides");
                ui.horizontal_wrapped(|ui| {
                    override_string(ui, "inst", &mut edited.overrides.instrument, &mut self.text_focus);
                    override_string(ui, "sample", &mut edited.overrides.sample, &mut self.text_focus);
                });
                ui.horizontal_wrapped(|ui| {
                    override_f32(ui, "transpose", &mut edited.overrides.transpose, -24.0..=24.0, 0.5);
                    override_f32(ui, "volume", &mut edited.overrides.volume, -24.0..=12.0, 0.25);
                    override_f32(ui, "pan", &mut edited.overrides.pan, -1.0..=1.0, 0.02);
                    override_f32(ui, "cutoff", &mut edited.overrides.cutoff, -100.0..=100.0, 1.0);
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label("attachments");
                    let mut att = edited.overrides.attachments.join(", ");
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut att)
                            .desired_width(170.0)
                            .hint_text("chorus, delay"),
                    );
                    if resp.has_focus() {
                        self.text_focus = true;
                    }
                    if resp.changed() {
                        edited.overrides.attachments = att
                            .split(',')
                            .map(|s| s.trim().to_owned())
                            .filter(|s| !s.is_empty())
                            .collect();
                    }
                });
                if !edited.overrides.is_empty() {
                    ui.small(format!(
                        "base-vs-override diff: {}",
                        edited.overrides.chips().join(", ")
                    ));
                }
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Reset overrides").clicked() {
                        edited.overrides.reset();
                        self.status = "Overrides reset.".to_owned();
                    }
                    if ui.button("Make unique").clicked() {
                        self.project.instances[ii] = edited.clone();
                        self.make_unique(ii);
                        edited = self.project.instances[ii].clone();
                    }
                    if ui.button("Push to pattern").clicked() {
                        self.project.instances[ii] = edited.clone();
                        self.push_overrides_to_pattern(ii);
                        edited = self.project.instances[ii].clone();
                    }
                    if ui.button("Edit pattern").clicked() {
                        self.scope = Scope::Pattern(edited.pattern);
                        self.selected = None;
                        self.status = format!(
                            "Editing pattern {}.",
                            self.project
                                .patterns
                                .get(edited.pattern)
                                .map(|p| p.name.as_str())
                                .unwrap_or("?")
                        );
                    }
                    if ui.button("Delete instance").clicked() {
                        self.project.instances.remove(ii);
                        self.selected_instance = None;
                        self.status = format!("Deleted instance #{}.", ii + 1);
                    }
                });
                if self.project.instances.get(ii).is_some() {
                    self.project.instances[ii] = edited;
                }
            } else {
                self.selected_instance = None;
            }
        } else {
            ui.small("Click an instance block on the timeline to edit its overrides.");
        }

        // Events (song-wide, measure-attached).
        if matches!(self.scope, Scope::Shape) {
            ui.separator();
            ui.label("Events (tempo/markers)");
            if ui.button("Add tempo marker").clicked() {
                let bar = (self.playhead_t * self.project.bars as f32 * 4.0).round() / 4.0;
                self.project.events.push(TempoEvent {
                    bar,
                    bpm: self.project.bpm,
                    label: "tempo".to_owned(),
                });
            }
            let mut remove: Option<usize> = None;
            let mut event_focus = false;
            let max_bar = self.project.bars as f32;
            for (i, ev) in self.project.events.iter_mut().enumerate() {
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!("#{}", i + 1));
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut ev.label)
                            .desired_width(64.0)
                            .hint_text("label"),
                    );
                    if resp.has_focus() {
                        event_focus = true;
                    }
                    ui.add(
                        egui::DragValue::new(&mut ev.bar)
                            .clamp_range(0.0..=max_bar)
                            .speed(0.05)
                            .prefix("bar "),
                    );
                    ui.add(
                        egui::DragValue::new(&mut ev.bpm)
                            .clamp_range(20.0..=400.0)
                            .speed(0.1)
                            .suffix(" bpm"),
                    );
                    if ui.small_button("x").clicked() {
                        remove = Some(i);
                    }
                });
            }
            if event_focus {
                self.text_focus = true;
            }
            if let Some(i) = remove {
                self.project.events.remove(i);
            }

            ui.separator();
            ui.label("Sections (named measure ranges on the ruler; loop blocks are marked)");
            if ui.button("+ Section").clicked() {
                let start = (self.playhead_t * self.project.bars as f32 * 4.0).floor() / 4.0;
                let end = (start + 2.0).min(self.project.bars as f32).max(start + 0.25);
                self.project.sections.push(Section {
                    name: "section".to_owned(),
                    start_bar: start,
                    end_bar: end,
                    loop_block: false,
                });
                self.selected_section = Some(self.project.sections.len() - 1);
                self.status = "Added section at the playhead.".to_owned();
            }
            let mut remove_section: Option<usize> = None;
            let mut section_focus = false;
            for (i, sec) in self.project.sections.iter_mut().enumerate() {
                let selected = self.selected_section == Some(i);
                let mut select = false;
                ui.horizontal_wrapped(|ui| {
                    if ui.selectable_label(selected, format!("#{}", i + 1)).clicked() {
                        select = true;
                    }
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut sec.name)
                            .desired_width(80.0)
                            .hint_text("name"),
                    );
                    if resp.has_focus() {
                        section_focus = true;
                    }
                    ui.add(
                        egui::DragValue::new(&mut sec.start_bar)
                            .clamp_range(0.0..=max_bar)
                            .speed(0.05)
                            .prefix("from "),
                    );
                    ui.add(
                        egui::DragValue::new(&mut sec.end_bar)
                            .clamp_range(0.0..=max_bar)
                            .speed(0.05)
                            .prefix("to "),
                    );
                    ui.checkbox(&mut sec.loop_block, "loop");
                    if ui.small_button("x").clicked() {
                        remove_section = Some(i);
                    }
                });
                if select {
                    self.selected_section = Some(i);
                }
            }
            if section_focus {
                self.text_focus = true;
            }
            if let Some(i) = remove_section {
                self.project.sections.remove(i);
                self.selected_section = None;
            }

            ui.separator();
            ui.label("Splits / instruments (each split owns the slice that starts at it)");
            ui.small("Empty instrument = silence (dashed white). The first split stays at the start.");
            if ui.button("+ Split at playhead").clicked() {
                let x = self.playhead_t.clamp(0.01, 0.99);
                self.commit_split(x);
            }
            let mut remove_split: Option<usize> = None;
            let mut split_focus = false;
            let split_bars = self.scope_bars();
            let split_count = self.active_splits().len();
            for i in 0..split_count {
                let selected = self.selected_split == Some(i);
                let mut select = false;
                {
                    let splits = self.active_splits_mut();
                    let s = &mut splits[i];
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .selectable_label(selected, format!("bar {:.2}", s.x * split_bars + 1.0))
                            .clicked()
                        {
                            select = true;
                        }
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut s.instrument)
                                .desired_width(84.0)
                                .hint_text("silence"),
                        );
                        if resp.has_focus() {
                            split_focus = true;
                        }
                        ui.checkbox(&mut s.retrigger, "retrigger");
                        if i > 0 && ui.small_button("x").clicked() {
                            remove_split = Some(i);
                        }
                    });
                }
                if select {
                    self.selected_split = Some(i);
                }
            }
            if split_focus {
                self.text_focus = true;
            }
            if let Some(i) = remove_split {
                self.active_splits_mut().remove(i);
                self.selected_split = None;
            }
        }
    }
}

fn override_string(
    ui: &mut egui::Ui,
    label: &str,
    slot: &mut Option<String>,
    text_focus: &mut bool,
) {
    let mut on = slot.is_some();
    if ui.checkbox(&mut on, label).changed() {
        *slot = if on { Some(String::new()) } else { None };
    }
    if let Some(v) = slot.as_mut() {
        let resp = ui.add(egui::TextEdit::singleline(v).desired_width(80.0));
        if resp.has_focus() {
            *text_focus = true;
        }
    }
}

fn override_f32(
    ui: &mut egui::Ui,
    label: &str,
    slot: &mut Option<f32>,
    range: std::ops::RangeInclusive<f32>,
    speed: f64,
) {
    let mut on = slot.is_some();
    if ui.checkbox(&mut on, label).changed() {
        *slot = if on { Some(0.0) } else { None };
    }
    if let Some(v) = slot.as_mut() {
        ui.add(egui::DragValue::new(v).clamp_range(range).speed(speed));
    }
}

/// Stable colour for an instrument name. Silence (empty name) is white.
fn instrument_color(name: &str) -> Color32 {
    const PALETTE: [[u8; 3]; 8] = [
        [127, 183, 216],
        [184, 242, 138],
        [255, 195, 110],
        [210, 160, 255],
        [255, 140, 170],
        [110, 230, 220],
        [255, 230, 120],
        [255, 150, 100],
    ];
    let trimmed = name.trim();
    // White is for the default instrument and for silence, so a solid white
    // line is the default instrument and a dashed white line is silence.
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case(DEFAULT_INSTRUMENT) {
        return Color32::from_rgb(240, 243, 246);
    }
    let mut h: u32 = 2166136261;
    for b in trimmed.to_ascii_lowercase().bytes() {
        h ^= b as u32;
        h = h.wrapping_mul(16777619);
    }
    let [r, g, b] = PALETTE[(h as usize) % PALETTE.len()];
    Color32::from_rgb(r, g, b)
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()))
}

/// Dashed polyline: fixed dash and gap length in pixels along the path.
fn draw_dashed_polyline(painter: &egui::Painter, pts: &[Pos2], stroke: Stroke) {
    draw_dashed_polyline_with(painter, pts, stroke, 8.0, 6.0);
}

/// Dotted line: short dots with a larger gap, used for slice spans.
fn draw_dotted_polyline(painter: &egui::Painter, pts: &[Pos2], stroke: Stroke) {
    draw_dashed_polyline_with(painter, pts, stroke, 2.5, 5.0);
}

fn draw_dashed_polyline_with(
    painter: &egui::Painter,
    pts: &[Pos2],
    stroke: Stroke,
    dash: f32,
    gap: f32,
) {
    let mut draw_on = true;
    let mut remain = dash;
    for w in pts.windows(2) {
        let (a, b) = (w[0], w[1]);
        let seg = b - a;
        let len = seg.length();
        if len < 1e-6 {
            continue;
        }
        let dir = seg / len;
        let mut pos = 0.0;
        while pos < len - 1e-4 {
            let step = remain.min(len - pos);
            if draw_on {
                painter.line_segment([a + dir * pos, a + dir * (pos + step)], stroke);
            }
            pos += step;
            remain -= step;
            if remain <= 1e-4 {
                draw_on = !draw_on;
                remain = if draw_on { dash } else { gap };
            }
        }
    }
}

fn draw_resonance_glow(
    painter: &egui::Painter,
    cutoff: &[Pos2],
    res_curve: &Curve,
    bars: f32,
    alpha: f32,
) {
    if cutoff.len() < 2 {
        return;
    }
    let [r, g, b] = Property::Resonance.rgb();
    let n = (cutoff.len() - 1) as f32;
    for (i, p) in cutoff.iter().enumerate() {
        let x = i as f32 / n.max(1.0);
        let res = (1.0 - res_curve.eval(x, bars)).clamp(0.0, 1.0);
        let radius = 1.0 + res * 7.0;
        let a = ((40.0 + 170.0 * res) * alpha).clamp(0.0, 255.0) as u8;
        painter.circle_filled(*p, radius, Color32::from_rgba_unmultiplied(r, g, b, a));
    }
}

fn segment_dist(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let len2 = ab.length_sq();
    if len2 < 1e-6 {
        return (p - a).length();
    }
    let t = ((p - a).dot(ab) / len2).clamp(0.0, 1.0);
    (p - (a + ab * t)).length()
}

fn draw_property_shape(
    painter: &egui::Painter,
    plot: Rect,
    prop: Property,
    samples: &[Pos2],
    alpha: f32,
) {
    if samples.len() < 2 {
        return;
    }
    let [r, g, b] = prop.rgb();
    let color = Color32::from_rgba_unmultiplied(r, g, b, (255.0 * alpha) as u8);
    let stroke = Stroke::new(if alpha > 0.6 { 2.5_f32 } else { 1.2_f32 }, color);
    match prop {
        Property::Pitch | Property::Volume | Property::Cutoff => {
            painter.add(egui::Shape::line(samples.to_vec(), stroke));
        }
        Property::Pan => {
            // Center guide line, no fill.
            let mid = plot.center().y;
            painter.line_segment(
                [Pos2::new(plot.left(), mid), Pos2::new(plot.right(), mid)],
                Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(r, g, b, (70.0 * alpha) as u8)),
            );
            painter.add(egui::Shape::line(samples.to_vec(), stroke));
        }
        Property::Resonance => {
            // Handled by draw_resonance_glow; drawn as a faint helper line here.
            painter.add(egui::Shape::line(samples.to_vec(), stroke));
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let now = Instant::now();
        let dt = (now - self.last_tick).as_secs_f32().min(0.05);
        self.last_tick = now;
        self.advance_playhead(dt);
        if self.speed != 0 {
            ctx.request_repaint();
        }
        let text_focus_prev = self.text_focus;
        self.text_focus = false;

        if !ctx.wants_keyboard_input() {
            let plain = ctx.input(|i| !i.modifiers.any());
            if plain {
                // Player-style transport keys.
                if ctx.input(|i| i.key_pressed(egui::Key::Space)) {
                    self.toggle_play();
                }
                if ctx.input(|i| i.key_pressed(egui::Key::ArrowRight)) {
                    self.handle_direction(true);
                }
                if ctx.input(|i| i.key_pressed(egui::Key::ArrowLeft)) {
                    self.handle_direction(false);
                }
                if ctx.input(|i| i.key_pressed(egui::Key::ArrowUp)) {
                    self.step_volume(0.05);
                }
                if ctx.input(|i| i.key_pressed(egui::Key::ArrowDown)) {
                    self.step_volume(-0.05);
                }
                if ctx.input(|i| i.key_pressed(egui::Key::Home)) {
                    self.stop_playback();
                    self.status = "Stopped at start.".to_owned();
                }
                if ctx.input(|i| i.key_pressed(egui::Key::OpenBracket)) {
                    self.seek_bar(false);
                }
                if ctx.input(|i| i.key_pressed(egui::Key::CloseBracket)) {
                    self.seek_bar(true);
                }
                if ctx.input(|i| i.key_pressed(egui::Key::M)) {
                    self.toggle_mute();
                }
            }
            if ctx.input(|i| {
                i.key_pressed(egui::Key::Delete) || i.key_pressed(egui::Key::Backspace)
            }) {
                self.delete_selected_point();
            }
        }
        if !text_focus_prev {
            let (undo, redo, frame, fit) = ctx.input(|i| {
                let mod_key = i.modifiers.command || i.modifiers.ctrl;
                let undo = mod_key && !i.modifiers.shift && i.key_pressed(egui::Key::Z);
                let redo = mod_key
                    && ((i.modifiers.shift && i.key_pressed(egui::Key::Z))
                        || i.key_pressed(egui::Key::Y));
                let frame = i.key_pressed(egui::Key::F);
                let fit = i.key_pressed(egui::Key::Num0);
                (undo, redo, frame, fit)
            });
            if undo {
                self.undo();
            }
            if redo {
                self.redo();
            }
            if frame {
                self.frame_selection();
            }
            if fit {
                self.fit_view();
            }
        }

        egui::TopBottomPanel::top("top").show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.strong("Circolate Shape Editor");
                ui.separator();
                ui.label(format!("scope: {}", self.scope_label()));
                ui.separator();
                ui.label(format!("property: {}", self.active_property.name()));
                ui.separator();
                {
                    // Music readout: tempo, meter, length, and playhead position
                    // with a beat lamp that pulses with the metronome.
                    let bars = self.scope_bars().max(1.0);
                    let bpm = self.bpm_at(self.playhead_t);
                    let (pulse, downbeat) = self.beat_pulse();
                    let lamp = if self.speed == 0 {
                        Color32::from_rgb(90, 100, 110)
                    } else if downbeat {
                        Color32::from_rgb(
                            (210.0 + 45.0 * pulse) as u8,
                            (170.0 + 70.0 * pulse) as u8,
                            (60.0 + 120.0 * pulse) as u8,
                        )
                    } else {
                        let c = (88.0 + 150.0 * pulse) as u8;
                        Color32::from_rgb(c, c, c)
                    };
                    ui.label(egui::RichText::new("\u{25cf}").color(lamp));
                    let bp = self.playhead_t * bars;
                    let bar_no = (bp.floor() as usize + 1).min(bars.round() as usize);
                    let beat_no = (((bp - bp.floor()) * 4.0).floor() as usize + 1).min(4);
                    ui.label(format!(
                        "{:.1} BPM  4/4  {} bars  {:.1}s  bar {}/{} beat {}",
                        bpm,
                        bars.round() as usize,
                        self.total_seconds(),
                        bar_no,
                        bars.round() as usize,
                        beat_no
                    ));
                }
                ui.separator();
                if let Some(a) = &self.loaded {
                    ui.label(format!(
                        "audio: {}",
                        a.path
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or("loaded")
                    ));
                } else {
                    ui.label("no audio loaded");
                }
                ui.separator();
                let focus = self.playhead_t;
                if ui.button("-").on_hover_text("Zoom out").clicked() {
                    self.zoom_at(focus, 1.25);
                }
                if ui.button("+").on_hover_text("Zoom in").clicked() {
                    self.zoom_at(focus, 0.8);
                }
                if ui.button("Fit").on_hover_text("Show the whole scope (0)").clicked() {
                    self.fit_view();
                }
                if ui
                    .button("Frame")
                    .on_hover_text("Frame the selection (F)")
                    .clicked()
                {
                    self.frame_selection();
                }
            });
        });

        egui::SidePanel::left("instrument_tree")
            .resizable(true)
            .default_width(240.0)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    self.instrument_tree(ui);
                });
            });

        egui::SidePanel::right("inspector")
            .resizable(true)
            .default_width(360.0)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    self.inspector(ui);
                });
            });

        egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(&self.status);
            });
        });

        egui::CentralPanel::default().show(ctx, |ui| {
            let avail = ui.available_rect_before_wrap();
            let plot = self.timeline_rect(avail);
            let bars = match self.scope {
                Scope::Shape => self.project.bars.max(1),
                Scope::Pattern(i) => self
                    .project
                    .patterns
                    .get(i)
                    .map(|p| p.length_bars.round().max(1.0) as usize)
                    .unwrap_or(1),
            };

            ui.painter().rect_filled(avail, 0.0, Color32::from_rgb(17, 20, 23));
            ui.painter().rect_filled(plot, 6.0, Color32::from_rgb(24, 29, 34));
            ui.painter()
                .rect_stroke(plot, 6.0, Stroke::new(1.0_f32, Color32::from_rgb(42, 51, 59)));

            self.draw_grid(ui, plot, bars);
            self.draw_waveform(ui, plot);
            self.handle_canvas_input(ui, plot);
            self.draw_curves(ui, plot);
            self.draw_splits(ui, plot);
            self.draw_playhead(ui, plot);
        });
        self.commit_undo(ctx);
    }
}
