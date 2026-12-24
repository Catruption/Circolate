//! Strict validator and `.synthpack` builder.
//!
//! `circolate synth build <dir> [--out FILE.synthpack]` walks `.synth` source
//! files, validates every directive/key/range, and optionally writes a single
//! portable bundle.  Binary plugins are never inputs.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};

use super::{SynthDef, parse_file};

pub fn walk(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for entry in std::fs::read_dir(&d)
            .with_context(|| format!("reading {}", d.display()))? {
            let path = entry?.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().and_then(|s| s.to_str()) == Some("synth") {
                files.push(path);
            }
        }
    }
    files.sort();
    Ok(files)
}

pub fn validate_dir(dir: &Path) -> Result<Vec<(PathBuf, SynthDef)>> {
    let files = walk(dir)?;
    if files.is_empty() {
        bail!("no .synth files in {}", dir.display());
    }
    let mut out = Vec::new();
    let mut names = std::collections::HashSet::new();
    for path in files {
        let def = parse_file(&path)?;
        if !names.insert(def.name.clone()) {
            bail!("{}: duplicate synth name '{}'", path.display(), def.name);
        }
        out.push((path, def));
    }
    Ok(out)
}

/// Write a compact JSON `.synthpack` containing only validated definitions.
pub fn write_pack(defs: &[(PathBuf, SynthDef)], out: &Path) -> Result<()> {
    let items: Vec<serde_json::Value> = defs.iter().map(|(_, d)| {
        let stages: Vec<serde_json::Value> = d.stages.iter().map(|s| {
            let mut params = serde_json::Map::new();
            let mut keys: Vec<&String> = s.params.keys().collect();
            keys.sort();
            for k in keys {
                params.insert(k.clone(), serde_json::json!(s.params[k]));
            }
            serde_json::json!({ "op": s.op.name(), "params": params })
        }).collect();
        serde_json::json!({
            "name": d.name,
            "author": d.author,
            "license": d.license,
            "origin": d.origin,
            "credits": d.credits,
            "kind": "effect",
            "stages": stages,
        })
    }).collect();
    let pack = serde_json::json!({ "synthpack": 1, "synths": items });
    let text = serde_json::to_string_pretty(&pack)?;
    std::fs::write(out, format!("{text}\n"))
        .with_context(|| format!("writing {}", out.display()))?;
    Ok(())
}

pub fn run(args: &[String]) -> Result<()> {
    let mut positional = Vec::new();
    let mut out: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--out" | "-o" => {
                i += 1;
                let v = args.get(i).context("--out needs a path")?;
                out = Some(PathBuf::from(v));
            }
            "--help" | "-h" => {
                println!("usage: circolate synth build <dir> [--out FILE.synthpack]\n\n\
                          Strictly validates .synth sources; with --out, writes a .synthpack bundle.");
                return Ok(());
            }
            a if a.starts_with('-') => bail!("unknown option {a}"),
            a => positional.push(PathBuf::from(a)),
        }
        i += 1;
    }
    let Some(dir) = positional.first() else {
        bail!("usage: circolate synth build <dir> [--out FILE.synthpack]");
    };
    let defs = validate_dir(dir)?;
    for (path, def) in &defs {
        println!("ok   {} ({}: {} stage(s))",
                 path.display(), def.name, def.stages.len());
    }
    if let Some(out) = out {
        write_pack(&defs, &out)?;
        println!("wrote {} ({} synth(s))", out.display(), defs.len());
    } else {
        println!("{} synth(s) valid (pass --out to write .synthpack)", defs.len());
    }
    Ok(())
}

pub fn run_list() -> Result<()> {
    let lib = super::SynthLibrary::get();
    for name in lib.names() {
        if let Some(def) = lib.get_def(name) {
            println!("{:<24} {} stage(s)  {}", name, def.stages.len(), def.license);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_shipped_synth_sources() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../share/synth");
        let defs = validate_dir(&root).unwrap();
        assert!(defs.len() >= 8);
        let tmp = std::env::temp_dir().join("circolate-test.synthpack");
        write_pack(&defs, &tmp).unwrap();
        let _ = std::fs::remove_file(tmp);
    }
}
