//! Loaded `.synth` definitions and name resolution.
//!
//! The shipped effects are **data files** under `share/synth/`, embedded so
//! playback works even with a missing data directory.  User `.synth` files in
//! layered `synth/` directories can override them or add new ones.
//!
//! File/definition names keep the original plugin name for credit and
//! provenance (e.g. `Fruity Reeverb 2`).  Most definitions are honest
//! Circolate-native role substitutes, not bit-exact emulations; `Flipnote
//! Speaker` is a source-faithful native port of its canonical C DSP.  Plugins
//! with unknown semantics (`OTT`, `iZotope Trash 2`, `Stutter Edit 2`,
//! `MAutoPitch`) have no `.synth` and remain unresolved.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::OnceLock;

use super::{SynthDef, parse, parse_file};

const BUILTINS: &[(&str, &str)] = &[
    ("Effector", include_str!("../../../../share/synth/effector.synth")),
    ("EQUO", include_str!("../../../../share/synth/equo.synth")),
    ("Flipnote Speaker", include_str!("../../../../share/synth/flipnote_speaker.synth")),
    ("Fruity 7 Band EQ", include_str!("../../../../share/synth/fruity/fruity_7_band_eq.synth")),
    ("Fruity Blood Overdrive", include_str!("../../../../share/synth/fruity/fruity_blood_overdrive.synth")),
    ("Fruity Chorus", include_str!("../../../../share/synth/fruity/fruity_chorus.synth")),
    ("Fruity Compressor", include_str!("../../../../share/synth/fruity/fruity_compressor.synth")),
    ("Fruity Delay 2", include_str!("../../../../share/synth/fruity/fruity_delay_2.synth")),
    ("Fruity Delay 3", include_str!("../../../../share/synth/fruity/fruity_delay_3.synth")),
    ("Fruity Delay Bank", include_str!("../../../../share/synth/fruity/fruity_delay_bank.synth")),
    ("Fruity Fast Dist", include_str!("../../../../share/synth/fruity/fruity_fast_dist.synth")),
    ("Fruity Filter", include_str!("../../../../share/synth/fruity/fruity_filter.synth")),
    ("Fruity Flanger", include_str!("../../../../share/synth/fruity/fruity_flanger.synth")),
    ("Fruity Flangus", include_str!("../../../../share/synth/fruity/fruity_flangus.synth")),
    ("Fruity Free Filter", include_str!("../../../../share/synth/fruity/fruity_free_filter.synth")),
    ("Fruity Limiter", include_str!("../../../../share/synth/fruity/fruity_limiter.synth")),
    ("Fruity Parametric EQ", include_str!("../../../../share/synth/fruity/fruity_parametric_eq.synth")),
    ("Fruity Parametric EQ 2", include_str!("../../../../share/synth/fruity/fruity_parametric_eq_2.synth")),
    ("Fruity Phaser", include_str!("../../../../share/synth/fruity/fruity_phaser.synth")),
    ("Fruity Reeverb", include_str!("../../../../share/synth/fruity/fruity_reeverb.synth")),
    ("Fruity Reeverb 2", include_str!("../../../../share/synth/fruity/fruity_reeverb_2.synth")),
    ("Fruity Soft Clipper", include_str!("../../../../share/synth/fruity/fruity_soft_clipper.synth")),
    ("Fruity Squeeze", include_str!("../../../../share/synth/fruity/fruity_squeeze.synth")),
    ("Fruity Stereo Enhancer", include_str!("../../../../share/synth/fruity/fruity_stereo_enhancer.synth")),
    ("Soundgoodizer", include_str!("../../../../share/synth/soundgoodizer.synth")),
    ("Transient Processor", include_str!("../../../../share/synth/transient_processor.synth")),
];

fn normalize_slug(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else {
            out.push('_');
        }
    }
    out.trim_matches('_').to_string()
}

/// Resolve an effect-shim target name to a native `.synth` definition name.
///
/// Names keep the original plugin name for credit/provenance. Matching is by
/// normalized slug, so Halotext targets like `Fruity_Parametric_EQ_2` resolve
/// to the `Fruity Parametric EQ 2` definition.
pub fn resolve_name(target: &str) -> Option<String> {
    let t = normalize_slug(target);
    let lib = SynthLibrary::get();
    lib.defs.keys().find(|name| normalize_slug(name) == t).cloned()
}

/// Resolve an effect target (shim or mixer insert) to a native `.synth`
/// definition.  `CIRCOLATE_VST_SHIMS=1` opts back into VST3 fallback hosts.
pub fn native_role_def(target: &str) -> Option<&'static SynthDef> {
    if std::env::var_os("CIRCOLATE_VST_SHIMS").is_some() {
        return None;
    }
    let t = normalize_slug(target);
    SynthLibrary::get()
        .defs
        .iter()
        .find(|(name, _)| normalize_slug(name) == t)
        .map(|(_, def)| def)
}

#[derive(Debug, Default)]
pub struct SynthLibrary {
    defs: HashMap<String, SynthDef>,
}

impl SynthLibrary {
    pub fn get() -> &'static SynthLibrary {
        static INSTANCE: OnceLock<SynthLibrary> = OnceLock::new();
        INSTANCE.get_or_init(Self::scan)
    }

    /// Built-ins plus user overrides from layered `synth/` directories.
    pub fn scan() -> Self {
        let mut defs = HashMap::new();
        for (name, text) in BUILTINS {
            match parse(text, Some(name)) {
                Ok(def) => { defs.insert(name.to_string(), def); }
                Err(e) => eprintln!("circolate synth: built-in {name} invalid: {e}"),
            }
        }
        // Layered dirs are highest priority first; first definition wins.
        for dir in crate::paths::layered_dirs("synth") {
            let Ok(entries) = std::fs::read_dir(&dir) else { continue };
            let mut files: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("synth"))
                .collect();
            files.sort();
            for path in files {
                match parse_file(&path) {
                    Ok(def) => {
                        defs.entry(def.name.clone()).or_insert(def);
                    }
                    Err(e) => eprintln!("circolate synth: {} skipped: {e}", path.display()),
                }
            }
        }
        Self { defs }
    }

    pub fn get_def(&self, name: &str) -> Option<&SynthDef> {
        self.defs.get(name)
    }

    pub fn names(&self) -> Vec<&str> {
        let mut names: Vec<&str> = self.defs.keys().map(String::as_str).collect();
        names.sort();
        names
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_defs_all_parse() {
        let lib = SynthLibrary::scan();
        for (name, _) in BUILTINS {
            let def = lib.get_def(name).expect("missing built-in");
            assert!(!def.credits.is_empty(), "missing credit for {name}");
        }
        assert_eq!(resolve_name("Fruity_Parametric_EQ_2").as_deref(), Some("Fruity Parametric EQ 2"));
        assert_eq!(resolve_name("Fruity Reeverb 2").as_deref(), Some("Fruity Reeverb 2"));
        assert_eq!(resolve_name("OTT"), None);
        assert_eq!(resolve_name("MAutoPitch"), None);
        assert_eq!(
            native_role_def("Fruity_Parametric_EQ_2").map(|d| d.name.as_str()),
            Some("Fruity Parametric EQ 2")
        );
        assert!(native_role_def("OTT").is_none());
    }
}
