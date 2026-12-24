//! Native Rust port of FlipnoteSpeaker's canonical DSP (`src/flipnote_speaker.c`).
//!
//! This is one fixed primitive compiled into Circolate — no LADSPA/LV2 ABI, no
//! external `.so`. The `.synth` file supplies only the eleven control values.
//! The chain is mono in/out (stereo is downmixed and duplicated, like the LV2
//! wrapper): host rate -> 32720 Hz ADC resample -> DC block -> speaker EQ ->
//! gated mic noise + fixed gain -> int16 hard clip -> optional 3.7 kHz
//! anti-alias blend -> point-sample every 4th ADC sample (8180 Hz, HF folds) ->
//! IMA ADPCM round trip (predictor 0, step 0) -> zero-order hold x4 ->
//! band-limited resample to host rate.
//!
//! Source: <https://github.com/Catruption/flipnote-filter> (ISC, Cashmere).

use std::sync::OnceLock;

use super::Stage;

const PI: f64 = std::f64::consts::PI;
const TAU: f64 = std::f64::consts::TAU;

const CAP_HZ: f64 = 8180.0;
const DC_HZ: f64 = 15.0;
const DEC: i64 = 4;
const FA_HZ: f64 = CAP_HZ * DEC as f64; // 32720 Hz ADC clock
const HALF: i64 = 24;
const TBL_RES: i64 = 512;
const KFC: f64 = 0.49;
const UP_TAU: f64 = 2.0;
const DN_TAU: f64 = 2.0;
const GATE_UP: f64 = 0.005;
const GATE_DN: f64 = 0.08;
const HISS_UNIT: f64 = 300.0;
const GRAIN_UNIT: f64 = 0.10;
const GRAIN_ALT: f64 = 2.0;
const GRAIN_UP: f64 = 0.0015;
const GRAIN_DN: f64 = 0.040;
const AA_HZ: f64 = 3700.0;

static IDX: [i32; 8] = [-1, -1, -1, -1, 2, 4, 6, 8];
static STEP: [i32; 89] = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37,
    41, 45, 50, 55, 60, 66, 73, 80, 88, 97, 107, 118, 130, 143, 157, 173,
    190, 209, 230, 253, 279, 307, 337, 371, 408, 449, 494, 544, 598, 658,
    724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066,
    2272, 2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894,
    6484, 7132, 7845, 8630, 9493, 10442, 11487, 12635, 13899, 15289,
    16818, 18500, 20350, 22385, 24623, 27086, 29794, 32767,
];

struct Preset {
    lowcut: f64,
    highcut: f64,
    hiss: f64,
    level: f64,
    sh_hz: f64,
    sh_db: f64,
    grain: f64,
}

const PRESETS: [Preset; 8] = [
    Preset { lowcut: 250.0, highcut: 0.0,   hiss: 0.50, level: 6400.0, sh_hz: 2000.0, sh_db: 10.0, grain: 1.00 },
    Preset { lowcut: 100.0, highcut: 0.0,   hiss: 1.00, level: 4100.0, sh_hz: 2000.0, sh_db:  6.0, grain: 0.12 },
    Preset { lowcut: 1000.0, highcut: 3000.0, hiss: 0.30, level: 15500.0, sh_hz: 2500.0, sh_db: 0.0, grain: 0.08 },
    Preset { lowcut: 0.0,   highcut: 0.0,   hiss: 0.08, level: 8000.0, sh_hz: 0.0,    sh_db:  0.0, grain: 0.04 },
    Preset { lowcut: 400.0, highcut: 0.0,   hiss: 0.50, level: 6400.0, sh_hz: 2000.0, sh_db: 10.0, grain: 1.00 },
    Preset { lowcut: 400.0, highcut: 2500.0, hiss: 0.50, level: 6400.0, sh_hz: 2000.0, sh_db: 14.0, grain: 0.679 },
    Preset { lowcut: 250.0, highcut: 2000.0, hiss: 0.50, level: 6400.0, sh_hz: 2000.0, sh_db: 6.0, grain: 0.543 },
    Preset { lowcut: 0.0,   highcut: 2000.0, hiss: 0.08, level: 8000.0, sh_hz: 2000.0, sh_db: 4.0, grain: 0.0217 },
];

fn kernel() -> &'static [f32] {
    static TABLE: OnceLock<Vec<f32>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut t = vec![0.0f32; (2 * HALF * TBL_RES + 2) as usize];
        for (i, v) in t.iter_mut().enumerate() {
            let u = i as f64 / TBL_RES as f64 - HALF as f64;
            let x = u / HALF as f64;
            let sinc = sinc(2.0 * KFC * u);
            let wnd = if x.abs() <= 1.0 {
                0.42 + 0.5 * (PI * x).cos() + 0.08 * (2.0 * PI * x).cos()
            } else {
                0.0
            };
            *v = (sinc * wnd) as f32;
        }
        t
    })
}

fn sinc(x: f64) -> f64 {
    if x.abs() < 1e-9 { 1.0 } else { (PI * x).sin() / (PI * x) }
}

#[derive(Clone, Copy, Debug)]
struct Bq {
    b0: f64, b1: f64, b2: f64, a1: f64, a2: f64,
    z1: f64, z2: f64,
    on: bool,
}

impl Bq {
    fn off() -> Self {
        Self { b0: 0.0, b1: 0.0, b2: 0.0, a1: 0.0, a2: 0.0, z1: 0.0, z2: 0.0, on: false }
    }

    fn set(&mut self, f: f64, high: bool) {
        if f <= 0.0 || f >= 0.45 * FA_HZ {
            self.on = false;
            return;
        }
        let f = f.max(10.0);
        let w = TAU * f / FA_HZ;
        let c = w.cos();
        let al = w.sin() / (2.0 * 0.70710678);
        let (b0, b1, b2, a0) = if high {
            let b0 = (1.0 + c) * 0.5;
            (b0, -(1.0 + c), b0, 1.0 + al)
        } else {
            let b0 = (1.0 - c) * 0.5;
            (b0, 1.0 - c, b0, 1.0 + al)
        };
        self.b0 = b0 / a0;
        self.b1 = b1 / a0;
        self.b2 = b2 / a0;
        self.a1 = -2.0 * c / a0;
        self.a2 = (1.0 - al) / a0;
        self.on = true;
    }

    fn shelf_set(&mut self, f: f64, db: f64) {
        if f <= 0.0 || db.abs() < 1e-9 {
            self.on = false;
            return;
        }
        let f = f.clamp(20.0, 0.45 * FA_HZ);
        let a = 10.0_f64.powf(db / 40.0);
        let w = TAU * f / FA_HZ;
        let c = w.cos();
        let al = w.sin() / std::f64::consts::SQRT_2;
        let sa = 2.0 * a.sqrt();
        let b0 = a * ((a + 1.0) + (a - 1.0) * c + sa * al);
        let b1 = -2.0 * a * ((a - 1.0) + (a + 1.0) * c);
        let b2 = a * ((a + 1.0) + (a - 1.0) * c - sa * al);
        let a0 = (a + 1.0) - (a - 1.0) * c + sa * al;
        let a1 = 2.0 * ((a - 1.0) - (a + 1.0) * c);
        let a2 = (a + 1.0) - (a - 1.0) * c - sa * al;
        self.b0 = b0 / a0;
        self.b1 = b1 / a0;
        self.b2 = b2 / a0;
        self.a1 = a1 / a0;
        self.a2 = a2 / a0;
        self.on = true;
    }

    fn lp_q(&mut self, f: f64, q: f64) {
        let w = TAU * f / FA_HZ;
        let c = w.cos();
        let al = w.sin() / (2.0 * q);
        let a0 = 1.0 + al;
        let b0 = (1.0 - c) * 0.5 / a0;
        self.b0 = b0;
        self.b1 = (1.0 - c) / a0;
        self.b2 = b0;
        self.a1 = -2.0 * c / a0;
        self.a2 = (1.0 - al) / a0;
        self.on = true;
    }

    #[inline]
    fn tick(&mut self, x: f64) -> f64 {
        if !self.on { return x; }
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }

    fn reset_state(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }
}

#[inline]
fn rnd(s: &mut u32) -> f64 {
    *s ^= *s << 13;
    *s ^= *s >> 17;
    *s ^= *s << 5;
    (*s as f64 + 1.0) / 4294967297.0
}

/// `lrint` (round to nearest, ties to even) used by the ADPCM encoder.
#[inline]
fn lrint(x: f64) -> i32 {
    let r = x.round();
    if (r - x).abs() == 0.5 && (r as i64) % 2 != 0 {
        (r - x.signum()) as i32
    } else {
        r as i32
    }
}

/// Fitted control values from one `.synth` stage.
#[derive(Clone, Debug)]
pub struct FlipnoteParams {
    preset: usize,
    drive: f64,
    hiss: f64,
    outg: f64,
    autolvl: bool,
    gate_thr: f64,
    lo_hz: f64,
    hi_hz: f64,
    pres: f64,
    grain: f64,
    alias: f64,
}

impl FlipnoteParams {
    pub fn from_stage(stage: &Stage) -> Self {
        let preset = (stage.get("preset") + 0.5).clamp(0.0, 7.0) as usize;
        let drive = 10.0_f64.powf(stage.get("drive_db") as f64 / 20.0);
        let hiss = stage.get("hiss") as f64 / 100.0;
        let outg = 10.0_f64.powf(stage.get("out_db") as f64 / 20.0);
        let autolvl = stage.get("auto_level") > 0.5;
        let gate_thr = (10.0_f64.powf(stage.get("gate_db") as f64 / 20.0)).max(1e-6);
        let lo_hz = stage.get("low_hz") as f64;
        let hi_hz = stage.get("high_hz") as f64;
        let pres = stage.get("presence_db") as f64;
        let grain_knob = (stage.get("sparkle") as f64 / 100.0).max(0.0);
        let alias = (stage.get("alias") as f64 / 100.0).clamp(0.0, 1.0);
        let ps = &PRESETS[preset];
        let grain = if grain_knob <= 1.0 {
            ps.grain * grain_knob
        } else {
            ps.grain + 1.3 * (grain_knob - 1.0)
        };
        Self {
            preset, drive, hiss, outg, autolvl, gate_thr, lo_hz, hi_hz,
            pres, grain, alias,
        }
    }
}

/// Stateful mono DSi-mic / ADPCM processor.
#[derive(Clone, Debug)]
pub struct FlipnoteSpeaker {
    step: f64,
    span: f64,
    sc: f64,
    fa_over_sr: f64,
    out_lag: i64,
    rb: Vec<f64>,
    rb_mask: i64,
    n_in: i64,
    m: i64,
    ob: Vec<f32>,
    ob_mask: i64,
    ph: i64,
    aa1: Bq,
    aa2: Bq,
    hp: Bq,
    lp: Bq,
    sh: Bq,
    hp_nz: Bq,
    lp_nz: Bq,
    last_f_lo: f64,
    last_f_hi: f64,
    last_sh_hz: f64,
    last_sh_db: f64,
    dc_a: f64,
    dc_x: f64,
    dc_y: f64,
    ema: f64,
    a_up: f64,
    a_dn: f64,
    in_env: f64,
    a_in_up: f64,
    a_in_dn: f64,
    rng: u32,
    grng: u32,
    pred: i32,
    idx: usize,
    held: f32,
    gr_env: f64,
    gr_prev: f64,
    a_gr_up: f64,
    a_gr_dn: f64,
}

impl FlipnoteSpeaker {
    pub fn new(sample_rate: f32) -> Self {
        let sr = sample_rate as f64;
        let step = sr / FA_HZ;
        let span = HALF as f64 * step;
        let fa_over_sr = FA_HZ / sr;
        let sc = fa_over_sr.max(1.0).min(5.0);
        let out_lag = (span + (HALF as f64 * sc + 2.0) * step).ceil() as i64 + 1;
        let rb_len = ((out_lag as f64 / step + 2.0 * span + 8.0).ceil() as usize).next_power_of_two();
        let ob_len = ((out_lag as f64 / step + HALF as f64 * sc + 8.0).ceil() as usize).next_power_of_two();
        let mut aa1 = Bq::off();
        let mut aa2 = Bq::off();
        aa1.lp_q(AA_HZ, 0.5412);
        aa2.lp_q(AA_HZ, 1.3066);
        Self {
            step, span, sc, fa_over_sr, out_lag,
            rb: vec![0.0; rb_len], rb_mask: rb_len as i64 - 1,
            n_in: 0, m: 0,
            ob: vec![0.0; ob_len], ob_mask: ob_len as i64 - 1,
            ph: 0,
            aa1, aa2,
            hp: Bq::off(), lp: Bq::off(), sh: Bq::off(),
            hp_nz: Bq::off(), lp_nz: Bq::off(),
            last_f_lo: -1.0, last_f_hi: -1.0, last_sh_hz: -1.0, last_sh_db: -1.0,
            dc_a: (-TAU * DC_HZ / FA_HZ).exp(),
            dc_x: 0.0, dc_y: 0.0,
            ema: 3000.0 * 3000.0,
            a_up: 1.0 - (-1.0 / (UP_TAU * FA_HZ)).exp(),
            a_dn: 1.0 - (-1.0 / (DN_TAU * FA_HZ)).exp(),
            in_env: 0.0,
            a_in_up: 1.0 - (-1.0 / (GATE_UP * sr)).exp(),
            a_in_dn: 1.0 - (-1.0 / (GATE_DN * sr)).exp(),
            rng: 2463534242, grng: 1013904223,
            pred: 0, idx: 0, held: 0.0,
            gr_env: 0.0, gr_prev: 0.0,
            a_gr_up: 1.0 - (-1.0 / (GRAIN_UP * CAP_HZ)).exp(),
            a_gr_dn: 1.0 - (-1.0 / (GRAIN_DN * CAP_HZ)).exp(),
        }
    }

    pub fn reset(&mut self) {
        self.rb.fill(0.0);
        self.n_in = 0;
        self.m = 0;
        self.ob.fill(0.0);
        self.ph = 0;
        for bq in [&mut self.hp, &mut self.lp, &mut self.sh,
                   &mut self.hp_nz, &mut self.lp_nz] {
            bq.reset_state();
        }
        self.aa1.reset_state();
        self.aa2.reset_state();
        self.dc_x = 0.0;
        self.dc_y = 0.0;
        self.last_f_lo = -1.0;
        self.last_f_hi = -1.0;
        self.last_sh_hz = -1.0;
        self.last_sh_db = -1.0;
        self.pred = 0;
        self.idx = 0;
        self.held = 0.0;
        self.ema = 3000.0 * 3000.0;
        self.in_env = 0.0;
        self.gr_env = 0.0;
        self.gr_prev = 0.0;
        self.rng = 2463534242;
        self.grng = 1013904223;
    }

    pub fn process(&mut self, l: &mut [f32], r: &mut [f32], params: &FlipnoteParams) {
        let n = l.len().min(r.len());
        if n == 0 { return; }
        let ps = &PRESETS[params.preset];
        let target = ps.level * params.drive;
        let sigma = HISS_UNIT * ps.hiss * params.hiss;
        let mut grain = params.grain;
        let f_lo = if params.lo_hz > 0.0 {
            params.lo_hz
        } else if params.lo_hz < 0.0 {
            0.0
        } else {
            ps.lowcut
        };
        let f_hi = if params.hi_hz > 0.0 {
            params.hi_hz
        } else if params.hi_hz < 0.0 {
            0.0
        } else {
            ps.highcut
        };
        if params.hi_hz > 0.0 && f_hi > 0.0 {
            let gs = f_hi / (0.45 * CAP_HZ);
            grain *= if gs > 1.0 { 1.0 } else { gs };
        }
        let sh_db = ps.sh_db + params.pres;
        let sh_hz = if ps.sh_hz > 0.0 {
            ps.sh_hz
        } else if params.pres.abs() > 1e-9 {
            2000.0
        } else {
            0.0
        };
        if f_lo != self.last_f_lo || f_hi != self.last_f_hi
            || sh_hz != self.last_sh_hz || sh_db != self.last_sh_db {
            self.hp.set(f_lo, true);
            self.lp.set(f_hi, false);
            self.sh.shelf_set(sh_hz, sh_db);
            self.hp_nz.set(if params.lo_hz > 0.0 { f_lo } else { 0.0 }, true);
            self.lp_nz.set(if params.hi_hz > 0.0 { f_hi } else { 0.0 }, false);
            self.last_f_lo = f_lo;
            self.last_f_hi = f_hi;
            self.last_sh_hz = sh_hz;
            self.last_sh_db = sh_db;
        }
        let tbl = kernel();
        let rb_mask = self.rb_mask;
        let ob_mask = self.ob_mask;
        let step = self.step;
        let span = self.span;
        let sc = self.sc;
        let out_lag = self.out_lag;
        let fa_over_sr = self.fa_over_sr;

        for i in 0..n {
            let xin = (0.5 * (l[i] + r[i])) as f64;
            let pw_in = xin * xin;
            self.in_env += if pw_in > self.in_env { self.a_in_up } else { self.a_in_dn }
                * (pw_in - self.in_env);
            self.rb[(self.n_in & rb_mask) as usize] = xin;
            self.n_in += 1;

            while (self.m as f64 * step + span).floor() <= (self.n_in - 1) as f64 {
                let tc = self.m as f64 * step;
                let mut acc = 0.0;
                let mut wsum = 0.0;
                let k0 = (tc - span).ceil() as i64;
                let k1 = (tc + span).floor() as i64;
                for k in k0..=k1 {
                    let u = (k as f64 - tc) / step + HALF as f64;
                    let pos = u * TBL_RES as f64;
                    let ip = pos as i64;
                    if ip < 0 || ip >= 2 * HALF * TBL_RES { continue; }
                    let fr = pos - ip as f64;
                    let w = tbl[ip as usize] as f64 * (1.0 - fr)
                        + tbl[(ip + 1) as usize] as f64 * fr;
                    acc += w * self.rb[k.rem_euclid(rb_mask + 1) as usize];
                    wsum += w;
                }
                let mut x = (if wsum != 0.0 { acc / wsum } else { 0.0 }) * 32768.0;
                // AIC3000D ADC DC blocker, ~15 Hz corner rescaled to FA_HZ.
                let dc_y = x - self.dc_x + self.dc_a * self.dc_y;
                self.dc_x = x;
                self.dc_y = dc_y;
                x = dc_y;
                x = self.sh.tick(self.lp.tick(self.hp.tick(x)));
                let pw = x * x;
                self.ema += if pw > self.ema { self.a_up } else { self.a_dn }
                    * (pw - self.ema);
                let mut gate = (self.in_env.sqrt() / params.gate_thr).min(1.0);
                gate = gate * gate * (3.0 - 2.0 * gate);
                let sigma_eff = sigma * gate;
                let nz = if sigma_eff > 0.0 {
                    sigma_eff * (-2.0 * rnd(&mut self.rng).ln()).sqrt()
                        * (TAU * rnd(&mut self.rng)).cos()
                } else {
                    0.0
                };
                x += self.lp_nz.tick(self.hp_nz.tick(nz));
                let g = if params.autolvl {
                    (target / (self.ema + 1e-3).sqrt()).min(100.0)
                } else {
                    params.drive
                };
                x *= g;
                x = x.clamp(-32768.0, 32767.0);
                let xl = self.aa2.tick(self.aa1.tick(x));
                x = params.alias * x + (1.0 - params.alias) * xl;
                if self.ph == 0 {
                    if grain > 0.0 {
                        let mag = x.abs();
                        self.gr_env += if mag > self.gr_env { self.a_gr_up } else { self.a_gr_dn }
                            * (mag - self.gr_env);
                        let w = 2.0 * rnd(&mut self.grng) - 1.0;
                        let hp = (w - self.gr_prev)
                            + GRAIN_ALT * if rnd(&mut self.grng) < 0.5 { -1.0 } else { 1.0 };
                        self.gr_prev = w;
                        let env_gate = self.gr_env / (self.gr_env + 500.0);
                        x += GRAIN_UNIT * grain * STEP[self.idx] as f64 * env_gate * hp;
                    }
                    let xi = lrint(x).clamp(-32768, 32767);
                    // IMA ADPCM round trip, predictor 0 / step index 0.
                    let s = STEP[self.idx];
                    let mut d = xi - self.pred;
                    let mut nb = 0;
                    if d < 0 { nb = 8; d = -d; }
                    if d >= s { nb |= 4; d -= s; }
                    if d >= (s >> 1) { nb |= 2; d -= s >> 1; }
                    if d >= (s >> 2) { nb |= 1; }
                    let mut v = s >> 3;
                    if nb & 1 != 0 { v += s >> 2; }
                    if nb & 2 != 0 { v += s >> 1; }
                    if nb & 4 != 0 { v += s; }
                    self.pred += if nb & 8 != 0 { -v } else { v };
                    self.pred = self.pred.clamp(-32768, 32767);
                    self.idx = (self.idx as i32 + IDX[(nb & 7) as usize]).clamp(0, 88) as usize;
                    self.held = self.pred as f32 / 32768.0f32;
                }
                self.ph = (self.ph + 1) % DEC;
                self.ob[(self.m & ob_mask) as usize] = self.held;
                self.m += 1;
            }

            let tj = ((self.n_in - 1) as f64 - out_lag as f64) * fa_over_sr;
            let q0 = (tj - HALF as f64 * sc).ceil() as i64;
            let q1 = (tj + HALF as f64 * sc).floor() as i64;
            let mut oacc = 0.0;
            let mut osum = 0.0;
            for k in q0..=q1 {
                if k < 0 || k >= self.m { continue; }
                let u = (k as f64 - tj) / sc + HALF as f64;
                let pos = u * TBL_RES as f64;
                let ip = pos as i64;
                if ip < 0 || ip >= 2 * HALF * TBL_RES { continue; }
                let fr = pos - ip as f64;
                let w = tbl[ip as usize] as f64 * (1.0 - fr)
                    + tbl[(ip + 1) as usize] as f64 * fr;
                oacc += w * self.ob[(k & ob_mask) as usize] as f64;
                osum += w;
            }
            let wet = if osum != 0.0 { oacc / osum } else { 0.0 };
            let v = (params.outg * wet) as f32;
            l[i] = v;
            r[i] = v;
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::synth::{SynthChain, SynthLibrary, parse};

    #[test]
    fn flipnote_speaker_is_deterministic_and_silent_at_silence() {
        let def = SynthLibrary::get().get_def("Flipnote Speaker")
            .expect("missing Flipnote Speaker def");
        assert_eq!(def.stages.len(), 1);
        assert_eq!(def.stages[0].op, super::super::Op::FlipnoteSpeaker);

        let signal: Vec<f32> = (0..4096)
            .map(|i| (i as f32 * 0.07).sin() * 0.35)
            .collect();
        let mut a = SynthChain::new(def, 48000.0);
        let (mut al, mut ar) = (signal.clone(), signal.clone());
        a.process(&mut al, &mut ar);
        let mut b = SynthChain::new(def, 48000.0);
        let (mut bl, mut br) = (signal.clone(), signal);
        b.process(&mut bl, &mut br);
        assert_eq!(al, bl);
        assert_eq!(ar, br);
        assert!(al.iter().all(|s| s.is_finite()));
        assert!(al.iter().any(|s| *s != 0.0));

        let mut c = SynthChain::new(def, 48000.0);
        let (mut zl, mut zr) = (vec![0.0; 4096], vec![0.0; 4096]);
        c.process(&mut zl, &mut zr);
        assert!(zl.iter().all(|s| *s == 0.0));
        assert!(zr.iter().all(|s| *s == 0.0));
    }

    #[test]
    fn flipnote_speaker_params_are_strict() {
        let def = include_str!("../../../../share/synth/flipnote_speaker.synth");
        assert!(parse(&def.replace("  preset 1", "  preset 9"), None).is_err());
        assert!(parse(&def.replace("  alias 100.0", "  alias 101.0"), None).is_err());
        assert!(parse(&def.replace("  alias 100.0", "  unknown 100.0"), None).is_err());
    }
}
