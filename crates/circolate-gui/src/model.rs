//! Editor-native project model: shapes, cycles, regions, patterns and instances.

use serde::{Deserialize, Serialize};

pub const PROPERTY_COUNT: usize = 5;
pub const FORMAT_VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Property {
    Pitch,
    Volume,
    Pan,
    Cutoff,
    Resonance,
}

impl Property {
    pub const ALL: [Property; PROPERTY_COUNT] = [
        Property::Pitch,
        Property::Volume,
        Property::Pan,
        Property::Cutoff,
        Property::Resonance,
    ];

    pub fn index(self) -> usize {
        match self {
            Property::Pitch => 0,
            Property::Volume => 1,
            Property::Pan => 2,
            Property::Cutoff => 3,
            Property::Resonance => 4,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Property::Pitch => "pitch",
            Property::Volume => "volume",
            Property::Pan => "pan",
            Property::Cutoff => "cutoff",
            Property::Resonance => "resonance",
        }
    }

    /// Default position on the 0..1 canvas (0 = top).
    pub fn default_y(self) -> f32 {
        match self {
            Property::Pitch => 0.5,
            Property::Volume => 0.2,
            Property::Pan => 0.5,
            Property::Cutoff => 0.0,
            Property::Resonance => 1.0,
        }
    }

    pub fn rgb(self) -> [u8; 3] {
        match self {
            Property::Pitch => [143, 211, 255],
            Property::Volume => [184, 242, 138],
            Property::Pan => [255, 191, 105],
            Property::Cutoff => [190, 150, 255],
            Property::Resonance => [255, 140, 190],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Point {
    pub x: f32,
    pub y: f32,
    /// Bend of the segment after this point, in radians per bar.
    /// Positive bends toward the top of the canvas (higher pitch). Time only goes forward.
    #[serde(default)]
    pub bend: f32,
}

impl Point {
    pub fn new(x: f32, y: f32) -> Self {
        Self { x, y, bend: 0.0 }
    }

    pub fn flat(x: f32, y: f32) -> Self {
        Self { x, y, bend: 0.0 }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Curve {
    pub points: Vec<Point>,
    /// True once the user changed the curve away from its default.
    #[serde(default)]
    pub deviated: bool,
    #[serde(default)]
    pub baked: bool,
    /// Points kept before a bake, so Unbake is non-destructive.
    #[serde(default)]
    pub pre_bake: Option<Vec<Point>>,
}

impl Curve {
    pub fn flat(prop: Property) -> Self {
        let y = prop.default_y();
        Self {
            points: vec![Point::flat(0.0, y), Point::flat(1.0, y)],
            deviated: false,
            baked: false,
            pre_bake: None,
        }
    }

    /// Samples of the curve in normalized coordinates.
    pub fn polyline(&self, bars: f32, steps_per_seg: usize) -> Vec<(f32, f32)> {
        bend_polyline(&self.points, bars, steps_per_seg)
    }

    /// Curve y (0..1) at normalized x.
    pub fn eval(&self, x: f32, bars: f32) -> f32 {
        eval_polyline(&self.polyline(bars, 24), x)
    }

    pub fn reset(&mut self, prop: Property) {
        *self = Self::flat(prop);
    }

    pub fn touch(&mut self) {
        self.deviated = true;
    }

    pub fn sort(&mut self) {
        self.points
            .sort_by(|a, b| a.x.partial_cmp(&b.x).unwrap_or(std::cmp::Ordering::Equal));
    }

    /// Replace the curve with editable points sampled from base curve + cycle.
    /// The old points are kept so `unbake` can restore them.
    pub fn bake(&mut self, cycle: &Cycle, bars: f32, bpm: f32) {
        if self.baked || !cycle.enabled {
            return;
        }
        let cycles_total = (cycle.cycles_at_bar(bars, bpm) - cycle.phase).abs();
        let n = ((bars * 8.0).max(cycles_total * 16.0).round() as usize).clamp(24, 1024);
        let mut baked = Vec::with_capacity(n + 1);
        for i in 0..=n {
            let x = i as f32 / n as f32;
            let y = (self.eval(x, bars) + cycle.offset_at(x, bars, bpm)).clamp(0.0, 1.0);
            baked.push(Point::flat(x, y));
        }
        self.pre_bake = Some(std::mem::replace(&mut self.points, baked));
        self.baked = true;
        self.deviated = true;
    }

    pub fn unbake(&mut self) {
        if let Some(orig) = self.pre_bake.take() {
            self.points = orig;
        }
        self.baked = false;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CycleMode {
    Bounce,
    Wrap,
    OneShot,
}

impl CycleMode {
    pub const ALL: [CycleMode; 3] = [CycleMode::Bounce, CycleMode::Wrap, CycleMode::OneShot];

    pub fn name(self) -> &'static str {
        match self {
            CycleMode::Bounce => "bounce/reflect",
            CycleMode::Wrap => "wrap/loop",
            CycleMode::OneShot => "one-shot",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum RateUnit {
    /// One cycle every `rate` beats (measure-synced at 4 beats per bar).
    #[default]
    Beats,
    /// Cycles per real-time second; follows the tempo.
    Hz,
}

impl RateUnit {
    pub fn name(self) -> &'static str {
        match self {
            RateUnit::Beats => "beats",
            RateUnit::Hz => "Hz",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Cycle {
    pub enabled: bool,
    pub mode: CycleMode,
    /// Cycle rate: beats per cycle or Hz, depending on `rate_unit`.
    pub rate_beats: f32,
    #[serde(default)]
    pub rate_unit: RateUnit,
    /// Modulation range in canvas-normalized units.
    pub depth: f32,
    /// Phase offset in cycles (0..1).
    pub phase: f32,
    /// Optional end bar; modulation stops there.
    pub end_bar: Option<f32>,
    pub fade_out: bool,
    /// 0.05..0.95; shifts the wave peak off center.
    pub asymmetry: f32,
}

impl Default for Cycle {
    fn default() -> Self {
        Self {
            enabled: false,
            mode: CycleMode::Bounce,
            rate_beats: 4.0,
            rate_unit: RateUnit::Beats,
            depth: 0.15,
            phase: 0.0,
            end_bar: None,
            fade_out: false,
            asymmetry: 0.5,
        }
    }
}

impl Cycle {
    /// Wave value in -1..1 for a phase fraction in 0..1.
    pub fn wave(&self, frac: f32) -> f32 {
        let frac = frac - frac.floor();
        let a = self.asymmetry.clamp(0.05, 0.95);
        let warped = if frac < a {
            0.5 * frac / a
        } else {
            0.5 + 0.5 * (frac - a) / (1.0 - a)
        };
        match self.mode {
            CycleMode::Bounce => 1.0 - 4.0 * (warped - 0.5).abs(),
            CycleMode::Wrap => 2.0 * warped - 1.0,
            CycleMode::OneShot => {
                // Play the shape once, then hold at zero.
                if frac <= 0.0 {
                    0.0
                } else if frac < 1.0 {
                    1.0 - 4.0 * (warped - 0.5).abs()
                } else {
                    0.0
                }
            }
        }
    }

    /// Number of cycles elapsed at `bar`, including phase, for a tempo in BPM.
    pub fn cycles_at_bar(&self, bar: f32, bpm: f32) -> f32 {
        let cycles = match self.rate_unit {
            RateUnit::Beats => (bar * 4.0) / self.rate_beats.max(0.01),
            RateUnit::Hz => bar * 4.0 * (60.0 / bpm.max(1.0)) * self.rate_beats.max(0.01),
        };
        cycles + self.phase
    }

    /// Offset added to the curve at normalized x, given the scope length in bars.
    pub fn offset_at(&self, x: f32, bars: f32, bpm: f32) -> f32 {
        if !self.enabled || self.depth == 0.0 || bars <= 0.0 {
            return 0.0;
        }
        let bar = x * bars;
        if let Some(end) = self.end_bar {
            if bar >= end {
                return 0.0;
            }
        }
        let cycles = self.cycles_at_bar(bar, bpm);
        let wave = if self.mode == CycleMode::OneShot {
            let w = if cycles <= 0.0 || cycles >= 1.0 {
                0.0
            } else {
                self.wave(cycles)
            };
            w
        } else {
            self.wave(cycles - cycles.floor())
        };
        let end = self.end_bar.unwrap_or(bars).max(0.0001);
        let mut gain = 1.0;
        if self.fade_out {
            let fade_start = end * 0.75;
            if bar > fade_start {
                gain = ((end - bar) / (end - fade_start)).clamp(0.0, 1.0);
            }
        }
        self.depth * wave * gain
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RegionKind {
    Instrument,
    Sample,
    Silence,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Region {
    pub start_bar: f32,
    pub end_bar: f32,
    pub kind: RegionKind,
    /// True: a region boundary starts a new voice. False: the running voice continues.
    #[serde(default = "default_true")]
    pub retrigger: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TempoEvent {
    pub bar: f32,
    pub bpm: f32,
    pub label: String,
}

/// Named measure range shown on the ruler (for example `intro`, `loop A`, `reset`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Section {
    pub name: String,
    pub start_bar: f32,
    pub end_bar: f32,
    #[serde(default)]
    pub loop_block: bool,
}

/// A time cut in a pattern, like a split in a video editor. The slices between
/// splits are the trains: each slice can get its own instrument.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Split {
    /// Time of the cut, normalized 0..1 within the pattern or song shape.
    pub x: f32,
    /// Instrument that plays the slice starting at this split. Empty = silence.
    #[serde(default = "default_split_instrument")]
    pub instrument: String,
    /// Boundary behaviour: true = retrigger the voice, false = continue it.
    #[serde(default = "default_true")]
    pub retrigger: bool,
}

impl Split {
    pub fn is_silence(&self) -> bool {
        self.instrument.trim().is_empty()
    }
}

/// Name of the default instrument. It is drawn as a solid white line,
/// so dashed white always means silence.
pub const DEFAULT_INSTRUMENT: &str = "default";

fn default_split_instrument() -> String {
    DEFAULT_INSTRUMENT.to_owned()
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pattern {
    pub name: String,
    pub length_bars: f32,
    pub curves: Vec<Curve>,
    #[serde(default)]
    pub cycles: Vec<Cycle>,
    /// Time cuts that split the pattern into trains.
    #[serde(default)]
    pub splits: Vec<Split>,
}

impl Pattern {
    pub fn new(name: impl Into<String>, length_bars: f32) -> Self {
        Self {
            name: name.into(),
            length_bars: length_bars.max(1.0),
            curves: default_curves(),
            cycles: default_cycles(),
            splits: vec![Split {
                x: 0.0,
                instrument: default_split_instrument(),
                retrigger: true,
            }],
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Overrides {
    #[serde(default)]
    pub instrument: Option<String>,
    #[serde(default)]
    pub sample: Option<String>,
    #[serde(default)]
    pub transpose: Option<f32>,
    #[serde(default)]
    pub volume: Option<f32>,
    #[serde(default)]
    pub pan: Option<f32>,
    #[serde(default)]
    pub cutoff: Option<f32>,
    /// Free-form attachment names (for example `chorus`, `delay`).
    #[serde(default)]
    pub attachments: Vec<String>,
}

impl Overrides {
    pub fn is_empty(&self) -> bool {
        self.instrument.is_none()
            && self.sample.is_none()
            && self.transpose.is_none()
            && self.volume.is_none()
            && self.pan.is_none()
            && self.cutoff.is_none()
            && self.attachments.is_empty()
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn chips(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(s) = &self.instrument {
            out.push(format!("inst {s}"));
        }
        if let Some(s) = &self.sample {
            out.push(format!("sample {s}"));
        }
        if let Some(t) = self.transpose {
            out.push(format!("tr {:+.0}", t));
        }
        if let Some(v) = self.volume {
            out.push(format!("vol {:+.1}", v));
        }
        if let Some(p) = self.pan {
            out.push(format!("pan {:+.2}", p));
        }
        if let Some(c) = self.cutoff {
            out.push(format!("cut {:.0}", c));
        }
        for a in &self.attachments {
            if !a.is_empty() {
                out.push(format!("att {a}"));
            }
        }
        out
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Instance {
    pub pattern: usize,
    pub lane: String,
    pub start_bar: f32,
    #[serde(default)]
    pub overrides: Overrides,
}

/// One instrument in the project tree. A track picks one of these.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Instrument {
    pub name: String,
}

/// A track: one instrument with its own default settings and a list of
/// pattern slots. A slot points at a pattern in `Project.patterns`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Track {
    pub name: String,
    pub instrument: String,
    /// Indices into `Project.patterns`, in slot order.
    #[serde(default)]
    pub patterns: Vec<usize>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Project {
    pub version: u32,
    pub bpm: f32,
    pub bars: usize,
    /// Song-wide gesture curves, one per property.
    pub curves: Vec<Curve>,
    #[serde(default)]
    pub cycles: Vec<Cycle>,
    pub regions: Vec<Region>,
    pub events: Vec<TempoEvent>,
    #[serde(default)]
    pub sections: Vec<Section>,
    #[serde(default)]
    pub patterns: Vec<Pattern>,
    #[serde(default)]
    pub instances: Vec<Instance>,
    /// Instruments in the project tree, in display order.
    #[serde(default)]
    pub instruments: Vec<Instrument>,
    /// Tracks in the project tree, grouped under their instrument.
    #[serde(default)]
    pub tracks: Vec<Track>,
    /// Time cuts in the song shape.
    #[serde(default)]
    pub splits: Vec<Split>,
}

pub fn default_curves() -> Vec<Curve> {
    Property::ALL.iter().map(|&p| Curve::flat(p)).collect()
}

pub fn default_cycles() -> Vec<Cycle> {
    Property::ALL.iter().map(|_| Cycle::default()).collect()
}

/// Build a default pitch contour. Each segment gets a bend so the corners
/// between straight segments turn into a smooth arc.
fn contour(points: &[(f32, f32)], bars: f32) -> Curve {
    let n = points.len();
    let bars = bars.max(1.0);
    // Direction of each straight chord, in radians, with y positive up.
    let angles: Vec<f32> = (0..n.saturating_sub(1))
        .map(|i| {
            let dx = ((points[i + 1].0 - points[i].0) * bars).max(1e-4);
            let dy = -(points[i + 1].1 - points[i].1);
            dy.atan2(dx)
        })
        .collect();
    let turns: Vec<f32> = (0..n)
        .map(|i| {
            if i == 0 || i + 1 >= n {
                0.0
            } else {
                angles[i] - angles[i - 1]
            }
        })
        .collect();
    let mut curve = Curve::flat(Property::Pitch);
    curve.deviated = true;
    curve.points = points.iter().map(|&(x, y)| Point::flat(x, y)).collect();
    for i in 0..n.saturating_sub(1) {
        let dx = ((points[i + 1].0 - points[i].0) * bars).max(1e-4);
        let dy = -(points[i + 1].1 - points[i].1);
        let len = (dx * dx + dy * dy).sqrt().max(0.1);
        let turn = (turns[i] + turns[i + 1]) * 0.5;
        curve.points[i].bend = (turn / len).clamp(-2.0, 2.0);
    }
    curve
}

impl Default for Project {
    fn default() -> Self {
        let mut curves = default_curves();
        curves[Property::Pitch.index()] = contour(
            &[
                (0.00, 0.62),
                (0.12, 0.42),
                (0.22, 0.20),
                (0.34, 0.36),
                (0.45, 0.72),
                (0.56, 0.54),
                (0.66, 0.58),
                (0.78, 0.30),
                (0.90, 0.46),
                (1.00, 0.40),
            ],
            8.0,
        );

        let mut pattern_a = Pattern::new("pattern A", 4.0);
        pattern_a.curves[Property::Pitch.index()] = contour(
            &[
                (0.00, 0.72),
                (0.25, 0.55),
                (0.50, 0.35),
                (0.75, 0.22),
                (1.00, 0.40),
            ],
            4.0,
        );
        pattern_a.splits = vec![
            Split { x: 0.0, instrument: DEFAULT_INSTRUMENT.to_owned(), retrigger: true },
            Split { x: 0.5, instrument: "pluck".to_owned(), retrigger: true },
        ];

        let mut pattern_b = Pattern::new("pattern B", 4.0);
        pattern_b.curves[Property::Pitch.index()] = contour(
            &[
                (0.00, 0.30),
                (0.20, 0.48),
                (0.45, 0.26),
                (0.70, 0.60),
                (1.00, 0.32),
            ],
            4.0,
        );

        Self {
            version: FORMAT_VERSION,
            bpm: 140.0,
            bars: 8,
            curves,
            cycles: default_cycles(),
            regions: vec![
                Region { start_bar: 0.0, end_bar: 2.0, kind: RegionKind::Instrument, retrigger: true },
                Region { start_bar: 2.0, end_bar: 4.0, kind: RegionKind::Instrument, retrigger: true },
                Region { start_bar: 4.0, end_bar: 5.0, kind: RegionKind::Silence, retrigger: false },
                Region { start_bar: 5.0, end_bar: 8.0, kind: RegionKind::Sample, retrigger: true },
            ],
            events: vec![
                TempoEvent { bar: 0.0, bpm: 140.0, label: "tempo".to_owned() },
                TempoEvent { bar: 4.0, bpm: 150.0, label: "ramp".to_owned() },
            ],
            sections: vec![
                Section { name: "intro".to_owned(), start_bar: 0.0, end_bar: 2.0, loop_block: false },
                Section { name: "loop A".to_owned(), start_bar: 2.0, end_bar: 4.0, loop_block: true },
                Section { name: "reset".to_owned(), start_bar: 4.0, end_bar: 5.0, loop_block: false },
                Section { name: "loop B".to_owned(), start_bar: 5.0, end_bar: 8.0, loop_block: true },
            ],
            patterns: vec![pattern_a, pattern_b],
            instruments: vec![
                Instrument { name: "piano".to_owned() },
                Instrument { name: "pluck".to_owned() },
            ],
            tracks: vec![
                Track {
                    name: "Track 1".to_owned(),
                    instrument: "piano".to_owned(),
                    patterns: vec![0],
                },
                Track {
                    name: "Track 1".to_owned(),
                    instrument: "pluck".to_owned(),
                    patterns: vec![1],
                },
            ],
            splits: vec![
                Split { x: 0.0, instrument: DEFAULT_INSTRUMENT.to_owned(), retrigger: true },
                Split { x: 0.25, instrument: DEFAULT_INSTRUMENT.to_owned(), retrigger: true },
                Split { x: 0.5, instrument: String::new(), retrigger: false },
                Split { x: 0.625, instrument: "pluck".to_owned(), retrigger: true },
            ],
            instances: vec![
                Instance {
                    pattern: 0,
                    lane: "piano".to_owned(),
                    start_bar: 0.0,
                    overrides: Overrides::default(),
                },
                Instance {
                    pattern: 1,
                    lane: "pluck".to_owned(),
                    start_bar: 4.0,
                    overrides: Overrides {
                        transpose: Some(7.0),
                        volume: Some(-3.0),
                        ..Overrides::default()
                    },
                },
            ],
        }
    }
}

impl Project {
    pub fn lanes(&self) -> Vec<String> {
        let mut out = Vec::new();
        for inst in &self.instances {
            if !out.contains(&inst.lane) {
                out.push(inst.lane.clone());
            }
        }
        out
    }

    pub fn to_json(&self) -> Result<String, String> {
        serde_json::to_string_pretty(self).map_err(|e| e.to_string())
    }

    pub fn from_json(s: &str) -> Result<Self, String> {
        let mut project: Project = serde_json::from_str(s).map_err(|e| e.to_string())?;
        if project.version != FORMAT_VERSION {
            return Err(format!(
                "unsupported project version {} (expected {})",
                project.version, FORMAT_VERSION
            ));
        }
        project.normalize();
        Ok(project)
    }

    fn normalize(&mut self) {
        if !self.bpm.is_finite() || self.bpm <= 0.0 {
            self.bpm = 120.0;
        }
        self.bars = self.bars.clamp(1, 512);
        normalize_curves(&mut self.curves, &mut self.cycles);
        normalize_splits(&mut self.splits);
        for pat in &mut self.patterns {
            if !pat.length_bars.is_finite() || pat.length_bars <= 0.0 {
                pat.length_bars = 1.0;
            }
            normalize_curves(&mut pat.curves, &mut pat.cycles);
            normalize_splits(&mut pat.splits);
        }
        let pattern_count = self.patterns.len();
        self.instances.retain(|i| i.pattern < pattern_count);
        // Instruments: keep names unique and non-empty.
        let mut inst_names: Vec<String> = Vec::new();
        self.instruments.retain(|i| {
            let n = i.name.trim().to_owned();
            if n.is_empty() || inst_names.contains(&n) {
                false
            } else {
                inst_names.push(n);
                true
            }
        });
        // Tracks: valid pattern slots, and their instrument exists in the tree.
        let instruments = &mut self.instruments;
        for track in &mut self.tracks {
            if track.name.trim().is_empty() {
                track.name = "Track".to_owned();
            }
            if track.instrument.trim().is_empty() {
                track.instrument = DEFAULT_INSTRUMENT.to_owned();
            }
            track.patterns.retain(|&p| p < pattern_count);
            let mut seen = Vec::new();
            track.patterns.retain(|p| {
                if seen.contains(p) {
                    false
                } else {
                    seen.push(*p);
                    true
                }
            });
            if !instruments.iter().any(|i| i.name == track.instrument) {
                instruments.push(Instrument {
                    name: track.instrument.clone(),
                });
            }
        }
        for inst in &mut self.instances {
            if !inst.start_bar.is_finite() {
                inst.start_bar = 0.0;
            }
        }
        for ev in &mut self.events {
            if !ev.bar.is_finite() {
                ev.bar = 0.0;
            }
            if !ev.bpm.is_finite() || ev.bpm <= 0.0 {
                ev.bpm = self.bpm;
            }
        }
        let max_bar = self.bars as f32;
        for r in &mut self.regions {
            if !r.start_bar.is_finite() {
                r.start_bar = 0.0;
            }
            if !r.end_bar.is_finite() {
                r.end_bar = r.start_bar;
            }
            r.start_bar = r.start_bar.clamp(0.0, max_bar);
            r.end_bar = r.end_bar.clamp(r.start_bar, max_bar);
        }
        for sec in &mut self.sections {
            if !sec.start_bar.is_finite() {
                sec.start_bar = 0.0;
            }
            if !sec.end_bar.is_finite() {
                sec.end_bar = sec.start_bar;
            }
            sec.start_bar = sec.start_bar.clamp(0.0, max_bar);
            sec.end_bar = sec.end_bar.clamp(sec.start_bar, max_bar);
        }
    }
}

/// Keep splits finite, inside 0..1, sorted, and without near-duplicates.
/// The first split is the fixed start of the first slice, so it always sits at 0.
fn normalize_splits(splits: &mut Vec<Split>) {
    for s in splits.iter_mut() {
        if !s.x.is_finite() {
            s.x = 0.0;
        }
        s.x = s.x.clamp(0.0, 1.0);
    }
    splits.sort_by(|a, b| a.x.partial_cmp(&b.x).unwrap_or(std::cmp::Ordering::Equal));
    splits.dedup_by(|a, b| (a.x - b.x).abs() < 1e-4);
    match splits.first_mut() {
        Some(first) if first.x <= 1e-4 => first.x = 0.0,
        _ => splits.insert(
            0,
            Split {
                x: 0.0,
                instrument: default_split_instrument(),
                retrigger: true,
            },
        ),
    }
}

fn normalize_curves(curves: &mut Vec<Curve>, cycles: &mut Vec<Cycle>) {
    for prop in Property::ALL {
        while curves.len() <= prop.index() {
            curves.push(Curve::flat(prop));
        }
        while cycles.len() <= prop.index() {
            cycles.push(Cycle::default());
        }
        let curve = &mut curves[prop.index()];
        if curve.points.is_empty() {
            curve.points = Curve::flat(prop).points;
        }
        for p in &mut curve.points {
            if !p.x.is_finite() {
                p.x = 0.0;
            }
            if !p.y.is_finite() {
                p.y = prop.default_y();
            }
            if !p.bend.is_finite() {
                p.bend = 0.0;
            }
        }
        let cycle = &mut cycles[prop.index()];
        if !cycle.rate_beats.is_finite() || cycle.rate_beats <= 0.0 {
            cycle.rate_beats = 4.0;
        }
        if !cycle.depth.is_finite() {
            cycle.depth = 0.0;
        }
        if !cycle.phase.is_finite() {
            cycle.phase = 0.0;
        }
        if !cycle.asymmetry.is_finite() {
            cycle.asymmetry = 0.5;
        }
        if !cycle.end_bar.is_none_or(|e| e.is_finite()) {
            cycle.end_bar = None;
        }
    }
    curves.truncate(PROPERTY_COUNT);
    cycles.truncate(PROPERTY_COUNT);
}

/// Evaluate a sampled polyline's y at x.
pub fn eval_polyline(line: &[(f32, f32)], x: f32) -> f32 {
    if line.is_empty() {
        return 0.5;
    }
    if line.len() == 1 {
        return line[0].1;
    }
    if x <= line[0].0 {
        return line[0].1;
    }
    for w in line.windows(2) {
        let (x0, y0) = w[0];
        let (x1, y1) = w[1];
        if x <= x1 {
            if (x1 - x0).abs() < 1e-6 {
                return y1;
            }
            let t = ((x - x0) / (x1 - x0)).clamp(0.0, 1.0);
            return y0 + (y1 - y0) * t;
        }
    }
    line.last().map(|p| p.1).unwrap_or(0.5)
}

/// Largest usable bend for the segment from `a` to `b`, in radians per bar.
/// At this value the segment is a full semicircle.
pub fn bend_limit(a: &Point, b: &Point, bars: f32) -> f32 {
    let chord = bend_chord(a, b, bars);
    if chord < 1e-6 {
        0.0
    } else {
        2.0 / chord
    }
}

/// Bend actually drawn for the segment, clamped to `±bend_limit`.
pub fn effective_bend(a: &Point, b: &Point, bars: f32) -> f32 {
    let limit = bend_limit(a, b, bars);
    a.bend.clamp(-limit, limit)
}

/// Chord length in (bars, normalized height) units; y is positive up.
fn bend_chord(a: &Point, b: &Point, bars: f32) -> f32 {
    let dx = (b.x - a.x).max(0.0) * bars.max(1e-3);
    let dy = -(b.y - a.y);
    (dx * dx + dy * dy).sqrt()
}

/// Point at parameter `t` (0..1) on the circular arc from `a` to `b` with
/// effective bend `bend`. Returns normalized canvas (x, y), y positive down.
pub fn bend_point(a: &Point, b: &Point, bars: f32, bend: f32, t: f32) -> (f32, f32) {
    let bars = bars.max(1e-3);
    let ax = a.x * bars;
    let ay = -a.y;
    let bx = b.x * bars;
    let by = -b.y;
    let dx = bx - ax;
    let dy = by - ay;
    let chord = (dx * dx + dy * dy).sqrt();
    let turn = bend * chord;
    if chord < 1e-6 || turn.abs() < 1e-4 {
        return (a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t);
    }
    // Positive bend bulges toward the top of the canvas (up in these coordinates).
    let k = -bend;
    let theta = 2.0 * (k * chord * 0.5).clamp(-1.0, 1.0).asin();
    let chord_angle = dy.atan2(dx);
    let start_angle = chord_angle - theta * 0.5;
    let radius = 1.0 / k;
    let s = t * theta;
    let angle = start_angle + s;
    let px = ax + radius * (angle.sin() - start_angle.sin());
    let py = ay - radius * (angle.cos() - start_angle.cos());
    (px / bars, -py)
}

/// Sample circular-arc segments into a polyline in normalized coordinates.
pub fn bend_polyline(points: &[Point], bars: f32, steps_per_seg: usize) -> Vec<(f32, f32)> {
    let mut out = Vec::new();
    if points.is_empty() {
        return out;
    }
    out.push((points[0].x, points[0].y));
    for w in points.windows(2) {
        let k = effective_bend(&w[0], &w[1], bars);
        for i in 1..=steps_per_seg {
            let t = i as f32 / steps_per_seg as f32;
            out.push(bend_point(&w[0], &w[1], bars, k, t));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cycle_waves_stay_in_range() {
        let mut c = Cycle { enabled: true, ..Cycle::default() };
        for mode in CycleMode::ALL {
            c.mode = mode;
            for i in 0..100 {
                let o = c.offset_at(i as f32 / 99.0, 8.0, 140.0);
                assert!(o.abs() <= c.depth + 1e-4, "offset {o} out of range");
            }
        }
    }

    #[test]
    fn hz_rate_follows_tempo() {
        // At 120 BPM one bar is 2 seconds, so 1 Hz equals one cycle every 2 beats.
        let hz = Cycle {
            enabled: true,
            rate_beats: 1.0,
            rate_unit: RateUnit::Hz,
            mode: CycleMode::Wrap,
            ..Cycle::default()
        };
        let beats = Cycle {
            enabled: true,
            rate_beats: 2.0,
            rate_unit: RateUnit::Beats,
            mode: CycleMode::Wrap,
            ..Cycle::default()
        };
        for i in 0..=20 {
            let x = i as f32 / 20.0;
            let a = hz.offset_at(x, 8.0, 120.0);
            let b = beats.offset_at(x, 8.0, 120.0);
            assert!((a - b).abs() < 1e-4, "x {x}: hz {a} vs beats {b}");
        }
    }

    #[test]
    fn bake_then_unbake_restores_points() {
        let mut c = Curve::flat(Property::Pitch);
        let before = c.points.len();
        let cyc = Cycle { enabled: true, ..Cycle::default() };
        c.bake(&cyc, 4.0, 140.0);
        assert!(c.baked);
        assert!(c.points.len() > before);
        c.unbake();
        assert!(!c.baked);
        assert_eq!(c.points.len(), before);
    }

    #[test]
    fn project_json_round_trip() {
        let mut p = Project::default();
        p.curves[Property::Volume.index()].points[0].y = 0.33;
        p.curves[Property::Volume.index()].deviated = true;
        let inst = &mut p.instances[1];
        inst.overrides.instrument = Some("rhodes".to_owned());
        inst.overrides.pan = Some(-0.4);
        inst.overrides.attachments = vec!["chorus".to_owned(), "delay".to_owned()];
        let json = p.to_json().unwrap();
        let back = Project::from_json(&json).unwrap();
        assert_eq!(back, p);
        assert!((back.curves[Property::Volume.index()].points[0].y - 0.33).abs() < 1e-6);
        assert!(back.curves[Property::Volume.index()].deviated);
        assert_eq!(back.sections.len(), 4);
        assert!(back.instances[1]
            .overrides
            .chips()
            .iter()
            .any(|c| c.starts_with("att ")));
    }

    #[test]
    fn bend_segment_passes_through_endpoints() {
        let mut c = Curve::flat(Property::Pitch);
        c.points[0].bend = 1.0;
        assert!((c.eval(0.0, 4.0) - 0.5).abs() < 1e-4);
        assert!((c.eval(1.0, 4.0) - 0.5).abs() < 1e-4);
        // Positive bend bulges toward the top of the canvas (smaller y).
        let mid = c.eval(0.5, 4.0);
        assert!(mid < 0.5 - 0.05, "mid {mid} did not bend up");
        // Flipping the number mirrors the bend.
        c.points[0].bend = -1.0;
        let flipped = c.eval(0.5, 4.0);
        assert!((mid + flipped - 1.0).abs() < 1e-3, "mid {mid} flipped {flipped}");
        // Zero bend is a straight line.
        c.points[0].bend = 0.0;
        assert!((c.eval(0.25, 4.0) - 0.5).abs() < 1e-4);
    }

    #[test]
    fn bend_clamps_at_semicircle() {
        let a = Point::flat(0.0, 0.5);
        let b = Point::flat(1.0, 0.5);
        // One bar wide, flat: chord is 1 bar, so a semicircle is 2 rad/bar.
        assert!((bend_limit(&a, &b, 1.0) - 2.0).abs() < 1e-4);
        let mut big = a;
        big.bend = 50.0;
        assert!((effective_bend(&big, &b, 1.0) - 2.0).abs() < 1e-4);
        let (mx, my) = bend_point(&a, &b, 1.0, effective_bend(&big, &b, 1.0), 0.5);
        assert!((mx - 0.5).abs() < 1e-3);
        assert!(my.abs() < 1e-3, "semicircle top should reach canvas top, got {my}");
    }

    #[test]
    fn bend_curve_json_round_trip() {
        let mut p = Project::default();
        let c = &mut p.curves[Property::Pitch.index()];
        c.points[1].bend = -1.25;
        let back = Project::from_json(&p.to_json().unwrap()).unwrap();
        assert!((back.curves[Property::Pitch.index()].points[1].bend + 1.25).abs() < 1e-6);
        // Older files with bezier handle fields still load; bends default to 0.
        let old = r#"{
            "version": 1, "bpm": 120.0, "bars": 4,
            "curves": [{"points":[{"x":0.0,"y":0.5,"h1":{"x":-0.035,"y":0.0},"h2":{"x":0.035,"y":0.0}},{"x":1.0,"y":0.5,"h1":{"x":-0.035,"y":0.0},"h2":{"x":0.035,"y":0.0}}],"curve_type":"Bezier"}],
            "regions": [], "events": []
        }"#;
        let old = Project::from_json(old).unwrap();
        assert_eq!(old.curves.len(), PROPERTY_COUNT);
        assert_eq!(old.curves[0].points.len(), 2);
        assert_eq!(old.curves[0].points[0].bend, 0.0);
    }

    #[test]
    fn split_start_is_inserted_and_instruments_round_trip() {
        let mut v: serde_json::Value =
            serde_json::from_str(&Project::default().to_json().unwrap()).unwrap();
        // Old split without instrument fields: gets the default instrument.
        v["splits"] = serde_json::json!([{"x": 0.5}]);
        let old = Project::from_json(&v.to_string()).unwrap();
        assert_eq!(old.splits.len(), 2);
        assert_eq!(old.splits[0].x, 0.0);
        assert_eq!(old.splits[0].instrument, DEFAULT_INSTRUMENT);
        assert_eq!(old.splits[1].x, 0.5);
        assert_eq!(old.splits[1].instrument, DEFAULT_INSTRUMENT);
        assert!(old.splits[1].retrigger);
        // Start split is inserted when the file has none at 0.
        v["splits"] = serde_json::json!([{"x": 0.5, "instrument": "", "retrigger": false}]);
        let mut p = Project::from_json(&v.to_string()).unwrap();
        assert_eq!(p.splits.len(), 2);
        assert_eq!(p.splits[0].x, 0.0);
        assert_eq!(p.splits[0].instrument, DEFAULT_INSTRUMENT);
        assert!(p.splits[0].retrigger);
        assert_eq!(p.splits[1].x, 0.5);
        assert!(p.splits[1].is_silence());
        assert!(!p.splits[1].retrigger);
        p.splits.push(Split { x: 0.75, instrument: "pluck".to_owned(), retrigger: true });
        let back = Project::from_json(&p.to_json().unwrap()).unwrap();
        assert_eq!(back.splits, p.splits);
    }

    #[test]
    fn splits_are_clamped_sorted_and_deduped() {
        let json = r#"{"version":1,"bpm":120.0,"bars":4,"curves":[],"regions":[],"events":[],
            "splits":[{"x":1.7},{"x":-0.2},{"x":0.5},{"x":0.50005}]}"#;
        let p = Project::from_json(json).unwrap();
        let xs: Vec<f32> = p.splits.iter().map(|s| s.x).collect();
        assert_eq!(xs.len(), 3);
        assert!((xs[0] - 0.0).abs() < 1e-6);
        assert!((xs[1] - 0.5).abs() < 1e-6);
        assert!((xs[2] - 1.0).abs() < 1e-6);
        assert!(p.patterns.is_empty());
    }

    #[test]
    fn older_project_without_new_fields_loads() {
        let json = r#"{
            "version": 1, "bpm": 120.0, "bars": 4,
            "curves": [], "regions": [], "events": []
        }"#;
        let p = Project::from_json(json).unwrap();
        assert_eq!(p.curves.len(), PROPERTY_COUNT);
        assert_eq!(p.cycles.len(), PROPERTY_COUNT);
        assert!(p.sections.is_empty());
        assert!(p.instances.is_empty());
        assert!(p.instruments.is_empty());
        assert!(p.tracks.is_empty());
    }

    #[test]
    fn tracks_and_instruments_round_trip_and_repair() {
        let mut p = Project::default();
        p.tracks.push(Track {
            name: "Lead".to_owned(),
            instrument: "3xOsc".to_owned(),
            patterns: vec![1, 0, 1, 99],
        });
        let back = Project::from_json(&p.to_json().unwrap()).unwrap();
        // A repaired file is stable on the next load.
        let again = Project::from_json(&back.to_json().unwrap()).unwrap();
        assert_eq!(again, back);
        // Bad slot indices and duplicates are removed; the missing instrument is added.
        let track = back.tracks.last().unwrap();
        assert_eq!(track.patterns, vec![1, 0]);
        assert!(back.instruments.iter().any(|i| i.name == "3xOsc"));
        // Unknown pattern index in an old file is dropped.
        let json = r#"{"version":1,"bpm":120.0,"bars":4,"curves":[],"regions":[],"events":[],
            "tracks":[{"name":"T","instrument":"piano","patterns":[0,5]}],
            "instruments":[{"name":"piano"},{"name":"piano"},{"name":""}]}"#;
        let old = Project::from_json(json).unwrap();
        assert_eq!(old.instruments.len(), 1);
        assert!(old.tracks[0].patterns.is_empty());
    }
}
