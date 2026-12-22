use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, Stream, StreamConfig};
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke, Vec2};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

struct PlaybackState {
    samples: Arc<Vec<f32>>,
    source_rate: f64,
    position_frames: f64,
    playing: bool,
    volume: f32,
}

struct AudioPlayer {
    state: Arc<Mutex<PlaybackState>>,
    stream: Option<Stream>,
    error: Option<String>,
}

impl AudioPlayer {
    fn new() -> Self {
        let state = Arc::new(Mutex::new(PlaybackState {
            samples: Arc::new(Vec::new()),
            source_rate: 44_100.0,
            position_frames: 0.0,
            playing: false,
            volume: 0.45,
        }));

        let host = cpal::default_host();
        let device = match host.default_output_device() {
            Some(device) => device,
            None => {
                return Self {
                    state,
                    stream: None,
                    error: Some("no default audio output device".to_owned()),
                }
            }
        };
        let default_config = match device.default_output_config() {
            Ok(config) => config,
            Err(e) => {
                return Self {
                    state,
                    stream: None,
                    error: Some(format!("audio output config: {e}")),
                }
            }
        };
        let sample_format = default_config.sample_format();
        let config: StreamConfig = default_config.into();
        let channels = config.channels.max(1) as usize;
        let output_rate = config.sample_rate.0.max(1) as f64;

        let stream_result = match sample_format {
            SampleFormat::F32 => {
                let s = state.clone();
                device.build_output_stream(
                    &config,
                    move |data: &mut [f32], _| {
                        let mut st = s.lock().unwrap();
                        if !st.playing || st.samples.is_empty() {
                            for v in data.iter_mut() {
                                *v = 0.0;
                            }
                            return;
                        }
                        let step = st.source_rate / output_rate;
                        let len = st.samples.len() as f64;
                        for frame in data.chunks_mut(channels) {
                            let idx = st.position_frames as usize;
                            let sample = st.samples.get(idx).copied().unwrap_or(0.0) * st.volume;
                            st.position_frames += step;
                            if st.position_frames >= len {
                                st.position_frames = 0.0;
                            }
                            for v in frame {
                                *v = sample;
                            }
                        }
                    },
                    |err| eprintln!("circolate-gui audio error: {err}"),
                    None,
                )
            }
            SampleFormat::I16 => {
                let s = state.clone();
                device.build_output_stream(
                    &config,
                    move |data: &mut [i16], _| {
                        let mut st = s.lock().unwrap();
                        if !st.playing || st.samples.is_empty() {
                            for v in data.iter_mut() {
                                *v = 0;
                            }
                            return;
                        }
                        let step = st.source_rate / output_rate;
                        let len = st.samples.len() as f64;
                        for frame in data.chunks_mut(channels) {
                            let idx = st.position_frames as usize;
                            let sample = st.samples.get(idx).copied().unwrap_or(0.0) * st.volume;
                            st.position_frames += step;
                            if st.position_frames >= len {
                                st.position_frames = 0.0;
                            }
                            let v = (sample.clamp(-1.0, 1.0) * 32767.0) as i16;
                            for out in frame {
                                *out = v;
                            }
                        }
                    },
                    |err| eprintln!("circolate-gui audio error: {err}"),
                    None,
                )
            }
            SampleFormat::U16 => {
                let s = state.clone();
                device.build_output_stream(
                    &config,
                    move |data: &mut [u16], _| {
                        let mut st = s.lock().unwrap();
                        if !st.playing || st.samples.is_empty() {
                            for v in data.iter_mut() {
                                *v = 32768;
                            }
                            return;
                        }
                        let step = st.source_rate / output_rate;
                        let len = st.samples.len() as f64;
                        for frame in data.chunks_mut(channels) {
                            let idx = st.position_frames as usize;
                            let sample = st.samples.get(idx).copied().unwrap_or(0.0) * st.volume;
                            st.position_frames += step;
                            if st.position_frames >= len {
                                st.position_frames = 0.0;
                            }
                            let v = (sample.clamp(-1.0, 1.0) * 32767.0 + 32768.0) as u16;
                            for out in frame {
                                *out = v;
                            }
                        }
                    },
                    |err| eprintln!("circolate-gui audio error: {err}"),
                    None,
                )
            }
            format => {
                return Self {
                    state,
                    stream: None,
                    error: Some(format!("unsupported audio output format: {format:?}")),
                }
            }
        };

        let stream = match stream_result {
            Ok(stream) => stream,
            Err(e) => {
                return Self {
                    state,
                    stream: None,
                    error: Some(format!("audio output stream: {e}")),
                }
            }
        };
        let mut error = None;
        if let Err(e) = stream.play() {
            error = Some(format!("starting audio stream: {e}"));
        }
        Self {
            state,
            stream: Some(stream),
            error,
        }
    }

    fn set_samples(&self, samples: Vec<f32>, rate: u32) {
        let mut st = self.state.lock().unwrap();
        st.samples = Arc::new(samples);
        st.source_rate = rate.max(1) as f64;
        st.position_frames = 0.0;
        st.playing = false;
    }

    fn play(&self) {
        let mut st = self.state.lock().unwrap();
        st.playing = true;
    }

    fn pause(&self) {
        let mut st = self.state.lock().unwrap();
        st.playing = false;
    }

    fn stop(&self) {
        let mut st = self.state.lock().unwrap();
        st.playing = false;
        st.position_frames = 0.0;
    }

    fn seek_norm(&self, t: f32) {
        let mut st = self.state.lock().unwrap();
        let len = st.samples.len() as f64;
        st.position_frames = (t.clamp(0.0, 1.0) as f64 * len).max(0.0);
    }

    fn position_norm(&self) -> f32 {
        let st = self.state.lock().unwrap();
        if st.samples.is_empty() {
            0.0
        } else {
            (st.position_frames / st.samples.len() as f64) as f32
        }
    }

    fn is_playing(&self) -> bool {
        self.state.lock().unwrap().playing
    }

    fn volume(&self) -> f32 {
        self.state.lock().unwrap().volume
    }

    fn set_volume(&self, volume: f32) {
        let mut st = self.state.lock().unwrap();
        st.volume = volume.clamp(0.0, 1.0);
    }
}

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1320.0, 780.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Circolate Shape Editor",
        options,
        Box::new(|_cc| Box::new(App::new())),
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RegionKind {
    Instrument,
    Sample,
    Silence,
}

impl RegionKind {
    fn name(self) -> &'static str {
        match self {
            RegionKind::Instrument => "instrument: piano",
            RegionKind::Sample => "sample: pluck",
            RegionKind::Silence => "silence (shape keeps going)",
        }
    }
    fn color(self) -> Color32 {
        match self {
            RegionKind::Instrument => Color32::from_rgba_unmultiplied(127, 183, 216, 55),
            RegionKind::Sample => Color32::from_rgba_unmultiplied(184, 242, 138, 50),
            RegionKind::Silence => Color32::from_rgba_unmultiplied(138, 148, 158, 35),
        }
    }
    fn stroke(self) -> Color32 {
        match self {
            RegionKind::Instrument => Color32::from_rgb(127, 183, 216),
            RegionKind::Sample => Color32::from_rgb(184, 242, 138),
            RegionKind::Silence => Color32::from_rgb(138, 148, 158),
        }
    }
    fn cycle(self) -> Self {
        match self {
            RegionKind::Instrument => RegionKind::Sample,
            RegionKind::Sample => RegionKind::Silence,
            RegionKind::Silence => RegionKind::Instrument,
        }
    }
}

#[derive(Clone, Debug)]
struct Region {
    start_bar: f32, // 0-based
    end_bar: f32,
    kind: RegionKind,
}

#[derive(Clone, Copy, Debug)]
struct Point {
    x: f32,
    y: f32,
    h1: Vec2, // handle offset from point (incoming)
    h2: Vec2, // handle offset from point (outgoing)
}

impl Point {
    fn new(x: f32, y: f32) -> Self {
        Self {
            x,
            y,
            h1: Vec2::new(-42.0, 0.0),
            h2: Vec2::new(42.0, 0.0),
        }
    }
}

#[derive(Clone, Debug)]
struct TempoEvent {
    bar: f32,   // 0-based
    bpm: f32,
    label: String,
}

struct LoadedAudio {
    path: PathBuf,
    duration_s: f64,
    rate: u32,
    waveform_min: Vec<f32>,
    waveform_max: Vec<f32>,
}

struct App {
    points: Vec<Point>,
    regions: Vec<Region>,
    events: Vec<TempoEvent>,
    selected: Option<usize>,
    playing: bool,
    playhead_t: f32, // 0..1 across timeline
    last_tick: Instant,
    bpm: f32,
    bars: usize,
    snap: bool,
    status: String,
    show_waveform: bool,
    audio_path: String,
    loaded: Option<LoadedAudio>,
    audio: AudioPlayer,
}

impl App {
    fn new() -> Self {
        let mut app = Self {
            points: Vec::new(),
            regions: vec![
                Region { start_bar: 0.0, end_bar: 2.0, kind: RegionKind::Instrument },
                Region { start_bar: 2.0, end_bar: 4.0, kind: RegionKind::Instrument },
                Region { start_bar: 4.0, end_bar: 5.0, kind: RegionKind::Silence },
                Region { start_bar: 5.0, end_bar: 8.0, kind: RegionKind::Sample },
            ],
            events: vec![
                TempoEvent { bar: 0.0, bpm: 140.0, label: "tempo".to_owned() },
                TempoEvent { bar: 4.0, bpm: 150.0, label: "ramp".to_owned() },
            ],
            selected: None,
            playing: false,
            playhead_t: 0.0,
            last_tick: Instant::now(),
            bpm: 140.0,
            bars: 8,
            snap: true,
            status: "Drag points/handles. Double-click adds a point. Click a region to cycle source. Load audio to see waveform + detected tempo.".to_owned(),
            show_waveform: true,
            audio_path: String::new(),
            loaded: None,
            audio: AudioPlayer::new(),
        };
        app.reset_points();
        if let Some(e) = &app.audio.error {
            app.status = format!("{} (audio output unavailable: {e})", app.status);
        }
        app
    }

    fn reset_points(&mut self) {
        let pts = [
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
        ];
        self.points = pts.iter().map(|(x, y)| Point::new(*x, *y)).collect();
        for i in 0..self.points.len() {
            let slope = if i + 1 < self.points.len() {
                (self.points[i + 1].y - self.points[i].y) * 120.0
            } else if i > 0 {
                (self.points[i].y - self.points[i - 1].y) * 120.0
            } else {
                0.0
            };
            self.points[i].h1 = Vec2::new(-38.0, -slope * 0.15);
            self.points[i].h2 = Vec2::new(38.0, slope * 0.15);
        }
        self.selected = Some(2);
    }

    fn timeline_rect(&self, avail: Rect) -> Rect {
        let left = avail.left() + 62.0;
        let right = avail.right() - 24.0;
        let top = avail.top() + 52.0;
        let bottom = avail.bottom() - 86.0;
        Rect::from_min_max(Pos2::new(left, top), Pos2::new(right, bottom.max(top + 120.0)))
    }

    fn region_strip_rect(&self, plot: Rect, avail: Rect) -> Rect {
        Rect::from_min_max(
            Pos2::new(plot.left(), plot.bottom() + 28.0),
            Pos2::new(plot.right(), (plot.bottom() + 74.0).min(avail.bottom() - 8.0)),
        )
    }

    fn x_to_norm(&self, plot: Rect, x: f32) -> f32 {
        ((x - plot.left()) / plot.width()).clamp(0.0, 1.0)
    }
    fn y_to_norm(&self, plot: Rect, y: f32) -> f32 {
        ((y - plot.top()) / plot.height()).clamp(0.0, 1.0)
    }
    fn norm_to_pos(&self, plot: Rect, x: f32, y: f32) -> Pos2 {
        Pos2::new(plot.left() + x * plot.width(), plot.top() + y * plot.height())
    }
    fn norm_to_x(&self, plot: Rect, x: f32) -> f32 {
        plot.left() + x.clamp(0.0, 1.0) * plot.width()
    }
    fn point_pos(&self, plot: Rect, p: &Point) -> Pos2 {
        self.norm_to_pos(plot, p.x, p.y)
    }

    fn sort_points(&mut self) {
        self.points.sort_by(|a, b| a.x.partial_cmp(&b.x).unwrap_or(std::cmp::Ordering::Equal));
    }

    fn add_point_at(&mut self, plot: Rect, pos: Pos2) {
        let mut x = self.x_to_norm(plot, pos.x);
        let y = self.y_to_norm(plot, pos.y);
        if self.snap {
            let step = 1.0 / (self.bars as f32 * 4.0);
            x = (x / step).round() * step;
        }
        let mut p = Point::new(x.clamp(0.0, 1.0), y);
        p.h1 = Vec2::new(-34.0, 0.0);
        p.h2 = Vec2::new(34.0, 0.0);
        self.points.push(p);
        self.sort_points();
        self.selected = self
            .points
            .iter()
            .enumerate()
            .min_by(|a, b| (a.1.x - x).abs().partial_cmp(&(b.1.x - x).abs()).unwrap())
            .map(|(i, _)| i);
        self.status = format!("Added point at bar {:.2}", x * self.bars as f32 + 1.0);
    }

    fn curve_samples(&self, plot: Rect) -> Vec<Pos2> {
        let mut out = Vec::new();
        if self.points.is_empty() {
            return out;
        }
        if self.points.len() == 1 {
            out.push(self.point_pos(plot, &self.points[0]));
            return out;
        }
        for seg in 0..self.points.len() - 1 {
            let a = self.points[seg];
            let b = self.points[seg + 1];
            let p0 = self.norm_to_pos(plot, a.x, a.y);
            let p1 = p0 + a.h2;
            let p3 = self.norm_to_pos(plot, b.x, b.y);
            let p2 = p3 + b.h1;
            let steps = 28;
            for i in 0..=steps {
                if seg > 0 && i == 0 {
                    continue;
                }
                let t = i as f32 / steps as f32;
                out.push(cubic(p0, p1, p2, p3, t));
            }
        }
        out
    }

    fn playhead_x(&self, plot: Rect) -> f32 {
        self.norm_to_x(plot, self.playhead_t)
    }

    fn total_seconds(&self) -> f32 {
        if let Some(a) = &self.loaded {
            return a.duration_s as f32;
        }
        let beats = self.bars as f32 * 4.0;
        beats * 60.0 / self.bpm.max(1.0)
    }

    fn current_seconds(&self) -> f32 {
        self.playhead_t * self.total_seconds()
    }

    fn audio_ready(&self) -> bool {
        self.loaded.is_some() && self.audio.stream.is_some()
    }

    fn advance_playhead(&mut self, dt: f32) {
        if !self.playing {
            return;
        }
        if self.audio_ready() {
            self.playhead_t = self.audio.position_norm();
            return;
        }
        let total = self.total_seconds().max(0.001);
        self.playhead_t += dt / total;
        if self.playhead_t >= 1.0 {
            self.playhead_t = self.playhead_t.rem_euclid(1.0);
        }
    }

    fn toggle_play(&mut self) {
        if self.audio_ready() {
            if self.audio.is_playing() {
                self.audio.pause();
                self.playing = false;
                self.status = "Paused.".to_owned();
            } else {
                self.audio.play();
                self.playing = true;
                self.status = "Playing audio.".to_owned();
            }
        } else {
            self.playing = !self.playing;
            self.status = if self.playing {
                "Playing visual timeline (no audio output).".to_owned()
            } else {
                "Paused.".to_owned()
            };
        }
    }

    fn stop_playback(&mut self) {
        self.audio.stop();
        self.playing = false;
        self.playhead_t = 0.0;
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
                    self.bpm = first.bpm as f32;
                }

                let beats = duration_s as f32 * self.bpm / 60.0;
                self.bars = ((beats / 4.0).ceil() as usize).clamp(1, 512);

                self.events.clear();
                for split in &analysis.splits {
                    let bar = (split.time_s as f32 * self.bpm / 60.0) / 4.0;
                    let label = match split.kind {
                        circolate::formats::audio::analyze::SplitKind::Start => "start".to_owned(),
                        circolate::formats::audio::analyze::SplitKind::Reset => "reset".to_owned(),
                        circolate::formats::audio::analyze::SplitKind::Loop => "loop".to_owned(),
                    };
                    self.events.push(TempoEvent {
                        bar: bar.clamp(0.0, self.bars as f32),
                        bpm: split.bpm as f32,
                        label,
                    });
                }
                if self.events.is_empty() {
                    self.events.push(TempoEvent { bar: 0.0, bpm: self.bpm, label: "tempo".to_owned() });
                }

                let mut status = format!(
                    "Loaded {} ({:.2}s, {} Hz) — {} tempo markers",
                    path.display(),
                    duration_s,
                    rate,
                    self.events.len()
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
                self.playhead_t = 0.0;
                self.playing = false;
            }
            Err(e) => {
                self.status = format!("Audio load failed: {e:#}");
            }
        }
    }

    fn draw_grid(&self, ui: &mut egui::Ui, plot: Rect) {
        let painter = ui.painter_at(plot.expand2(Vec2::new(70.0, 40.0)));
        let grid = Color32::from_rgb(42, 49, 56);
        let bar = Color32::from_rgb(68, 78, 90);
        let text = Color32::from_rgb(150, 163, 174);

        let note_names = ["C6", "B5", "A5", "G5", "F5", "E5", "D5", "C5", "C4"];
        for i in 0..=8 {
            let t = i as f32 / 8.0;
            let y = plot.top() + t * plot.height();
            painter.line_segment([Pos2::new(plot.left(), y), Pos2::new(plot.right(), y)], Stroke::new(1.0_f32, grid));
            painter.text(Pos2::new(plot.left() - 38.0, y - 7.0), egui::Align2::LEFT_TOP, note_names[i], egui::FontId::proportional(10.0), text);
        }

        let bars = self.bars.max(1);
        for b in 0..=bars {
            let x = self.norm_to_x(plot, b as f32 / bars as f32);
            painter.line_segment([Pos2::new(x, plot.top()), Pos2::new(x, plot.bottom())], Stroke::new(1.2_f32, bar));
            painter.text(Pos2::new(x + 4.0, plot.bottom() + 4.0), egui::Align2::LEFT_TOP, format!("{}", b + 1), egui::FontId::proportional(11.0), text);
            if b < bars {
                for beat in 1..4 {
                    let x = self.norm_to_x(plot, (b as f32 + beat as f32 / 4.0) / bars as f32);
                    painter.line_segment([Pos2::new(x, plot.top()), Pos2::new(x, plot.bottom())], Stroke::new(1.0_f32, grid));
                }
            }
        }

        painter.text(
            Pos2::new(plot.left(), plot.top() - 22.0),
            egui::Align2::LEFT_TOP,
            "pitch / gesture over measures (shape continues through regions)",
            egui::FontId::proportional(11.0),
            Color32::from_rgb(150, 163, 174),
        );
    }

    fn draw_waveform(&self, ui: &mut egui::Ui, plot: Rect) {
        if !self.show_waveform {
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
                let x0 = plot.left() + t0 * plot.width();
                let x1 = plot.left() + t1 * plot.width();
                let y0 = mid - audio.waveform_max[i] * amp;
                let y1 = mid - audio.waveform_min[i] * amp;
                painter.rect_filled(Rect::from_min_max(Pos2::new(x0, y0.min(y1)), Pos2::new(x1.max(x0 + 1.0), y0.max(y1))), 0.0, color);
            }
            painter.text(
                Pos2::new(plot.left() + 6.0, plot.top() + 6.0),
                egui::Align2::LEFT_TOP,
                format!("waveform: {}", audio.path.file_name().and_then(|s| s.to_str()).unwrap_or("audio")),
                egui::FontId::proportional(10.0),
                Color32::from_rgba_unmultiplied(170, 190, 170, 170),
            );
        } else {
            // placeholder
            let n = 260;
            let mut pts = Vec::with_capacity(n);
            for i in 0..n {
                let t = i as f32 / (n - 1) as f32;
                let a = 18.0 + 22.0 * (t * std::f32::consts::PI * 1.2).sin() + 8.0 * (t * std::f32::consts::PI * 9.0).sin();
                let y = mid + (t * std::f32::consts::PI * 56.0).sin() * a * (0.45 + 0.55 * (t * std::f32::consts::PI * 2.0).sin());
                let x = plot.left() + t * plot.width();
                pts.push(Pos2::new(x, y.clamp(plot.top() + 8.0, plot.bottom() - 8.0)));
            }
            painter.add(egui::Shape::line(pts, Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(126, 139, 122, 70))));
            painter.text(Pos2::new(plot.left() + 6.0, plot.top() + 6.0), egui::Align2::LEFT_TOP, "faint waveform/context behind (load audio to replace)", egui::FontId::proportional(10.0), Color32::from_rgba_unmultiplied(150, 163, 174, 140));
        }
    }

    fn draw_event_strip(&mut self, ui: &mut egui::Ui, plot: Rect) {
        let y = plot.top() - 30.0;
        let painter = ui.painter_at(Rect::from_min_max(Pos2::new(plot.left(), y - 4.0), Pos2::new(plot.right(), plot.top() - 2.0)));
        painter.text(
            Pos2::new(plot.left(), y - 16.0),
            egui::Align2::LEFT_TOP,
            "Song/Event strip: shared, measure-attached (tempo/markers). Click to select; drag to move.",
            egui::FontId::proportional(10.0),
            Color32::from_rgb(120, 132, 143),
        );

        let bars = self.bars.max(1) as f32;
        let mut drag_to: Option<(usize, f32)> = None;
        for i in 0..self.events.len() {
            let (bar0, bpm, label) = {
                let ev = &self.events[i];
                (ev.bar, ev.bpm, ev.label.clone())
            };
            let x = self.norm_to_x(plot, bar0 / bars);
            let rect = Rect::from_center_size(Pos2::new(x, y + 6.0), Vec2::new(74.0, 20.0));
            let resp = ui.interact(rect, ui.id().with(("ev", i)), Sense::click_and_drag());
            if resp.dragged() {
                let delta = resp.drag_delta();
                let bar = (bar0 + delta.x / plot.width() * bars).clamp(0.0, bars);
                let bar = if self.snap { (bar * 4.0).round() / 4.0 } else { bar };
                drag_to = Some((i, bar));
            }
            let color = if resp.hovered() || resp.dragged() {
                Color32::from_rgb(255, 210, 120)
            } else {
                Color32::from_rgb(210, 170, 90)
            };
            painter.rect_filled(rect, 4.0, Color32::from_rgba_unmultiplied(70, 55, 20, 180));
            painter.rect_stroke(rect, 4.0, Stroke::new(1.0_f32, color));
            painter.text(
                rect.center() - Vec2::new(32.0, 6.0),
                egui::Align2::LEFT_TOP,
                format!("{} {:.0}", label, bpm),
                egui::FontId::proportional(10.0),
                color,
            );
            painter.line_segment(
                [Pos2::new(x, y + 16.0), Pos2::new(x, plot.top())],
                Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(210, 170, 90, 50)),
            );
        }
        if let Some((i, bar)) = drag_to {
            if let Some(ev) = self.events.get_mut(i) {
                ev.bar = bar;
                self.status = format!("Tempo marker {} -> bar {:.2}", i + 1, bar + 1.0);
            }
        }
    }

    fn draw_regions(&mut self, ui: &mut egui::Ui, plot: Rect, avail: Rect) {
        let strip = self.region_strip_rect(plot, avail);
        let painter = ui.painter_at(strip.expand(4.0));
        painter.text(
            Pos2::new(strip.left(), strip.top() - 18.0),
            egui::Align2::LEFT_TOP,
            "source regions (click to cycle; shape continues underneath)",
            egui::FontId::proportional(10.0),
            Color32::from_rgb(150, 163, 174),
        );

        let mut clicked: Option<usize> = None;
        let bars = self.bars.max(1) as f32;
        for (i, r) in self.regions.iter().enumerate() {
            let x0 = self.norm_to_x(plot, r.start_bar / bars);
            let x1 = self.norm_to_x(plot, r.end_bar / bars);
            let rect = Rect::from_min_max(Pos2::new(x0 + 1.0, strip.top()), Pos2::new(x1 - 1.0, strip.bottom()));
            let resp = ui.interact(rect, ui.id().with(("region", i)), Sense::click());
            if resp.clicked() {
                clicked = Some(i);
            }
            let fill = if resp.hovered() {
                let c = r.kind.color();
                Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), (c.a() as u16 + 25).min(255) as u8)
            } else {
                r.kind.color()
            };
            painter.rect_filled(rect, 4.0, fill);
            painter.rect_stroke(rect, 4.0, Stroke::new(1.0_f32, r.kind.stroke()));
            painter.text(
                Pos2::new(rect.left() + 8.0, rect.top() + 7.0),
                egui::Align2::LEFT_TOP,
                r.kind.name(),
                egui::FontId::proportional(12.0),
                Color32::from_rgb(220, 228, 234),
            );
            painter.text(
                Pos2::new(rect.left() + 8.0, rect.top() + 26.0),
                egui::Align2::LEFT_TOP,
                format!("bars {}-{}", r.start_bar as usize + 1, r.end_bar as usize + 1),
                egui::FontId::proportional(10.0),
                Color32::from_rgb(150, 163, 174),
            );
        }

        if let Some(i) = clicked {
            if let Some(r) = self.regions.get_mut(i) {
                r.kind = r.kind.cycle();
                self.status = format!("Region {}: {}", i + 1, r.kind.name());
            }
        }
    }

    fn draw_curve(&mut self, ui: &mut egui::Ui, plot: Rect) {
        let samples = self.curve_samples(plot);
        let painter = ui.painter_at(plot.expand(8.0));

        if samples.len() >= 2 {
            let mut fill = samples.clone();
            fill.push(Pos2::new(samples.last().unwrap().x, plot.bottom()));
            fill.push(Pos2::new(samples.first().unwrap().x, plot.bottom()));
            painter.add(egui::Shape::convex_polygon(fill, Color32::from_rgba_unmultiplied(120, 180, 150, 22), Stroke::NONE));
            painter.add(egui::Shape::line(samples, Stroke::new(2.5_f32, Color32::from_rgb(143, 211, 255))));
        }

        let point_ids: Vec<_> = self.points.iter().enumerate().map(|(i, _)| i).collect();
        for i in point_ids {
            let ppos = self.point_pos(plot, &self.points[i]);
            let h1 = ppos + self.points[i].h1;
            let h2 = ppos + self.points[i].h2;
            let selected = self.selected == Some(i);
            let handle_color = Color32::from_rgb(255, 191, 105);
            let handle_line = Color32::from_rgba_unmultiplied(255, 191, 105, 120);

            if i > 0 {
                painter.line_segment([ppos, h1], Stroke::new(1.0_f32, handle_line));
                let r = Rect::from_center_size(h1, Vec2::splat(14.0));
                let resp = ui.interact(r, ui.id().with(("h1", i)), Sense::drag());
                if resp.dragged() {
                    self.selected = Some(i);
                    let delta = resp.drag_delta();
                    self.points[i].h1 += delta;
                }
                painter.circle_filled(h1, 4.5, handle_color);
            }
            if i + 1 < self.points.len() {
                painter.line_segment([ppos, h2], Stroke::new(1.0_f32, handle_line));
                let r = Rect::from_center_size(h2, Vec2::splat(14.0));
                let resp = ui.interact(r, ui.id().with(("h2", i)), Sense::drag());
                if resp.dragged() {
                    self.selected = Some(i);
                    let delta = resp.drag_delta();
                    self.points[i].h2 += delta;
                }
                painter.circle_filled(h2, 4.5, handle_color);
            }

            let pr = Rect::from_center_size(ppos, Vec2::splat(18.0));
            let resp = ui.interact(pr, ui.id().with(("pt", i)), Sense::click_and_drag());
            if resp.dragged() {
                self.selected = Some(i);
                let delta = resp.drag_delta();
                self.points[i].x = (self.points[i].x + delta.x / plot.width()).clamp(0.0, 1.0);
                self.points[i].y = (self.points[i].y + delta.y / plot.height()).clamp(0.0, 1.0);
                if self.snap && !resp.dragged_by(egui::PointerButton::Secondary) {
                    let step = 1.0 / (self.bars as f32 * 8.0);
                    self.points[i].x = (self.points[i].x / step).round() * step;
                }
                if i == 0 { self.points[i].x = 0.0; }
                if i + 1 == self.points.len() { self.points[i].x = 1.0; }
            }
            if resp.clicked() {
                self.selected = Some(i);
            }
            let color = if selected { Color32::from_rgb(180, 235, 255) } else { Color32::from_rgb(143, 211, 255) };
            painter.circle_filled(ppos, 6.5, color);
            painter.circle_stroke(ppos, 6.5, Stroke::new(1.5_f32, Color32::from_rgb(20, 28, 34)));
        }

        if ui.input(|i| i.pointer.any_released()) {
            if let Some(sel) = self.selected {
                let sx = self.points.get(sel).map(|p| p.x).unwrap_or(0.0);
                self.sort_points();
                self.selected = self
                    .points
                    .iter()
                    .enumerate()
                    .min_by(|a, b| (a.1.x - sx).abs().partial_cmp(&(b.1.x - sx).abs()).unwrap())
                    .map(|(i, _)| i);
            } else {
                self.sort_points();
            }
        }
    }

    fn draw_playhead(&mut self, ui: &mut egui::Ui, plot: Rect) {
        let x = self.playhead_x(plot);
        let painter = ui.painter_at(plot.expand2(Vec2::new(10.0, 30.0)));
        painter.line_segment(
            [Pos2::new(x, plot.top() - 28.0), Pos2::new(x, plot.bottom() + 80.0)],
            Stroke::new(1.5_f32, Color32::from_rgba_unmultiplied(255, 220, 120, 180)),
        );
        let tri = vec![
            Pos2::new(x - 7.0, plot.top() - 28.0),
            Pos2::new(x + 7.0, plot.top() - 28.0),
            Pos2::new(x, plot.top() - 16.0),
        ];
        painter.add(egui::Shape::convex_polygon(tri, Color32::from_rgb(255, 220, 120), Stroke::NONE));

        let handle = Rect::from_center_size(Pos2::new(x, plot.top() - 22.0), Vec2::new(18.0, 18.0));
        let resp = ui.interact(handle, ui.id().with("playhead"), Sense::drag());
        if resp.dragged() {
            if let Some(pos) = resp.interact_pointer_pos() {
                self.set_playhead(self.x_to_norm(plot, pos.x));
            }
        }
    }

    fn handle_canvas_input(&mut self, ui: &mut egui::Ui, plot: Rect) {
        let resp = ui.interact(plot, ui.id().with("canvas"), Sense::click());
        if resp.double_clicked() {
            if let Some(pos) = resp.interact_pointer_pos() {
                self.add_point_at(plot, pos);
            }
        } else if resp.clicked() {
            if let Some(pos) = resp.interact_pointer_pos() {
                if (pos.y - plot.top()).abs() < 18.0 {
                    self.set_playhead(self.x_to_norm(plot, pos.x));
                    self.status = format!("Playhead: bar {:.2}", self.playhead_t * self.bars as f32 + 1.0);
                }
            }
        }
    }

    fn inspector(&mut self, ui: &mut egui::Ui) {
        ui.heading("Inspector");
        ui.label("Gesture-first: curve = shape; regions assign source.");
        ui.separator();

        ui.label("Audio (decode + BPM analysis via circolate core)");
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.audio_path).desired_width(180.0).hint_text("path/to/audio.ogg"));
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
        ui.horizontal(|ui| {
            ui.label("BPM");
            ui.add(egui::DragValue::new(&mut self.bpm).clamp_range(40.0..=300.0).speed(0.2));
            ui.label("Bars");
            let mut bars = self.bars as i32;
            if ui.add(egui::DragValue::new(&mut bars).clamp_range(1..=256)).changed() {
                self.bars = bars as usize;
            }
        });
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.snap, "snap");
            ui.checkbox(&mut self.show_waveform, "waveform");
        });
        ui.horizontal(|ui| {
            if ui.button(if self.playing { "Pause" } else { "Play" }).clicked() {
                self.toggle_play();
            }
            if ui.button("Stop").clicked() {
                self.stop_playback();
                self.status = "Stopped.".to_owned();
            }
            if ui.button("Add point").clicked() {
                self.points.push(Point::new(0.5, 0.5));
                self.sort_points();
            }
            if ui.button("Reset").clicked() {
                self.stop_playback();
                self.reset_points();
                self.status = "Reset.".to_owned();
            }
        });

        ui.separator();
        let beat = self.playhead_t * self.bars as f32 * 4.0;
        let bar = (beat / 4.0).floor() as usize + 1;
        let beat_in_bar = (beat % 4.0).floor() as usize + 1;
        let tick = ((beat % 1.0) * 4.0).floor() as usize;
        let seconds = self.current_seconds();
        ui.monospace(format!("pos {:03}.{}.{}  {:06.2}s  {:.1} BPM", bar, beat_in_bar, tick, seconds, self.bpm));

        if let Some(i) = self.selected {
            if let Some(p) = self.points.get(i) {
                ui.separator();
                ui.label(format!("Selected point {}", i + 1));
                ui.monospace(format!("bar {:.3}  pitch-norm {:.3}", p.x * self.bars as f32 + 1.0, 1.0 - p.y));
            }
        }

        ui.separator();
        ui.label("Events (tempo/markers)");
        if ui.button("Add tempo marker").clicked() {
            self.events.push(TempoEvent { bar: self.playhead_t * self.bars as f32, bpm: self.bpm, label: "tempo".to_owned() });
        }
        let mut remove: Option<usize> = None;
        for (i, ev) in self.events.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                ui.label(format!("#{}", i + 1));
                ui.add(egui::DragValue::new(&mut ev.bar).clamp_range(0.0..=self.bars as f32).speed(0.05).prefix("bar "));
                ui.add(egui::DragValue::new(&mut ev.bpm).clamp_range(20.0..=400.0).speed(0.1).suffix(" bpm"));
                if ui.small_button("x").clicked() { remove = Some(i); }
            });
        }
        if let Some(i) = remove { self.events.remove(i); }

        ui.separator();
        ui.small("Notes: instruments get lanes/regions; song-wide things belong on the measure event strip. Project save/load + Halotext import/export come next.");
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let now = Instant::now();
        let dt = (now - self.last_tick).as_secs_f32().min(0.05);
        self.last_tick = now;
        self.advance_playhead(dt);
        if self.playing {
            ctx.request_repaint();
        }

        if !ctx.wants_keyboard_input()
            && ctx.input(|i| i.key_pressed(egui::Key::Space) && !i.modifiers.any())
        {
            self.toggle_play();
        }

        egui::TopBottomPanel::top("top").show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.strong("Circolate Shape Editor");
                ui.separator();
                ui.label("Mode: Shape");
                ui.separator();
                ui.label("measure-first  •  curve = gesture  •  regions = source/silence");
                ui.separator();
                if let Some(a) = &self.loaded {
                    ui.label(format!("audio: {}", a.path.file_name().and_then(|s| s.to_str()).unwrap_or("loaded")));
                } else {
                    ui.label("no audio loaded");
                }
            });
        });

        egui::SidePanel::right("inspector").resizable(true).default_width(340.0).show(ctx, |ui| {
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

            ui.painter().rect_filled(avail, 0.0, Color32::from_rgb(17, 20, 23));
            ui.painter().rect_filled(plot, 6.0, Color32::from_rgb(24, 29, 34));
            ui.painter().rect_stroke(plot, 6.0, Stroke::new(1.0_f32, Color32::from_rgb(42, 51, 59)));

            self.draw_grid(ui, plot);
            self.draw_waveform(ui, plot);
            self.draw_event_strip(ui, plot);
            self.draw_regions(ui, plot, avail);
            self.handle_canvas_input(ui, plot);
            self.draw_curve(ui, plot);
            self.draw_playhead(ui, plot);
        });
    }
}

fn downsample_waveform(mono: &[f32], bins: usize) -> (Vec<f32>, Vec<f32>) {
    if mono.is_empty() || bins == 0 {
        return (vec![0.0; bins.max(1)], vec![0.0; bins.max(1)]);
    }
    let bins = bins.min(mono.len()).max(1);
    let mut mins = Vec::with_capacity(bins);
    let mut maxs = Vec::with_capacity(bins);
    for i in 0..bins {
        let start = i * mono.len() / bins;
        let end = ((i + 1) * mono.len() / bins).max(start + 1).min(mono.len());
        let mut lo = 1.0f32;
        let mut hi = -1.0f32;
        for &s in &mono[start..end] {
            if s < lo { lo = s; }
            if s > hi { hi = s; }
        }
        mins.push(lo.clamp(-1.0, 1.0));
        maxs.push(hi.clamp(-1.0, 1.0));
    }
    (mins, maxs)
}

fn cubic(p0: Pos2, p1: Pos2, p2: Pos2, p3: Pos2, t: f32) -> Pos2 {
    let it = 1.0 - t;
    let a = it * it * it;
    let b = 3.0 * it * it * t;
    let c = 3.0 * it * t * t;
    let d = t * t * t;
    Pos2::new(
        a * p0.x + b * p1.x + c * p2.x + d * p3.x,
        a * p0.y + b * p1.y + c * p2.y + d * p3.y,
    )
}
