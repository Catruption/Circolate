//! Non-TUI paths: `--render` and `--verify-cache`.
//!
//! Neither touches cpal or the terminal; both call `player::load_project`
//! and `player::render_offline` directly.

use anyhow::{anyhow, bail, Result};
use std::path::Path;

use crate::player;

use super::cli::Args;
use super::resolve::resolve_source;

pub fn verify_cache(args: &Args) -> Result<()> {
    let song = args
    .song
    .as_ref()
    .ok_or_else(|| anyhow!("--verify-cache needs a song file"))?;
    let rate = args.rate;
    let (path, _guard) = resolve_source(song, args)?;
    let (p1, c1) = player::load_project(&path, rate, true, false)?;
    let (a_l, a_r, c1) = player::render_offline(&p1, c1, 0, true, None);
    println!("  with cache:    {}", c1.describe());
    let (p2, c2) = player::load_project(&path, rate, false, false)?;
    let (b_l, b_r, c2) = player::render_offline(&p2, c2, 0, true, None);
    println!("  without cache: {}", c2.describe());
    let diffs = |a: &[f32], b: &[f32]| {
        a.iter()
        .zip(b)
        .filter(|(x, y)| x.to_bits() != y.to_bits())
        .count()
    };
    let n = diffs(&a_l, &b_l) + diffs(&a_r, &b_r);
    if a_l.len() == b_l.len() && n == 0 {
        println!("cache check OK: {} frames identical", a_l.len());
        Ok(())
    } else {
        bail!(
            "cache check FAILED: {} differing samples (lengths {} vs {})",
              n,
              a_l.len(),
              b_l.len()
        )
    }
}

pub fn render(args: &Args) -> Result<()> {
    let out = args
    .render
    .as_ref()
    .expect("mod.rs only calls offline::render when args.render is Some");
    let song = args
    .song
    .as_ref()
    .ok_or_else(|| anyhow!("--render needs a song file"))?;
    let (path, _guard) = resolve_source(song, args)?;
    render_resolved(
        song,
        &path,
        out,
        args.rate,
        args.start,
        !args.no_cache,
        args.no_master_fx,
        args.sf2_override.as_deref(),
    )
}

/// Render an already-resolved halotext to WAV.
///
/// `label` is the path shown in logs (the original source, not a temporary
/// conversion bundle).  `export --render` calls this with a bundle written
/// from its own conversion result, so both entry points render identical
/// project state with no live TUI mixer leaking in.
#[allow(clippy::too_many_arguments)]
pub fn render_resolved(
    label: &Path,
    path: &Path,
    out: &Path,
    rate: u32,
    start: f64,
    use_cache: bool,
    no_master_fx: bool,
    sf2_override: Option<&Path>,
) -> Result<()> {
    crate::log_event!(
        "player.render.started",
        path: label.display(),
        rate: rate,
        start: start,
    );
    let (project, cache) = player::load_project(path, rate, use_cache, false)?;
    let t0 = std::time::Instant::now();
    let start_frame = (start * rate as f64) as i64;
    let (l, r, cache) = player::render_offline(
        &project,
        cache,
        start_frame,
        no_master_fx,
        sf2_override,
    );
    if std::env::var_os("CIRCOLATE_PERF").is_some() {
        eprintln!("perf: {:?}", crate::player::engine::perf::perf_snapshot());
    }
    let (clipped, peak) = player::write_render(out, &l, &r, rate)?;
    let audio_secs = l.len() as f64 / rate as f64;
    let elapsed = t0.elapsed().as_secs_f64();
    let rtf = if elapsed > 0.0 { audio_secs / elapsed } else { 0.0 };
    crate::log_event!(
        "player.render.done",
        path: out.display(),
        frames: l.len(),
        secs: format!("{audio_secs:.2}"),
        elapsed: format!("{elapsed:.1}"),
        rtf: format!("{rtf:.2}"),
        peak: format!("{peak:.3}"),
        clipped: clipped,
        cache: cache.describe(),
    );
    Ok(())
}
