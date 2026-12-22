//! `circolate bpm` — report the tempo found in a plain audio file.

use anyhow::{bail, Result};
use std::path::{Path, PathBuf};

use crate::formats::audio::analyze::{
    analyze_path, SplitKind, DEFAULT_MAX_BPM, DEFAULT_MIN_BPM,
};

pub fn run(argv: &[String]) -> Result<()> {
    let mut path: Option<PathBuf> = None;
    let mut min_bpm = DEFAULT_MIN_BPM;
    let mut max_bpm = DEFAULT_MAX_BPM;
    let mut json = false;
    let mut it = argv.iter();

    while let Some(a) = it.next() {
        match a.as_str() {
            "-h" | "--help" => {
                println!("usage: circolate bpm <FILE> [--min BPM] [--max BPM] [--json]");
                println!();
                println!("Finds the beat grid directly from MP3/OGG/WAV/FLAC audio.");
                println!("The default search range is 60-200 BPM (quarter-note beats).");
                return Ok(());
            }
            "--min" => {
                min_bpm = it
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("--min needs a BPM value"))?
                    .parse()?;
            }
            "--max" => {
                max_bpm = it
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("--max needs a BPM value"))?
                    .parse()?;
            }
            "--json" => json = true,
            other if other.starts_with('-') && other.len() > 1 => {
                bail!("unknown flag: {other}");
            }
            other if path.is_none() => path = Some(PathBuf::from(other)),
            other => bail!("unexpected argument: {other}"),
        }
    }

    let Some(path) = path else {
        bail!("usage: circolate bpm <FILE> [--min BPM] [--max BPM] [--json]");
    };
    if !(min_bpm > 0.0 && max_bpm > min_bpm) {
        bail!("expected 0 < --min < --max");
    }

    let analysis = analyze_path(Path::new(&path), min_bpm, max_bpm)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&analysis)?);
        return Ok(());
    }

    println!(
        "{}: {:.2}s, {:.1} beats",
        path.display(),
        analysis.duration_s,
        analysis.total_beats
    );
    for split in &analysis.splits {
        let kind = match split.kind {
            SplitKind::Start => "start".to_string(),
            SplitKind::Reset => "reset".to_string(),
            SplitKind::Loop => "loop".to_string(),
        };
        println!(
            "  {:>7.2}s  {:<5}  {:>7.2} BPM",
            split.time_s, kind, split.bpm
        );
    }
    println!(
        "  export a blank tempo map with: circolate export {}",
        path.display()
    );
    Ok(())
}
