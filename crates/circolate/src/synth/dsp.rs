//! Compiled Rust primitives for `.synth` effect chains.
//!
//! Every primitive is a small, fixed, deterministic stereo f32 processor.
//! The `.synth` file is *data*; this module is the entire runtime.  No plugin
//! ABI, no dynamic loading, no per-block allocations.
//!
//! Budget target: a full channel chain must cost far less than one 512-frame
//! VST3 convolution-reverb call, so many channels can run inside one audio
//! block without overrunning the sound card.

use super::flipnote::{FlipnoteParams, FlipnoteSpeaker};
use super::{Op, Stage, SynthDef};

const TAU: f32 = std::f32::consts::TAU;

#[derive(Clone, Debug)]
struct Biquad {
    b0: f32, b1: f32, b2: f32, a1: f32, a2: f32,
    z1_l: f32, z2_l: f32,
    z1_r: f32, z2_r: f32,
}

impl Biquad {
    fn from_rbj(kind: u8, freq: f32, q: f32, db: f32, sr: f32) -> Self {
        let f = freq.clamp(10.0, (sr * 0.45).max(20.0));
        let w0 = TAU * f / sr;
        let c = w0.cos();
        let s = w0.sin();
        let q = q.max(0.1);
        let alpha = s / (2.0 * q);
        let a = 10.0_f32.powf(db / 40.0);
        let sqrt_a = a.sqrt();

        let (b0, b1, b2, a0, a1, a2) = match kind {
            0 => { // lowpass
                let b0 = (1.0 - c) * 0.5;
                (b0, 1.0 - c, b0, 1.0 + alpha, -2.0 * c, 1.0 - alpha)
            }
            1 => { // highpass
                let b0 = (1.0 + c) * 0.5;
                (b0, -(1.0 + c), b0, 1.0 + alpha, -2.0 * c, 1.0 - alpha)
            }
            2 => { // bandpass
                (alpha, 0.0, -alpha, 1.0 + alpha, -2.0 * c, 1.0 - alpha)
            }
            3 => { // lowshelf
                let two = 2.0 * sqrt_a * alpha;
                (
                    a * ((a + 1.0) - (a - 1.0) * c + two),
                    2.0 * a * ((a - 1.0) - (a + 1.0) * c),
                    a * ((a + 1.0) - (a - 1.0) * c - two),
                    (a + 1.0) + (a - 1.0) * c + two,
                    -2.0 * ((a - 1.0) + (a + 1.0) * c),
                    (a + 1.0) + (a - 1.0) * c - two,
                )
            }
            4 => { // highshelf
                let two = 2.0 * sqrt_a * alpha;
                (
                    a * ((a + 1.0) + (a - 1.0) * c + two),
                    -2.0 * a * ((a - 1.0) + (a + 1.0) * c),
                    a * ((a + 1.0) + (a - 1.0) * c - two),
                    (a + 1.0) - (a - 1.0) * c + two,
                    2.0 * ((a - 1.0) - (a + 1.0) * c),
                    (a + 1.0) - (a - 1.0) * c - two,
                )
            }
            _ => { // peaking
                let aa = alpha * a;
                let ad = alpha / a;
                (1.0 + aa, -2.0 * c, 1.0 - aa, 1.0 + ad, -2.0 * c, 1.0 - ad)
            }
        };
        let inv = 1.0 / a0;
        Self {
            b0: b0 * inv, b1: b1 * inv, b2: b2 * inv,
            a1: a1 * inv, a2: a2 * inv,
            z1_l: 0.0, z2_l: 0.0, z1_r: 0.0, z2_r: 0.0,
        }
    }

    #[inline]
    fn tick(&mut self, l: f32, r: f32) -> (f32, f32) {
        let yl = self.b0 * l + self.z1_l;
        self.z1_l = self.b1 * l - self.a1 * yl + self.z2_l;
        self.z2_l = self.b2 * l - self.a2 * yl;
        let yr = self.b0 * r + self.z1_r;
        self.z1_r = self.b1 * r - self.a1 * yr + self.z2_r;
        self.z2_r = self.b2 * r - self.a2 * yr;
        (yl, yr)
    }

    fn reset(&mut self) {
        self.z1_l = 0.0;
        self.z2_l = 0.0;
        self.z1_r = 0.0;
        self.z2_r = 0.0;
    }
}

/// Small Schroeder reverb: 4 parallel damped combs + 2 series allpass per
/// channel.  Cheap enough for many simultaneous channels.
#[derive(Clone, Debug)]
struct Reverb {
    combs_l: [Vec<f32>; 4],
    combs_r: [Vec<f32>; 4],
    lp_l: [f32; 4],
    lp_r: [f32; 4],
    idx: [usize; 4],
    damp: f32,
    feedback: f32,
    all_l: [Vec<f32>; 2],
    all_r: [Vec<f32>; 2],
    all_idx: [usize; 2],
}

impl Reverb {
    fn new(size: f32, decay: f32, damp: f32, sr: f32) -> Self {
        let scale = 0.4 + size.clamp(0.05, 1.0) * 1.2;
        let bases = [0.0297, 0.0371, 0.0411, 0.0437];
        let mut combs_l = Vec::with_capacity(4);
        let mut combs_r = Vec::with_capacity(4);
        for (i, base) in bases.iter().enumerate() {
            let n = ((base * scale * sr) as usize).max(16) + i;
            combs_l.push(vec![0.0; n]);
            combs_r.push(vec![0.0; n]);
        }
        let ap_bases = [0.0050, 0.0017];
        let mut all_l = Vec::with_capacity(2);
        let mut all_r = Vec::with_capacity(2);
        for base in ap_bases {
            let n = ((base * scale * sr) as usize).max(4);
            all_l.push(vec![0.0; n]);
            all_r.push(vec![0.0; n + 1]);
        }
        Self {
            combs_l: combs_l.try_into().unwrap(),
            combs_r: combs_r.try_into().unwrap(),
            lp_l: [0.0; 4],
            lp_r: [0.0; 4],
            idx: [0; 4],
            damp: damp.clamp(0.0, 1.0),
            feedback: decay.clamp(0.0, 0.98),
            all_l: all_l.try_into().unwrap(),
            all_r: all_r.try_into().unwrap(),
            all_idx: [0; 2],
        }
    }

    #[inline]
    fn tick(&mut self, xl: f32, xr: f32) -> (f32, f32) {
        let mut l = 0.0;
        let mut r = 0.0;
        let undamp = 1.0 - self.damp;
        for k in 0..4 {
            let i = self.idx[k];
            let bl = &mut self.combs_l[k];
            let yl = bl[i];
            self.lp_l[k] = yl * undamp + self.lp_l[k] * self.damp;
            bl[i] = xl + self.lp_l[k] * self.feedback;
            let br = &mut self.combs_r[k];
            let yr = br[i];
            self.lp_r[k] = yr * undamp + self.lp_r[k] * self.damp;
            br[i] = xr + self.lp_r[k] * self.feedback;
            self.idx[k] = (i + 1) % bl.len();
            l += yl;
            r += yr;
        }
        l *= 0.25;
        r *= 0.25;
        for k in 0..2 {
            let i = self.all_idx[k];
            let al = &mut self.all_l[k];
            let buffered = al[i];
            let y = -l + buffered;
            al[i] = l + buffered * 0.5;
            l = y;
            let ar = &mut self.all_r[k];
            let buffered = ar[i];
            let y = -r + buffered;
            ar[i] = r + buffered * 0.5;
            r = y;
            self.all_idx[k] = (i + 1) % al.len();
        }
        (l, r)
    }

    fn reset(&mut self) {
        for b in self.combs_l.iter_mut().chain(self.combs_r.iter_mut())
            .chain(self.all_l.iter_mut()).chain(self.all_r.iter_mut()) {
            b.fill(0.0);
        }
        self.lp_l = [0.0; 4];
        self.lp_r = [0.0; 4];
        self.idx = [0; 4];
        self.all_idx = [0; 2];
    }
}

#[derive(Clone, Debug)]
enum StageState {
    Gain { g: f32 },
    Eq { low: Biquad, mid: Biquad, high: Biquad, active: bool },
    Filter { bq: Biquad },
    Drive { g: f32, norm: f32 },
    Limiter { ceiling: f32, rel: f32, env: f32 },
    Delay { l: Vec<f32>, r: Vec<f32>, w: usize, fb: f32, mix: f32 },
    Reverb { verb: Reverb, mix: f32 },
    Width { amount: f32 },
    FlipnoteSpeaker { dsp: FlipnoteSpeaker, params: FlipnoteParams },
}

impl StageState {
    fn build(stage: &Stage, sr: f32) -> Self {
        match stage.op {
            Op::Gain => Self::Gain { g: 10.0_f32.powf(stage.get("level_db") / 20.0) },
            Op::Eq => {
                let low_db = stage.get("low_db");
                let mid_db = stage.get("mid_db");
                let high_db = stage.get("high_db");
                Self::Eq {
                    low: Biquad::from_rbj(3, 120.0, 0.707, low_db, sr),
                    mid: Biquad::from_rbj(5, 1000.0, 1.0, mid_db, sr),
                    high: Biquad::from_rbj(4, 6000.0, 0.707, high_db, sr),
                    active: low_db != 0.0 || mid_db != 0.0 || high_db != 0.0,
                }
            }
            Op::Filter => {
                let cutoff = stage.get("cutoff");
                let q = stage.get("q");
                let kind = stage.get("kind") as u8;
                Self::Filter { bq: Biquad::from_rbj(kind, cutoff, q, 0.0, sr) }
            }
            Op::Drive => {
                let amount = stage.get("amount").clamp(0.0, 1.0);
                let g = 1.0 + 3.0 * amount;
                Self::Drive { g, norm: 1.0 / g.tanh() }
            }
            Op::Limiter => Self::Limiter {
                ceiling: stage.get("ceiling"),
                rel: (-1.0 / (stage.get("release") * sr)).exp(),
                env: 0.0,
            },
            Op::Delay => {
                let n = ((stage.get("time") * sr) as usize).max(1);
                Self::Delay {
                    l: vec![0.0; n],
                    r: vec![0.0; n],
                    w: 0,
                    fb: stage.get("feedback"),
                    mix: stage.get("mix"),
                }
            }
            Op::Reverb => {
                let size = stage.get("size");
                let decay = stage.get("decay");
                let damp = stage.get("damp");
                let mix = stage.get("mix");
                Self::Reverb { verb: Reverb::new(size, decay, damp, sr), mix }
            }
            Op::Width => Self::Width { amount: stage.get("amount") },
            Op::FlipnoteSpeaker => Self::FlipnoteSpeaker {
                dsp: FlipnoteSpeaker::new(sr),
                params: FlipnoteParams::from_stage(stage),
            },
        }
    }

    /// Process one audio block. Most primitives are sample-wise; the
    /// FlipnoteSpeaker chain owns its own rate conversion and works on blocks.
    fn process_block(&mut self, l: &mut [f32], r: &mut [f32]) {
        if let StageState::FlipnoteSpeaker { dsp, params } = self {
            dsp.process(l, r, params);
            return;
        }
        let n = l.len().min(r.len());
        for i in 0..n {
            let (sl, sr) = self.tick(l[i], r[i]);
            l[i] = sl;
            r[i] = sr;
        }
    }

    #[inline]
    fn tick(&mut self, l: f32, r: f32) -> (f32, f32) {
        match self {
            StageState::Gain { g } => (l * *g, r * *g),
            StageState::Eq { low, mid, high, active } => {
                if !*active { return (l, r); }
                let (l, r) = low.tick(l, r);
                let (l, r) = mid.tick(l, r);
                high.tick(l, r)
            }
            StageState::Filter { bq } => bq.tick(l, r),
            StageState::Drive { g, norm } => (
                (l * *g).tanh() * *norm,
                (r * *g).tanh() * *norm,
            ),
            StageState::Limiter { ceiling, rel, env } => {
                *env = l.abs().max(r.abs()).max(*env * *rel);
                let scale = *ceiling / (*env).max(*ceiling);
                (l * scale, r * scale)
            }
            StageState::Delay { l: buf_l, r: buf_r, w, fb, mix } => {
                let dl = buf_l[*w];
                let dr = buf_r[*w];
                buf_l[*w] = l + dr * *fb;
                buf_r[*w] = r + dl * *fb;
                *w = (*w + 1) % buf_l.len();
                let dry = 1.0 - *mix;
                (l * dry + dl * *mix, r * dry + dr * *mix)
            }
            StageState::Reverb { verb, mix } => {
                let (wl, wr) = verb.tick(l, r);
                let dry = 1.0 - *mix;
                (l * dry + wl * *mix, r * dry + wr * *mix)
            }
            StageState::Width { amount } => {
                let mid = (l + r) * 0.5;
                let side = (l - r) * 0.5 * *amount;
                (mid + side, mid - side)
            }
            StageState::FlipnoteSpeaker { .. } => unreachable!("block-only stage"),
        }
    }

    fn reset(&mut self) {
        match self {
            StageState::Gain { .. } | StageState::Drive { .. }
            | StageState::Width { .. } => {}
            StageState::Eq { low, mid, high, .. } => {
                low.reset(); mid.reset(); high.reset();
            }
            StageState::Filter { bq } => bq.reset(),
            StageState::Limiter { env, .. } => *env = 0.0,
            StageState::Delay { l, r, w, .. } => {
                l.fill(0.0); r.fill(0.0); *w = 0;
            }
            StageState::Reverb { verb, .. } => verb.reset(),
            StageState::FlipnoteSpeaker { dsp, .. } => dsp.reset(),
        }
    }
}

/// A compiled `.synth` effect chain, ready to process stereo f32 audio.
#[derive(Clone, Debug)]
pub struct SynthChain {
    /// Honest Circolate effect name.
    pub name: String,
    /// Provenance of the definition.
    pub origin: String,
    /// Names of the source effects/people credited in the `.synth` file.
    pub credits: Vec<String>,
    stages: Vec<StageState>,
}

impl SynthChain {
    pub fn new(def: &SynthDef, sample_rate: f32) -> Self {
        let sr = sample_rate.max(8000.0);
        Self {
            name: def.name.clone(),
            origin: def.origin.clone(),
            credits: def.credits.clone(),
            stages: def.stages.iter().map(|s| StageState::build(s, sr)).collect(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.stages.is_empty()
    }

    /// Run every stage over `l`/`r` in place.
    pub fn process(&mut self, l: &mut [f32], r: &mut [f32]) {
        if self.stages.is_empty() || l.is_empty() || r.is_empty() { return; }
        for stage in &mut self.stages {
            stage.process_block(l, r);
        }
    }

    /// Clear all delay/reverb/filter state (used on seek or reload).
    pub fn reset(&mut self) {
        for stage in &mut self.stages { stage.reset(); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::synth::parse;

    #[test]
    fn native_chain_is_stable_and_deterministic() {
        let def = parse(r#"synth 1
name "Test chain"
author "circolate"
license CC0
kind effect
stage eq
  low_db 2.0
  mid_db -1.0
  high_db 1.5
stage filter
  kind lp
  cutoff 8000
  q 0.707
stage drive
  amount 0.3
stage limiter
  ceiling 0.9
  release 0.05
stage delay
  time 0.03
  feedback 0.3
  mix 0.2
stage reverb
  size 0.3
  decay 0.5
  damp 0.3
  mix 0.2
stage width
  amount 1.1
"#, None).unwrap();

        let signal: Vec<f32> = (0..512)
            .map(|i| (i as f32 * 0.13).sin() * 0.4)
            .collect();
        let mut a = SynthChain::new(&def, 48000.0);
        let (mut al, mut ar) = (signal.clone(), signal.clone());
        a.process(&mut al, &mut ar);

        let mut b = SynthChain::new(&def, 48000.0);
        let (mut bl, mut br) = (signal.clone(), signal.clone());
        b.process(&mut bl, &mut br);
        assert_eq!(al, bl);
        assert_eq!(ar, br);
        assert!(al.iter().all(|s| s.is_finite()));
        assert!(ar.iter().all(|s| s.is_finite()));
    }
}
