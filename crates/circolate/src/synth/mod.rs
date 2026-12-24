//! Circolate's software-native `.synth` format.
//!
//! A `.synth` is **pure data**: an ordered stack of DSP stages interpreted by
//! Circolate's own fixed primitive library (`dsp.rs`).  No hardware model, no
//! register tables, no VST/CLAP ABI, no external binaries.  Like an image
//! editor's layer stack, the file says *which* operations to run and with what
//! parameters; the compiled primitives do the work.
//!
//! Grammar and rules: `docs/SYNTH.md`.  The parser is strict — unknown
//! directives, unknown keys, and out-of-range values are errors, never
//! silently ignored.

pub mod builder;
pub mod dsp;
mod flipnote;
mod library;

pub use dsp::SynthChain;
pub use library::{SynthLibrary, native_role_def, resolve_name};

use std::collections::HashMap;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SynthKind {
    Effect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Op {
    Gain,
    Eq,
    Filter,
    Drive,
    Limiter,
    Delay,
    Reverb,
    Width,
    FlipnoteSpeaker,
}

#[derive(Clone, Copy, Debug)]
pub struct ParamSpec {
    pub key: &'static str,
    pub min: f32,
    pub max: f32,
    pub default: f32,
}

impl Op {
    pub fn name(self) -> &'static str {
        match self {
            Op::Gain    => "gain",
            Op::Eq      => "eq",
            Op::Filter  => "filter",
            Op::Drive   => "drive",
            Op::Limiter => "limiter",
            Op::Delay   => "delay",
            Op::Reverb  => "reverb",
            Op::Width   => "width",
            Op::FlipnoteSpeaker => "flipnote_speaker",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "gain" => Some(Op::Gain),
            "eq" => Some(Op::Eq),
            "filter" => Some(Op::Filter),
            "drive" => Some(Op::Drive),
            "limiter" => Some(Op::Limiter),
            "delay" => Some(Op::Delay),
            "reverb" => Some(Op::Reverb),
            "width" => Some(Op::Width),
            "flipnote_speaker" => Some(Op::FlipnoteSpeaker),
            _ => None,
        }
    }

    /// Strict parameter vocabulary with ranges and defaults for one primitive.
    pub fn params(self) -> &'static [ParamSpec] {
        use Op::*;
        match self {
            Gain => &[
                ParamSpec { key: "level_db", min: -60.0, max: 24.0, default: 0.0 },
            ],
            Eq => &[
                ParamSpec { key: "low_db",  min: -18.0, max: 18.0, default: 0.0 },
                ParamSpec { key: "mid_db",  min: -18.0, max: 18.0, default: 0.0 },
                ParamSpec { key: "high_db", min: -18.0, max: 18.0, default: 0.0 },
            ],
            Filter => &[
                ParamSpec { key: "cutoff", min: 20.0, max: 20000.0, default: 12000.0 },
                ParamSpec { key: "q",      min: 0.1,  max: 20.0,    default: 0.707 },
                ParamSpec { key: "kind",   min: 0.0,  max: 2.0,     default: 0.0 }, // lp|hp|bp
            ],
            Drive => &[
                ParamSpec { key: "amount", min: 0.0, max: 1.0, default: 0.0 },
            ],
            Limiter => &[
                ParamSpec { key: "ceiling", min: 0.1,  max: 1.0,  default: 0.95 },
                ParamSpec { key: "release", min: 0.005, max: 0.5, default: 0.05 },
            ],
            Delay => &[
                ParamSpec { key: "time",     min: 0.001, max: 2.0,  default: 0.25 },
                ParamSpec { key: "feedback", min: 0.0,   max: 0.95, default: 0.3 },
                ParamSpec { key: "mix",      min: 0.0,   max: 1.0,  default: 0.25 },
            ],
            Reverb => &[
                ParamSpec { key: "size",  min: 0.05, max: 1.0, default: 0.5 },
                ParamSpec { key: "decay", min: 0.0,  max: 0.98, default: 0.6 },
                ParamSpec { key: "damp",  min: 0.0,  max: 1.0, default: 0.3 },
                ParamSpec { key: "mix",   min: 0.0,  max: 1.0, default: 0.25 },
            ],
            Width => &[
                ParamSpec { key: "amount", min: 0.0, max: 2.0, default: 1.0 },
            ],
            // Eleven controls of the canonical FlipnoteSpeaker DSP (mono).
            FlipnoteSpeaker => &[
                ParamSpec { key: "preset",      min: 0.0,  max: 7.0,    default: 1.0 },
                ParamSpec { key: "drive_db",    min: -12.0, max: 40.0,  default: 0.0 },
                ParamSpec { key: "hiss",        min: 0.0,  max: 200.0,  default: 0.0 },
                ParamSpec { key: "out_db",      min: -24.0, max: 12.0,  default: -6.0 },
                ParamSpec { key: "auto_level",  min: 0.0,  max: 1.0,    default: 0.0 },
                ParamSpec { key: "gate_db",     min: -90.0, max: 0.0,   default: -45.0 },
                ParamSpec { key: "low_hz",      min: -1.0, max: 4000.0, default: 0.0 },
                ParamSpec { key: "high_hz",     min: -1.0, max: 4000.0, default: 0.0 },
                ParamSpec { key: "presence_db", min: -12.0, max: 12.0,  default: 0.0 },
                ParamSpec { key: "sparkle",     min: 0.0,  max: 200.0,  default: 100.0 },
                ParamSpec { key: "alias",       min: 0.0,  max: 100.0,  default: 100.0 },
            ],
        }
    }
}

#[derive(Clone, Debug)]
pub struct Stage {
    pub op: Op,
    pub params: HashMap<String, f32>,
}

impl Stage {
    pub fn get(&self, key: &str) -> f32 {
        self.params.get(key).copied()
            .or_else(|| Op::params(self.op).iter().find(|p| p.key == key).map(|p| p.default))
            .unwrap_or(0.0)
    }
}

#[derive(Clone, Debug)]
pub struct SynthDef {
    pub name: String,
    pub author: String,
    pub license: String,
    /// Provenance of this definition, matching `.patch`/`CHIP.md`.
    pub origin: String,
    /// Names of the source effects/hardware/people this role honours.
    /// Kept even when the original VST3 is not loaded, so credit survives.
    pub credits: Vec<String>,
    pub kind: SynthKind,
    pub stages: Vec<Stage>,
}

#[derive(Debug)]
pub struct ParseError {
    pub path: Option<String>,
    pub line: usize,
    pub message: String,
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.path {
            Some(p) => write!(f, "{}:{}: {}", p, self.line, self.message),
            None => write!(f, "{}:{}: {}", "<synth>", self.line, self.message),
        }
    }
}
impl std::error::Error for ParseError {}

fn err(path: Option<&str>, line: usize, msg: impl Into<String>) -> ParseError {
    ParseError { path: path.map(str::to_string), line, message: msg.into() }
}

fn unquote(s: &str) -> Result<String, String> {
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        Ok(s[1..s.len() - 1].to_string())
    } else if !s.is_empty() && !s.contains(char::is_whitespace) && !s.contains('"') {
        Ok(s.to_string())
    } else {
        Err(format!("expected quoted string or single token, got {:?}", s))
    }
}

/// Parse one `.synth` document strictly.
pub fn parse(text: &str, path: Option<&str>) -> Result<SynthDef, ParseError> {
    let mut name: Option<String> = None;
    let mut author = String::new();
    let mut license = String::new();
    let mut origin = "handwritten".to_string();
    let mut credits: Vec<String> = Vec::new();
    let mut kind: Option<SynthKind> = None;
    let mut stages: Vec<Stage> = Vec::new();
    let mut cur: Option<Stage> = None;

    let mut lines = text.lines().enumerate();
    loop {
        let Some((idx, raw)) = lines.next() else {
            return Err(err(path, 1, "empty .synth"));
        };
        let body = match raw.split_once('#') { Some((a, _)) => a, None => raw };
        if body.trim().is_empty() { continue; }
        if body.trim() != "synth 1" {
            return Err(err(path, idx + 1, "first directive must be 'synth 1'"));
        }
        break;
    }

    for (idx, raw) in lines {
        let lineno = idx + 1;
        let line = match raw.split_once('#') { Some((a, _)) => a, None => raw };
        if line.trim().is_empty() { continue; }
        let indented = line.starts_with(' ') || line.starts_with('\t');
        let trimmed = line.trim();
        let mut parts = trimmed.split_whitespace();
        let head = parts.next().unwrap();

        if indented {
            // Parameter line belonging to the current stage.
            let Some(stage) = cur.as_mut() else {
                return Err(err(path, lineno, "parameter line without a 'stage'"));
            };
            let specs = Op::params(stage.op);
            let key = head;
            let spec = specs.iter().find(|p| p.key == key)
                .ok_or_else(|| err(path, lineno, format!("unknown key '{}' for stage '{}'", key, stage.op.name())))?;
            let raw_val = parts.next()
                .ok_or_else(|| err(path, lineno, format!("missing value for '{}'", key)))?;
            if parts.next().is_some() {
                return Err(err(path, lineno, format!("extra tokens after '{}'", key)));
            }
            // `kind` on the filter stage is an enum (lp|hp|bp), stored as 0|1|2.
            let val = if stage.op == Op::Filter && key == "kind" {
                match raw_val {
                    "lp" => 0.0, "hp" => 1.0, "bp" => 2.0,
                    _ => return Err(err(path, lineno, format!("unknown filter kind '{}' (lp|hp|bp)", raw_val))),
                }
            } else {
                let v: f32 = raw_val.parse().map_err(|_| err(path, lineno, format!("invalid number '{}'", raw_val)))?;
                if !(spec.min..=spec.max).contains(&v) || !v.is_finite() {
                    return Err(err(path, lineno, format!("'{}' = {} out of range {}..{}", key, v, spec.min, spec.max)));
                }
                v
            };
            stage.params.insert(key.to_string(), val);
        } else {
            cur = None;
            match head {
                "synth" => {
                    if lineno != 1 { return Err(err(path, lineno, "'synth' must be the first directive")); }
                }
                "name" | "author" | "license" | "origin" | "credit" => {
                    let val = trimmed[head.len()..].trim();
                    if val.is_empty() {
                        return Err(err(path, lineno, format!("missing value for '{}'", head)));
                    }
                    let s = unquote(val).map_err(|m| err(path, lineno, m))?;
                    match head {
                        "name" => name = Some(s),
                        "author" => author = s,
                        "license" => license = s,
                        "origin" => origin = s,
                        "credit" => credits.push(s),
                        _ => unreachable!(),
                    }
                }
                "kind" => {
                    let val = parts.next().ok_or_else(|| err(path, lineno, "missing value for 'kind'"))?;
                    if parts.next().is_some() { return Err(err(path, lineno, "extra tokens after 'kind'")); }
                    kind = Some(match val {
                        "effect" => SynthKind::Effect,
                        _ => return Err(err(path, lineno, format!("unknown kind '{}' (effect)", val))),
                    });
                }
                "stage" => {
                    let val = parts.next().ok_or_else(|| err(path, lineno, "missing stage primitive"))?;
                    if parts.next().is_some() { return Err(err(path, lineno, "extra tokens after 'stage'")); }
                    let op = Op::parse(val)
                        .ok_or_else(|| err(path, lineno, format!("unknown primitive '{}'", val)))?;
                    let stage = Stage { op, params: HashMap::new() };
                    cur = Some(stage);
                }
                _ => return Err(err(path, lineno, format!("unknown directive '{}'", head))),
            }
            if head == "stage" {
                stages.push(cur.clone().unwrap());
            }
        }
    }

    let name = name.ok_or_else(|| err(path, 1, "missing 'name'"))?;
    let kind = kind.ok_or_else(|| err(path, 1, "missing 'kind'"))?;
    Ok(SynthDef { name, author, license, origin, credits, kind, stages })
}

pub fn parse_file(path: &Path) -> Result<SynthDef, ParseError> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| err(Some(&path.display().to_string()), 0, e.to_string()))?;
    parse(&text, Some(&path.display().to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_strict_synth_and_rejects_bad_keys() {
        let good = r#"synth 1
name "Circolate Reverb"
author "circolate"
license CC0
kind effect

stage reverb
  size 0.6
  decay 0.5
  damp 0.3
  mix 0.25
"#;
        let d = parse(good, None).unwrap();
        assert_eq!(d.name, "Circolate Reverb");
        assert_eq!(d.stages.len(), 1);
        assert_eq!(d.stages[0].op, Op::Reverb);
        assert_eq!(d.stages[0].get("mix"), 0.25);

        let bad = good.replace("  size 0.6", "  unknown 0.6");
        assert!(parse(&bad, None).is_err());
        let oob = good.replace("  mix 0.25", "  mix 2.0");
        assert!(parse(&oob, None).is_err());
    }
}
