//! Onset-based tempo tracking for plain audio.
//!
//! This is deliberately dependency-free: a small radix-2 FFT feeds a
//! spectral-flux onset envelope, then peaks in that envelope give beat
//! intervals.  Each interval is folded into the search octave and a
//! weighted median over a short window follows continuous tempo ramps
//! without sticking to a half/double-time candidate.

use std::path::Path;

use serde::Serialize;

use super::decode::{decode_file, DecodedAudioFile};

const FRAME: usize = 1024;
/// Smaller hop means finer BPM resolution: at 48 kHz this is 187.5 frames/s
/// instead of 93.75, so a 150 ms eighth note is not quantised by 10.7 ms.
const HOP: usize = 256;
const HOP_S: f64 = 0.25;
/// Radius around each output time used to collect beat-interval estimates.
const OBS_WINDOW_S: f64 = 1.5;
/// Minimum separation and prominence of an onset peak in the z-scored flux.
const PEAK_DISTANCE_S: f64 = 0.08;
const PEAK_PROMINENCE: f32 = 0.5;

/// Beat-grid ramp fitting.  Onsets are grouped into the beat subdivisions
/// that best explain them; when two grids explain the audio almost equally,
/// the smaller tempo change wins.  This is the "keep time with the kick"
/// behaviour: fast hats are treated as subdivisions rather than new beats.
const FIT_STEP_BPM: f64 = 2.0;
const FIT_SLOPE_PRIOR: f64 = 0.05;
const FIT_TRIM: f64 = 0.7;
const SUBDIVISIONS: [f64; 4] = [1.0, 2.0, 4.0, 8.0];

/// Most songs place their beat on quarter notes while dense percussion
/// produces onsets at eighth/sixteenth intervals.  Searching only up to
/// 200 BPM folds those higher onsets back to the musical beat instead of
/// reporting 270-400 BPM "beats" that are really subdivisions.
pub const DEFAULT_MIN_BPM: f64 = 60.0;
pub const DEFAULT_MAX_BPM: f64 = 200.0;

/// Onset envelopes split by frequency.  The beat grid is scored using all of
/// them: low kick/bass, mid-range body and high hats all reinforce the same
/// pulse, while no single band has to carry the whole tempo estimate.
#[derive(Clone, Debug)]
struct Envelopes {
    full: Vec<f32>,
    low: Vec<f32>,
    mid: Vec<f32>,
    high: Vec<f32>,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct TempoPoint {
    pub time_s: f64,
    pub bpm: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum SplitKind {
    Start,
    Reset,
    /// A repeated section restarts; often too small a tempo step to detect
    /// from BPM alone, so it is found from onset-envelope autocorrelation.
    Loop,
}

#[derive(Clone, Debug, Serialize)]
pub struct BpmSplit {
    pub time_s: f64,
    pub bpm: f64,
    pub kind: SplitKind,
}

#[derive(Clone, Debug, Serialize)]
pub struct BpmAnalysis {
    pub initial_bpm: f64,
    pub points: Vec<TempoPoint>,
    pub splits: Vec<BpmSplit>,
    /// One `(beat, bpm)` entry per integer beat, used to place shims.
    pub beat_bpm: Vec<(f64, f64)>,
    pub total_beats: f64,
    pub duration_s: f64,
}

pub fn analyze_path(path: &Path, min_bpm: f64, max_bpm: f64) -> anyhow::Result<BpmAnalysis> {
    Ok(analyze_decoded(&decode_file(path)?, min_bpm, max_bpm))
}

pub fn analyze_decoded(decoded: &DecodedAudioFile, min_bpm: f64, max_bpm: f64) -> BpmAnalysis {
    analyze_mono(
        &decoded.mono,
        decoded.rate as f64,
        min_bpm,
        max_bpm,
        decoded.duration_s,
    )
}

pub fn analyze_mono(
    samples: &[f32],
    rate: f64,
    min_bpm: f64,
    max_bpm: f64,
    duration_s: f64,
) -> BpmAnalysis {
    let envelopes = onset_envelopes(samples, rate);
    let fps = rate / HOP as f64;
    let peaks = find_peaks(&envelopes.full, &envelopes, fps);
    let mut curve = track_tempo(&envelopes, fps, min_bpm, max_bpm, duration_s);
    // The first analysis window is centred several seconds in.  Extend the
    // first BPM back to t=0 so the beat grid and exported shims start at the
    // beginning of the file rather than after the window.
    if curve.first().is_some_and(|p| p.time_s > 0.0) {
        let first = curve[0];
        curve.insert(0, TempoPoint { time_s: 0.0, bpm: first.bpm });
    }
    let mut splits = find_splits_with_loops(&curve, samples, rate, duration_s);
    fit_beat_grid_ramps(&mut curve, &splits, &peaks, min_bpm, max_bpm, fps);
    for split in &mut splits {
        split.bpm = bpm_at_time(&curve, split.time_s);
    }
    let (beat_bpm, total_beats) = beat_grid(&curve);

    let initial_bpm = curve
        .first()
        .map(|p| p.bpm)
        .unwrap_or(120.0)
        .max(1e-6);

    crate::log_event!(
        "audio.analyze.done",
        initial_bpm: format!("{initial_bpm:.2}"),
        splits: splits.len().to_string(),
        beats: format!("{total_beats:.2}")
    );
    for s in &splits {
        crate::log_event!(
            "audio.analyze.split",
            time: format!("{:.3}", s.time_s),
            bpm: format!("{:.2}", s.bpm),
            kind: match s.kind {
                SplitKind::Start => "start".to_string(),
                SplitKind::Reset => "reset".to_string(),
                SplitKind::Loop => "loop".to_string(),
            }
        );
    }

    BpmAnalysis {
        initial_bpm,
        points: curve,
        splits,
        beat_bpm,
        total_beats,
        duration_s,
    }
}

// ── onset envelope ─────────────────────────────────────────────────────

fn onset_envelopes(samples: &[f32], rate: f64) -> Envelopes {
    let mut window = vec![0.0f32; FRAME];
    for i in 0..FRAME {
        window[i] = (0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / (FRAME - 1) as f64).cos()) as f32;
    }

    let bin_hz = rate / FRAME as f64;
    let low_end = ((250.0 / bin_hz).round() as usize).clamp(1, FRAME / 2);
    let mid_end = ((1000.0 / bin_hz).round() as usize).clamp(low_end + 1, FRAME / 2);
    let high_end = ((4000.0 / bin_hz).round() as usize).clamp(mid_end + 1, FRAME / 2);

    let mut prev_mag: Option<Vec<f32>> = None;
    let mut full_flux: Vec<f32> = Vec::new();
    let mut low_flux: Vec<f32> = Vec::new();
    let mut mid_flux: Vec<f32> = Vec::new();
    let mut high_flux: Vec<f32> = Vec::new();

    let mut start = 0usize;
    while start + FRAME <= samples.len() {
        let mut re = vec![0.0f32; FRAME];
        let mut im = vec![0.0f32; FRAME];
        for i in 0..FRAME {
            re[i] = samples[start + i] * window[i];
        }
        fft(&mut re, &mut im);

        let mag: Vec<f32> = (0..FRAME / 2)
            .map(|i| (re[i] * re[i] + im[i] * im[i]).sqrt())
            .collect();
        if let Some(prev) = &prev_mag {
            let mut full = 0.0f32;
            let mut low = 0.0f32;
            let mut mid = 0.0f32;
            let mut high = 0.0f32;
            for i in 0..mag.len() {
                let delta = (mag[i] - prev[i]).max(0.0);
                full += delta;
                if i >= 1 && i < low_end {
                    low += delta;
                } else if i < mid_end {
                    mid += delta;
                } else if i < high_end {
                    high += delta;
                }
            }
            full_flux.push(full);
            low_flux.push(low);
            mid_flux.push(mid);
            high_flux.push(high);
        }
        prev_mag = Some(mag);
        start += HOP;
    }

    Envelopes {
        full: normalize_flux(full_flux),
        low: normalize_flux(low_flux),
        mid: normalize_flux(mid_flux),
        high: normalize_flux(high_flux),
    }
}

fn normalize_flux(mut flux: Vec<f32>) -> Vec<f32> {
    if flux.len() < 8 {
        return vec![0.0; 8];
    }

    // Log compression keeps loud transients from drowning quieter beats.
    for v in &mut flux {
        *v = (1.0 + 50.0 * (*v).max(0.0)).ln() as f32;
    }
    let mean = flux.iter().sum::<f32>() / flux.len() as f32;
    let var = flux.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / flux.len() as f32;
    let std = var.sqrt().max(1e-9);
    for v in &mut flux {
        *v = (*v - mean) / std;
    }

    // Small Gaussian-ish smoothing before peak picking.
    let mut smooth = vec![0.0f32; flux.len()];
    for i in 0..flux.len() {
        let w = [1.0f32, 4.0, 6.0, 4.0, 1.0];
        let mut sum = 0.0f32;
        let mut norm = 0.0f32;
        for (k, weight) in w.iter().enumerate() {
            let j = i as isize + k as isize - 2;
            if j >= 0 && (j as usize) < flux.len() {
                sum += flux[j as usize] * weight;
                norm += weight;
            }
        }
        smooth[i] = sum / norm;
    }
    smooth
}

fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    debug_assert!(n.is_power_of_two());

    // Bit-reversal permutation.
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }

    let mut len = 2usize;
    while len <= n {
        let ang = -2.0 * std::f64::consts::PI / len as f64;
        let wlen_re = ang.cos() as f32;
        let wlen_im = ang.sin() as f32;
        let mut i = 0usize;
        while i < n {
            let mut wr = 1.0f32;
            let mut wi = 0.0f32;
            for k in 0..len / 2 {
                let u_re = re[i + k];
                let u_im = im[i + k];
                let v_re = re[i + k + len / 2] * wr - im[i + k + len / 2] * wi;
                let v_im = re[i + k + len / 2] * wi + im[i + k + len / 2] * wr;
                re[i + k] = u_re + v_re;
                im[i + k] = u_im + v_im;
                re[i + k + len / 2] = u_re - v_re;
                im[i + k + len / 2] = u_im - v_im;
                let next_wr = wr * wlen_re - wi * wlen_im;
                wi = wr * wlen_im + wi * wlen_re;
                wr = next_wr;
            }
            i += len;
        }
        len *= 2;
    }
}

// ── tempo tracking ─────────────────────────────────────────────────────

#[derive(Clone, Copy)]
struct Peak {
    /// Fractional frame position from parabolic interpolation.
    frame: f64,
    prominence: f32,
    /// Combined salience across the frequency bands.
    salience: f32,
}

#[derive(Clone, Copy)]
struct Observation {
    time_s: f64,
    bpm: f64,
    weight: f32,
}

/// How far a peak rises above the lower of its two surrounding valleys.
fn peak_prominence(envelope: &[f32], idx: usize) -> f32 {
    let height = envelope[idx];
    let mut left_min = height;
    let mut j = idx;
    while j > 0 {
        j -= 1;
        if envelope[j] >= height {
            break;
        }
        left_min = left_min.min(envelope[j]);
    }
    let mut right_min = height;
    let mut j = idx;
    while j + 1 < envelope.len() {
        j += 1;
        if envelope[j] >= height {
            break;
        }
        right_min = right_min.min(envelope[j]);
    }
    height - left_min.max(right_min)
}

/// Fold a raw onset interval into the search octave by halving/doubling.
fn fold_bpm(mut bpm: f64, min_bpm: f64, max_bpm: f64) -> Option<f64> {
    if !bpm.is_finite() || bpm <= 0.0 {
        return None;
    }
    for _ in 0..16 {
        if bpm > max_bpm {
            bpm *= 0.5;
        } else if bpm < min_bpm {
            bpm *= 2.0;
        } else {
            return Some(bpm);
        }
    }
    None
}

/// Pick prominent full-band onsets, then measure each one's salience across
/// the low/mid/high envelopes.  A grid fit can then give more weight to an
/// accent that is loud in several bands instead of treating every tiny hat
/// as equally beat-worthy.
fn find_peaks(envelope: &[f32], bands: &Envelopes, fps: f64) -> Vec<Peak> {
    let min_dist = ((PEAK_DISTANCE_S * fps).round() as usize).max(1);
    let mut peaks: Vec<Peak> = Vec::new();

    for i in 1..envelope.len().saturating_sub(1) {
        let left = envelope[i - 1];
        let height = envelope[i];
        let right = envelope[i + 1];
        if height <= left || height <= right {
            continue;
        }
        let prominence = peak_prominence(envelope, i);
        if prominence < PEAK_PROMINENCE {
            continue;
        }
        let denom = left - 2.0 * height + right;
        let offset = if denom.abs() > 1e-9 {
            (0.5 * (left - right) / denom).clamp(-0.5, 0.5)
        } else {
            0.0
        };
        let frame = i as f64 + offset as f64;
        let salience = 0.2 * prominence
            + 0.5 * bands.low.get(i).copied().unwrap_or(0.0).max(0.0)
            + 0.3 * bands.mid.get(i).copied().unwrap_or(0.0).max(0.0)
            + 0.2 * bands.high.get(i).copied().unwrap_or(0.0).max(0.0);
        let peak = Peak { frame, prominence, salience: salience.max(0.05) };
        match peaks.last_mut() {
            Some(prev) if frame - prev.frame < min_dist as f64 => {
                if prominence > prev.prominence {
                    *prev = peak;
                }
            }
            _ => peaks.push(peak),
        }
    }

    peaks
}

/// Consecutive onset intervals are a direct estimate of the current beat
/// period.  Unlike a fixed-window autocorrelation this follows fast ramps:
/// the "infinite tempo" instrumental changes BPM continuously, so a four
/// second window would smear an entire ramp into one value.
fn beat_observations(
    envelope: &[f32],
    bands: &Envelopes,
    fps: f64,
    min_bpm: f64,
    max_bpm: f64,
) -> Vec<Observation> {
    let peaks = find_peaks(envelope, bands, fps);

    peaks
        .windows(2)
        .filter_map(|pair| {
            let dt = (pair[1].frame - pair[0].frame) / fps;
            let bpm = fold_bpm(60.0 / dt, min_bpm, max_bpm)?;
            let time_s = (pair[0].frame + pair[1].frame) * 0.5 / fps;
            let weight = pair[0].prominence.min(pair[1].prominence).clamp(0.05, 4.0);
            Some(Observation { time_s, bpm, weight })
        })
        .collect()
}

fn weighted_median(mut items: Vec<(f64, f32)>) -> Option<f64> {
    if items.is_empty() {
        return None;
    }
    items.sort_by(|a, b| a.0.total_cmp(&b.0));
    let total: f32 = items.iter().map(|x| x.1).sum();
    if total <= 0.0 {
        return None;
    }
    let target = total * 0.5;
    let mut sum = 0.0f32;
    for (i, (bpm, weight)) in items.iter().enumerate() {
        sum += weight;
        if sum >= target {
            return Some(*bpm);
        }
        if i + 1 == items.len() {
            return Some(*bpm);
        }
    }
    None
}

fn track_tempo(
    bands: &Envelopes,
    fps: f64,
    min_bpm: f64,
    max_bpm: f64,
    duration_s: f64,
) -> Vec<TempoPoint> {
    let lo = min_bpm.max(30.0);
    let hi = max_bpm.min(400.0);
    if hi <= lo {
        return vec![TempoPoint { time_s: 0.0, bpm: lo }];
    }

    let observations = beat_observations(&bands.full, bands, fps, lo, hi);
    let step = ((HOP_S * fps).round() as usize).max(1);
    let count = ((duration_s * fps).round() as usize / step) + 1;
    let mut curve = Vec::with_capacity(count.max(1));

    let mut last = 120.0f64.clamp(lo, hi);
    for k in 0..count.max(1) {
        let time_s = (k * step) as f64 / fps;
        let mut items = Vec::new();
        for obs in &observations {
            let dist = (obs.time_s - time_s).abs();
            if dist < OBS_WINDOW_S {
                let weight = obs.weight * (1.0 - dist / OBS_WINDOW_S) as f32;
                items.push((obs.bpm, weight));
            }
        }
        let bpm = weighted_median(items).unwrap_or(last).clamp(lo, hi);
        curve.push(TempoPoint { time_s, bpm });
        last = bpm;
    }

    // Median-of-five removes isolated octave slips without hiding ramps.
    if curve.len() >= 5 {
        let orig = curve.clone();
        for i in 0..curve.len() {
            let start = i.saturating_sub(2);
            let end = (i + 3).min(orig.len());
            let mut window: Vec<f64> = orig[start..end].iter().map(|p| p.bpm).collect();
            window.sort_by(|a, b| a.total_cmp(b));
            curve[i].bpm = window[window.len() / 2];
        }
    }

    curve
}

// ── split and beat extraction ──────────────────────────────────────────

/// Autocorrelation of a coarse RMS amplitude envelope finds repeated
/// sections even when the loop point only changes BPM slightly (e.g.
/// 140 -> 135).  Spectral flux is poor here: its strong subdivision peaks
/// correlate at the length of a musical phrase rather than the real loop.
/// Returns the period in seconds when the repetition is strong enough.
fn detect_loop_period(samples: &[f32], rate: f64, duration_s: f64) -> Option<(f64, f32)> {
    let hop = ((rate * 0.01).round() as usize).max(1);
    let fps = rate / hop as f64;
    let mut seq = Vec::with_capacity(samples.len() / hop);
    for chunk in samples.chunks(hop) {
        let energy: f32 = chunk.iter().map(|v| v * v).sum();
        seq.push((energy / chunk.len() as f32).sqrt());
    }
    if seq.len() < 64 {
        return None;
    }
    let mean = seq.iter().sum::<f32>() / seq.len() as f32;
    let s: Vec<f32> = seq.iter().map(|v| *v - mean).collect();
    let den: f32 = s.iter().map(|v| v * v).sum();
    if den <= 1e-9 {
        return None;
    }

    let min_lag = ((4.0 * fps).round() as usize).max(8);
    let max_lag = ((45.0 * fps).round() as usize).min(seq.len() / 2).min(seq.len() - 8);
    if max_lag <= min_lag {
        return None;
    }

    let correlation = |lag: usize| -> f32 {
        if lag == 0 || lag >= s.len() {
            return 0.0;
        }
        s[..s.len() - lag]
            .iter()
            .zip(&s[lag..])
            .map(|(a, b)| a * b)
            .sum::<f32>()
            / den
    };

    let mut best_lag = min_lag;
    let mut best_corr = f32::NEG_INFINITY;
    for lag in min_lag..=max_lag {
        let c = correlation(lag);
        if c > best_corr {
            best_corr = c;
            best_lag = lag;
        }
    }
    if best_corr < 0.15 || duration_s < 2.0 * best_lag as f64 / fps {
        return None;
    }

    // Parabolic interpolation around the best discrete lag refines the
    // period to a fraction of an onset frame.
    let y0 = correlation(best_lag.saturating_sub(1));
    let y1 = best_corr;
    let y2 = correlation((best_lag + 1).min(max_lag));
    let denom = y0 - 2.0 * y1 + y2;
    let offset = if denom.abs() > 1e-9 {
        (0.5 * (y0 - y2) / denom).clamp(-1.0, 1.0)
    } else {
        0.0
    };
    let period = (best_lag as f64 + offset as f64) / fps;
    if !(4.0..=45.0).contains(&period) || period * 2.0 > duration_s {
        return None;
    }
    Some((period, best_corr))
}

fn bpm_at_time(curve: &[TempoPoint], time_s: f64) -> f64 {
    if curve.is_empty() {
        return 120.0;
    }
    if time_s <= curve[0].time_s {
        return curve[0].bpm;
    }
    for pair in curve.windows(2) {
        if time_s <= pair[1].time_s {
            let span = pair[1].time_s - pair[0].time_s;
            let frac = if span > 0.0 {
                ((time_s - pair[0].time_s) / span).clamp(0.0, 1.0)
            } else {
                0.0
            };
            return pair[0].bpm + (pair[1].bpm - pair[0].bpm) * frac;
        }
    }
    curve.last().unwrap().bpm
}

fn tempo_bounds(curve: &[TempoPoint], splits: &[BpmSplit]) -> Vec<f64> {
    let mut bounds = vec![curve[0].time_s];
    for split in splits {
        if split.time_s > bounds.last().copied().unwrap_or(0.0) + 1.0 {
            bounds.push(split.time_s);
        }
    }
    let last = curve.last().unwrap().time_s;
    if last > bounds.last().copied().unwrap_or(0.0) + 1.0 {
        // Include the final sample in the last segment.
        bounds.push(last + 0.001);
    }
    bounds
}

/// Onset intervals are noisy and quantised even after parabolic peak
/// interpolation.  Between detected boundaries the musical tempo is a
/// ramp, so fit log2(BPM) against time and replace the stepped estimates
/// with that continuous curve.  This recovers hand-tuned ramp endpoints
/// without embedding any song-specific numbers.
fn fit_tempo_ramps(curve: &mut [TempoPoint], splits: &[BpmSplit]) {
    if curve.len() < 4 {
        return;
    }
    let bounds = tempo_bounds(curve, splits);

    for pair in bounds.windows(2) {
        let (start, end) = (pair[0], pair[1]);
        let points: Vec<TempoPoint> = curve
            .iter()
            .filter(|p| p.time_s >= start && p.time_s < end)
            .copied()
            .collect();
        if points.len() < 4 || end - start < 2.0 {
            continue;
        }

        let n = points.len() as f64;
        let mx = points.iter().map(|p| p.time_s).sum::<f64>() / n;
        let my = points.iter().map(|p| p.bpm.log2()).sum::<f64>() / n;
        let var = points
            .iter()
            .map(|p| (p.time_s - mx) * (p.time_s - mx))
            .sum::<f64>();
        if var < 1e-9 {
            continue;
        }
        let cov = points
            .iter()
            .map(|p| (p.time_s - mx) * (p.bpm.log2() - my))
            .sum::<f64>();
        let slope = cov / var;
        let intercept = my - slope * mx;

        for point in curve.iter_mut() {
            if point.time_s >= start && point.time_s < end {
                point.bpm = 2.0f64.powf(slope * point.time_s + intercept);
            }
        }
    }
}

/// Fit each section's beat grid to all of its onsets at once.
///
/// Consecutive-onset medians overreact to the 16th-note hats in a dense
/// section and can read the pulse an octave (or a subdivision) too fast.
/// Here every peak is tested against a candidate exponential BPM ramp and a
/// subdivision count; peaks in the low, mid and high envelopes are weighted
/// together so the grid follows the combined groove rather than one band.
/// A small slope prior picks the steadier grid when two are nearly tied.
fn fit_beat_grid_ramps(
    curve: &mut [TempoPoint],
    splits: &[BpmSplit],
    peaks: &[Peak],
    min_bpm: f64,
    max_bpm: f64,
    fps: f64,
) {
    if curve.len() < 4 || peaks.len() < 8 || min_bpm >= max_bpm {
        fit_tempo_ramps(curve, splits);
        return;
    }
    let bounds = tempo_bounds(curve, splits);
    let lo = min_bpm.max(30.0);
    let hi = max_bpm.min(400.0);
    let steps = ((hi - lo) / FIT_STEP_BPM).floor() as usize;

    for pair in bounds.windows(2) {
        let (start, end) = (pair[0], pair[1]);
        let duration = end - start;
        if duration < 2.0 {
            continue;
        }
        let section: Vec<(f64, f32)> = peaks
            .iter()
            .map(|p| (p.frame / fps, p.salience))
            .filter(|(t, _)| *t >= start && *t < end)
            .collect();
        if section.len() < 8 {
            continue;
        }
        let total_w: f64 = section.iter().map(|(_, w)| *w as f64).sum();
        if total_w <= 0.0 {
            continue;
        }
        let keep_w = total_w * FIT_TRIM;

        let mut best: Option<(f64, f64, f64)> = None;
        let mut terms: Vec<(f64, f64)> = Vec::with_capacity(section.len());

        for sub in SUBDIVISIONS {
            for i in 0..=steps {
                let b0 = lo + i as f64 * FIT_STEP_BPM;
                for j in 0..=steps {
                    let b1 = lo + j as f64 * FIT_STEP_BPM;
                    if (b1 - b0).abs() < 5.0 {
                        continue;
                    }
                    let r = b1 / b0;
                    let log_r = r.ln();
                    let k = b0 * duration / (60.0 * log_r);
                    for offset in [0.0, 0.25, 0.5, 0.75] {
                        terms.clear();
                        for (t, w) in &section {
                            let tau = t - start;
                            let phase = if log_r.abs() < 1e-6 {
                                b0 / 60.0 * tau * sub + offset
                            } else {
                                k * (r.powf(tau / duration) - 1.0) * sub + offset
                            };
                            let frac = phase - phase.floor();
                            let dist = frac.min(1.0 - frac);
                            terms.push((dist * dist, *w as f64));
                        }
                        // Ignore the least reliable 30% of onsets (ghost
                        // transients and missed subdivisions).
                        terms.sort_by(|a, b| a.0.total_cmp(&b.0));
                        let mut kept = 0.0f64;
                        let mut weighted = 0.0f64;
                        for (dist, w) in &terms {
                            if kept >= keep_w {
                                break;
                            }
                            kept += *w;
                            weighted += *dist * *w;
                        }
                        let loss = if kept > 0.0 { weighted / kept } else { 1.0 };
                        let score = loss + FIT_SLOPE_PRIOR * (r.log2() * r.log2());
                        if best.map_or(true, |(s, _, _)| score < s) {
                            best = Some((score, b0, b1));
                        }
                    }
                }
            }
        }

        if let Some((_, b0, b1)) = best {
            let r = b1 / b0;
            for point in curve.iter_mut() {
                if point.time_s >= start && point.time_s < end {
                    let frac = ((point.time_s - start) / duration).clamp(0.0, 1.0);
                    point.bpm = if (r - 1.0).abs() < 1e-6 {
                        b0
                    } else {
                        b0 * r.powf(frac)
                    };
                }
            }
        }
    }
}

fn find_splits_with_loops(
    curve: &[TempoPoint],
    samples: &[f32],
    rate: f64,
    duration_s: f64,
) -> Vec<BpmSplit> {
    let mut out = find_splits(curve);
    if let Some((period, correlation)) = detect_loop_period(samples, rate, duration_s) {
        crate::log_event!(
            "audio.analyze.loop",
            period: format!("{period:.3}"),
            correlation: format!("{correlation:.3}")
        );
        let mut t = period;
        while t < duration_s - 2.0 {
            // A tempo reset detected from the curve wins over a nearby loop
            // boundary; both would otherwise emit duplicate lyrics/shims.
            if !out.iter().any(|s| (s.time_s - t).abs() < 2.0) {
                out.push(BpmSplit {
                    time_s: t,
                    bpm: bpm_at_time(curve, t),
                    kind: SplitKind::Loop,
                });
            }
            t += period;
        }
        out.sort_by(|a, b| a.time_s.total_cmp(&b.time_s));
    }
    out
}

fn find_splits(curve: &[TempoPoint]) -> Vec<BpmSplit> {
    let mut out = Vec::new();
    if curve.is_empty() {
        return out;
    }
    out.push(BpmSplit {
        time_s: curve[0].time_s,
        bpm: curve[0].bpm,
        kind: SplitKind::Start,
    });

    let mut last_time = curve[0].time_s;
    for i in 1..curve.len().saturating_sub(1) {
        let prev = curve[i - 1].bpm;
        let cur = curve[i].bpm;
        let next = curve[i + 1].bpm;
        // A reset is a sharp downward step into a slower section, which
        // then either holds or ramps back up.  Ignore the first few seconds
        // (sparse onsets) and changes too close to the end of the file to
        // be distinguished from a fade-out.
        if cur < prev * 0.82
            && next < prev * 0.9
            && curve[i].time_s - last_time > 8.0
            && curve.last().map(|p| p.time_s - curve[i].time_s).unwrap_or(0.0) > 4.0
        {
            out.push(BpmSplit {
                time_s: curve[i].time_s,
                bpm: cur,
                kind: SplitKind::Reset,
            });
            last_time = curve[i].time_s;
        }
    }
    out
}

fn beat_grid(curve: &[TempoPoint]) -> (Vec<(f64, f64)>, f64) {
    let mut out = Vec::new();
    if curve.is_empty() {
        return (out, 0.0);
    }

    out.push((0.0, curve[0].bpm));
    let mut beats = 0.0f64;
    let mut next_beat = 1.0f64;

    for pair in curve.windows(2) {
        let dt = pair[1].time_s - pair[0].time_s;
        if dt <= 0.0 {
            continue;
        }
        let end_beats = beats + (pair[0].bpm + pair[1].bpm) * 0.5 * dt / 60.0;
        while next_beat <= end_beats {
            let frac = if end_beats > beats {
                (next_beat - beats) / (end_beats - beats)
            } else {
                1.0
            };
            let bpm = pair[0].bpm + (pair[1].bpm - pair[0].bpm) * frac;
            out.push((next_beat, bpm));
            next_beat += 1.0;
        }
        beats = end_beats;
    }

    (out, beats)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn beat_grid_integrates_tempo() {
        let curve = vec![
            TempoPoint { time_s: 0.0, bpm: 120.0 },
            TempoPoint { time_s: 1.0, bpm: 120.0 },
        ];
        let (beats, total) = beat_grid(&curve);
        assert_eq!(beats.len(), 3);
        assert!((total - 2.0).abs() < 1e-6);
    }

    #[test]
    fn fft_round_trip_energy() {
        let mut re = vec![0.0f32; 8];
        let mut im = vec![0.0f32; 8];
        re[0] = 1.0;
        fft(&mut re, &mut im);
        let energy: f32 = (0..8).map(|i| re[i] * re[i] + im[i] * im[i]).sum();
        assert!((energy - 8.0).abs() < 1e-3);
    }

    #[test]
    fn fold_bpm_stays_in_search_range() {
        assert_eq!(fold_bpm(600.0, 60.0, 320.0), Some(300.0));
        assert_eq!(fold_bpm(80.0, 120.0, 320.0), Some(160.0));
        assert_eq!(fold_bpm(f64::NAN, 60.0, 320.0), None);
    }

    #[test]
    fn weighted_median_uses_weights() {
        let bpm = weighted_median(vec![(100.0, 1.0), (200.0, 3.0)]).unwrap();
        assert_eq!(bpm, 200.0);
        assert!(weighted_median(Vec::new()).is_none());
    }

    #[test]
    fn fits_exponential_tempo_ramp() {
        let mut curve: Vec<TempoPoint> = (0..40)
            .map(|i| {
                let t = i as f64 * 0.25;
                let noise = if i % 2 == 0 { 1.0 } else { -1.0 };
                TempoPoint {
                    time_s: t,
                    bpm: 100.0 * 2.0f64.powf(0.03 * t) + noise,
                }
            })
            .collect();
        fit_tempo_ramps(&mut curve, &[]);
        assert!((curve[0].bpm - 100.0).abs() < 1.0);
        let expected_end = 100.0 * 2.0f64.powf(0.03 * 9.75);
        assert!((curve.last().unwrap().bpm - expected_end).abs() < 1.0);
    }

    #[test]
    fn detects_repeated_section_period() {
        let rate = 1_000.0;
        let samples: Vec<f32> = (0..12_000)
            .map(|i| {
                let t = i as f64 / rate;
                let in_burst = (t < 1.0) || (4.0..5.0).contains(&t) || (8.0..9.0).contains(&t);
                if in_burst { 0.8 } else { 0.01 }
            })
            .collect();
        let (period, correlation) = detect_loop_period(&samples, rate, 12.0).unwrap();
        assert!((period - 4.0).abs() < 0.1, "period={period}");
        assert!(correlation > 0.15, "correlation={correlation}");
    }

    #[test]
    fn fits_beat_grid_with_subdivisions() {
        // Sixteenth-note onsets on a 100 -> 130 BPM ramp must not be read
        // as a 400 -> 520 BPM pulse.
        let duration = 8.0;
        let (b0, b1, sub): (f64, f64, f64) = (100.0, 130.0, 4.0);
        let r = b1 / b0;
        let log_r = r.ln();
        let fps = 10.0;
        let peaks: Vec<Peak> = (0..=58)
            .map(|n| {
                let phase = n as f64;
                let t = duration * (phase * 60.0 * log_r / (b0 * duration * sub)).ln_1p() / log_r
                    + if n % 2 == 0 { -0.002 } else { 0.002 };
                let weight = if n % 4 == 0 { 1.0 } else { 0.5 };
                Peak { frame: t * fps, prominence: weight, salience: weight }
            })
            .collect();
        let mut curve: Vec<TempoPoint> = (0..32)
            .map(|i| TempoPoint { time_s: i as f64 * 0.25, bpm: 120.0 })
            .collect();

        fit_beat_grid_ramps(&mut curve, &[], &peaks, 60.0, 200.0, fps);

        assert!((curve[0].bpm - b0).abs() < 3.0, "start={}", curve[0].bpm);
        let end = curve.last().unwrap().bpm;
        assert!((end - b1).abs() < 4.0, "end={end}");
    }
}
