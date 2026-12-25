//! Mono preview playback and waveform helpers for the editor.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, Stream, StreamConfig};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

pub struct LoadedAudio {
    pub path: PathBuf,
    pub duration_s: f64,
    pub rate: u32,
    pub waveform_min: Vec<f32>,
    pub waveform_max: Vec<f32>,
}

struct PlaybackState {
    samples: Arc<Vec<f32>>,
    source_rate: f64,
    position_frames: f64,
    playing: bool,
    /// Playback speed multiplier. Positive plays forward, negative plays reverse.
    speed: f32,
    volume: f32,
    muted: bool,
}

pub struct AudioPlayer {
    state: Arc<Mutex<PlaybackState>>,
    pub stream: Option<Stream>,
    pub error: Option<String>,
}

impl AudioPlayer {
    pub fn new() -> Self {
        let state = Arc::new(Mutex::new(PlaybackState {
            samples: Arc::new(Vec::new()),
            source_rate: 44_100.0,
            position_frames: 0.0,
            playing: false,
            speed: 1.0,
            volume: 0.45,
            muted: false,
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
                        let step = st.source_rate / output_rate * st.speed as f64;
                        let len = st.samples.len() as f64;
                        let gain = if st.muted { 0.0 } else { st.volume };
                        for frame in data.chunks_mut(channels) {
                            let idx = st.position_frames.floor().clamp(0.0, len - 1.0) as usize;
                            let sample = st.samples.get(idx).copied().unwrap_or(0.0) * gain;
                            st.position_frames += step;
                            if st.position_frames >= len {
                                st.position_frames -= len;
                            } else if st.position_frames < 0.0 {
                                st.position_frames += len;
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
                        let step = st.source_rate / output_rate * st.speed as f64;
                        let len = st.samples.len() as f64;
                        let gain = if st.muted { 0.0 } else { st.volume };
                        for frame in data.chunks_mut(channels) {
                            let idx = st.position_frames.floor().clamp(0.0, len - 1.0) as usize;
                            let sample = st.samples.get(idx).copied().unwrap_or(0.0) * gain;
                            st.position_frames += step;
                            if st.position_frames >= len {
                                st.position_frames -= len;
                            } else if st.position_frames < 0.0 {
                                st.position_frames += len;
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
                        let step = st.source_rate / output_rate * st.speed as f64;
                        let len = st.samples.len() as f64;
                        let gain = if st.muted { 0.0 } else { st.volume };
                        for frame in data.chunks_mut(channels) {
                            let idx = st.position_frames.floor().clamp(0.0, len - 1.0) as usize;
                            let sample = st.samples.get(idx).copied().unwrap_or(0.0) * gain;
                            st.position_frames += step;
                            if st.position_frames >= len {
                                st.position_frames -= len;
                            } else if st.position_frames < 0.0 {
                                st.position_frames += len;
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

    pub fn set_samples(&self, samples: Vec<f32>, rate: u32) {
        let mut st = self.state.lock().unwrap();
        st.samples = Arc::new(samples);
        st.source_rate = rate.max(1) as f64;
        st.position_frames = 0.0;
        st.playing = false;
    }

    /// Set the playback speed. 0 = pause, positive = forward, negative = reverse.
    pub fn set_speed(&self, speed: f32) {
        let mut st = self.state.lock().unwrap();
        st.speed = speed;
        st.playing = speed != 0.0;
    }

    pub fn pause(&self) {
        let mut st = self.state.lock().unwrap();
        st.playing = false;
    }

    pub fn stop(&self) {
        let mut st = self.state.lock().unwrap();
        st.playing = false;
        st.position_frames = 0.0;
    }

    pub fn seek_norm(&self, t: f32) {
        let mut st = self.state.lock().unwrap();
        let len = st.samples.len() as f64;
        st.position_frames = (t.clamp(0.0, 1.0) as f64 * len).max(0.0);
    }

    pub fn position_norm(&self) -> f32 {
        let st = self.state.lock().unwrap();
        if st.samples.is_empty() {
            0.0
        } else {
            (st.position_frames / st.samples.len() as f64) as f32
        }
    }

    pub fn volume(&self) -> f32 {
        self.state.lock().unwrap().volume
    }

    pub fn set_volume(&self, volume: f32) {
        let mut st = self.state.lock().unwrap();
        st.volume = volume.clamp(0.0, 1.0);
    }

    pub fn muted(&self) -> bool {
        self.state.lock().unwrap().muted
    }

    pub fn set_muted(&self, muted: bool) {
        self.state.lock().unwrap().muted = muted;
    }
}

pub fn downsample_waveform(mono: &[f32], bins: usize) -> (Vec<f32>, Vec<f32>) {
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
            if s < lo {
                lo = s;
            }
            if s > hi {
                hi = s;
            }
        }
        mins.push(lo.clamp(-1.0, 1.0));
        maxs.push(hi.clamp(-1.0, 1.0));
    }
    (mins, maxs)
}
