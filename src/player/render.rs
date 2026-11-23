//! Offline WAV/FLAC rendering.
//!
//! The output format is chosen by file extension: `.flac` uses the pure-Rust
//! encoder, everything else stays 16-bit PCM WAV for the existing cache
//! verification path.

use anyhow::{anyhow, Context, Result};
use std::path::Path;
use std::sync::Arc;

use super::engine::Engine;
use super::project::{Cache, Loader, Project};
use super::runtime::{find_share_dir, install_all, InstallOptions};
use crate::mixer::state::MixerState;

const BLOCK: usize = 4096;

const DEFAULT_VST_FALLBACK_GAIN: f32 = 1.0;

fn vst_fallback_gain() -> f32 {
    std::env::var("VST_FALLBACK_GAIN")
    .ok()
    .and_then(|s| s.parse::<f32>().ok())
    .filter(|g| *g > 0.0 && g.is_finite())
    .unwrap_or(DEFAULT_VST_FALLBACK_GAIN)
}

pub(crate) fn render_offline(
    project: &Arc<Project>,
    cache: Cache,
    start: i64,
    no_master_fx: bool,
    sf2_override: Option<&Path>,
) -> (Vec<f32>, Vec<f32>, Cache) {
    let lookahead = project.sample_rate as i64;
    let start = start.clamp(0, project.total_samples);

    let mut loader = Loader::new(Arc::clone(project), cache);
    // A render depends on the project, not on whatever faders the TUI
    // happened to leave in the global mixer state.
    let mut engine = Engine::new(project, Arc::new(MixerState::default()));

    let fb = vst_fallback_gain();
    let share_dir = find_share_dir();
    let report = install_all(
        &mut engine,
        project,
        &InstallOptions {
            no_master_fx,
            sf2_override,
            fallback_gain: fb,
            share_dir: share_dir.as_deref(),
        },
    );
    crate::log_event!(
        "player.render.vst_hosts_installed",
        count: report.vst.loaded,
    );
    if (fb - 1.0).abs() > 1e-4 {
        crate::log_event!("player.render.vst_fallback_gain", gain: fb);
    }

    let first = loader.seek(start, start + lookahead);
    engine.apply_seek(start, first.samples);
    engine.ingest_vst(first.vsts);
    engine.ingest_chip(first.chips);

    let total = (project.total_samples - start) as usize;
    let mut l = vec![0f32; total];
    let mut r = vec![0f32; total];
    let mut i = 0;
    while i < total {
        let n = (total - i).min(BLOCK);
        let batch = loader.load_due(engine.pos + lookahead);
        engine.ingest(batch.samples);
        engine.ingest_vst(batch.vsts);
        engine.ingest_chip(batch.chips);
        engine.render(&mut l[i..i + n], &mut r[i..i + n], 1, project.stereo_width);
        i += n;
    }
    let cache = Arc::try_unwrap(loader.cache)
    .ok()
    .expect("offline render should own the cache exclusively")
    .into_inner()
    .ok()
    .expect("cache mutex poisoned");
    (l, r, cache)
}

/// Write a 16-bit stereo render, choosing the encoder from the extension.
///
/// `.flac` produces a lossless FLAC stream; every other extension stays WAV
/// (including the default path used by `play --render`).
pub(crate) fn write_render(path: &Path, l: &[f32], r: &[f32], sr: u32) -> Result<(usize, f32)> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
            .with_context(|| format!("creating render output directory {}", parent.display()))?;
        }
    }
    if path.extension().and_then(|s| s.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("flac"))
    {
        write_flac(path, l, r, sr)
    } else {
        write_wav(path, l, r, sr)
    }
}

/// Interleaved 16-bit PCM, with values kept in `i16` range so WAV and FLAC
/// encode exactly the same samples.
fn encode_pcm16(l: &[f32], r: &[f32]) -> (Vec<i32>, usize, f32) {
    let mut pcm = Vec::with_capacity(l.len() * 2);
    let (mut clipped, mut peak) = (0usize, 0f32);
    for i in 0..l.len() {
        for s in [l[i], r[i]] {
            let a = s.abs();
            if a > 1.0 {
                clipped += 1;
            }
            peak = peak.max(a);
            pcm.push((s.clamp(-1.0, 1.0) * 32767.0) as i16 as i32);
        }
    }
    (pcm, clipped, peak)
}

fn log_clipped(clipped: usize, peak: f32) {
    if clipped > 0 {
        crate::log_event!(
            "player.render.wav_clipped",
            clipped: clipped,
            peak: peak,
        );
    }
}

/// Write a 16-bit stereo WAV and return `(clipped_samples, peak)` so the
/// CLI can log a real end-of-render summary instead of only a file path.
pub(crate) fn write_wav(path: &Path, l: &[f32], r: &[f32], sr: u32) -> Result<(usize, f32)> {
    let (pcm, clipped, peak) = encode_pcm16(l, r);
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: sr,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = hound::WavWriter::create(path, spec)?;
    for i in 0..l.len() {
        writer.write_sample(pcm[i * 2] as i16)?;
        writer.write_sample(pcm[i * 2 + 1] as i16)?;
    }
    writer.finalize()?;
    log_clipped(clipped, peak);
    Ok((clipped, peak))
}

fn write_flac(path: &Path, l: &[f32], r: &[f32], sr: u32) -> Result<(usize, f32)> {
    let (pcm, clipped, peak) = encode_pcm16(l, r);
    let mut encoder = rusty_flac::Encoder::new(sr, 2, 16)
        .map_err(|e| anyhow!("initializing FLAC encoder: {e}"))?;
    encoder.set_compression_level(5);
    encoder.push_interleaved(&pcm)
        .map_err(|e| anyhow!("encoding FLAC: {e}"))?;
    let bytes = encoder.finish();
    std::fs::write(path, bytes)
        .with_context(|| format!("writing FLAC {}", path.display()))?;
    log_clipped(clipped, peak);
    Ok((clipped, peak))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn flac_render_is_decodable_flac() {
        let dir = std::env::temp_dir().join(format!("circolate-flac-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("tone.flac");

        let l: Vec<f32> = (0..1024).map(|i| (i as f32 / 1024.0 - 0.5) * 0.5).collect();
        let r: Vec<f32> = l.iter().map(|s| -s).collect();
        let (clipped, peak) = write_render(&path, &l, &r, 44100).unwrap();
        assert_eq!(clipped, 0);
        assert!(peak <= 0.25 + 1e-6);

        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(&bytes[..4], b"fLaC");
        let mut reader = claxon::FlacReader::new(Cursor::new(bytes)).unwrap();
        let info = reader.streaminfo();
        assert_eq!(info.sample_rate, 44100);
        assert_eq!(info.channels, 2);
        assert_eq!(info.bits_per_sample, 16);
        assert_eq!(info.samples, Some(l.len() as u64));

        let samples: Vec<i32> = reader.samples().map(|s| s.unwrap()).collect();
        assert_eq!(samples.len(), 2048);
        let expected = ((l[0].clamp(-1.0, 1.0) * 32767.0) as i16) as i32;
        assert_eq!(samples[0], expected);

        std::fs::remove_dir_all(&dir).unwrap();
    }
}
