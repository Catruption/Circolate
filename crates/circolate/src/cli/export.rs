//! `halotext-player export` — convert a source file to halotext.
//!
//! Three output shapes:
//!   * directory (default) — a .halo.txt file plus manifest and assets
//!   * archive (--archive) — a single .halo.zip file
//!   * audio (--render[=PATH]) — an offline FLAC/WAV render instead of a bundle
//!
//! All three share the same `convert_file` pipeline; only the write-back
//! step differs.  Rendering reuses `cli::play::offline::render_resolved`, so
//! `export --render` and `play --render` produce the same audio.

use anyhow::{anyhow, bail, Context, Result};
use std::path::{Path, PathBuf};

use crate::archive;
use crate::pipe::{ ConvertOptions, PitchMode};
use crate::paths; // Added import

pub fn run(argv: &[String]) -> Result<()> {
    let mut src: Option<PathBuf> = None;
    let mut out_dir: Option<PathBuf> = None;
    let mut archive_mode = false;
    // `None` = no render; `Some(None)` = render to the default path;
    // `Some(Some(path))` = render to an explicit path.
    let mut render: Option<Option<PathBuf>> = None;
    let mut include_plugins: Option<String> = None;
    let mut with_audio = false;
    let mut metronome = false;
    let mut opts = ConvertOptions::default();

    let mut it = argv.iter().peekable();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-h" | "--help" => {
                println!("usage: circolate export <FILE> [OPTIONS]");
                println!();
                println!("  -o, --out DIR          output directory");
                println!("  -a, --archive          write a single .halo.zip");
                println!("  --render[=PATH]        render audio (.flac or .wav by extension)");
                println!("                         default: <out dir>/<stem>.flac");
                println!("  --include-plugins[=M]  bundle plugins (none|free|all; default free)");
                println!("  --pitch names|hz       note-name or Hz pitch spelling");
                println!("  --subdivisions N       pattern subdivision resolution");
                println!("  --samples-dir DIR      extra sample directory");
                println!("  --sf2 PATH             force a SoundFont");
                println!("  --skip-native          skip native effect shims");
                println!("  --with-audio           embed audio in MP3/WAV/FLAC/OGG exports");
                println!("                         (plain audio exports are blank tempo maps by default)");
                println!("  --metronome            add a click track on the detected beat grid");
                println!("  --no-message           omit the generated header comment");
                return Ok(());
            }
            "-o" | "--out" => {
                out_dir = Some(PathBuf::from(
                    it.next().ok_or_else(|| anyhow!("{a} needs a path"))?,
                ));
            }
            "--pitch" => {
                let v = it
                .next()
                .ok_or_else(|| anyhow!("--pitch needs a value"))?;
                opts.pitch_mode = match v.as_str() {
                    "names" => PitchMode::Names,
                    "hz" => PitchMode::Hz,
                    other => bail!("unknown pitch mode: {other}"),
                };
            }
            "--subdivisions" => {
                opts.subdivisions = it
                .next()
                .ok_or_else(|| anyhow!("--subdivisions needs a value"))?
                .parse()?;
            }
            "--samples-dir" => {
                opts.samples_dir = Some(PathBuf::from(
                    it.next().ok_or_else(|| anyhow!("--samples-dir needs a path"))?,
                ));
            }
            "--sf2" => {
                opts.sf2_path = Some(PathBuf::from(
                    it.next().ok_or_else(|| anyhow!("--sf2 needs a path"))?,
                ));
            }
            "--skip-native" => opts.skip_native = true,
            "--with-audio" => with_audio = true,
            "--metronome" => metronome = true,
            "--no-message" => opts.with_message = false,
            "--archive" | "-a" => archive_mode = true,
            "--render" => {
                // A following non-flag token is the output path; with no
                // path we default to <out dir>/<stem>.flac.
                if it.peek().is_some_and(|next| !next.starts_with('-')) {
                    render = Some(Some(PathBuf::from(it.next().unwrap())));
                } else {
                    render = Some(None);
                }
            }
            other if other.starts_with("--render=") => {
                render = Some(Some(
                    other.trim_start_matches("--render=").to_string().into(),
                ));
            }
            "--include-plugins" => include_plugins = Some("free".into()),
            other if other.starts_with("--include-plugins=") => {
                include_plugins = Some(
                    other.trim_start_matches("--include-plugins=").to_string(),
                );
            }
            other if other.starts_with('-') && other.len() > 1 => {
                bail!("unknown flag: {other}");
            }
            other if src.is_none() => src = Some(PathBuf::from(other)),
            other => bail!("unexpected argument: {other}"),
        }
    }

    let src = src.ok_or_else(|| {
        anyhow!(
            "usage: halotext-player export <file> [-o DIR] [--archive] \
[--render[=FILE]] [--include-plugins[=free|all]] [--pitch names|hz]"
        )
    })?;

    if archive_mode && render.is_some() {
        bail!("--archive and --render are mutually exclusive");
    }

    // A bundle export from plain audio is a blank tempo map by default;
    // `--with-audio` embeds the source.  A render already produces audio,
    // so it must carry the source sample (plus any metronome) rather than
    // rendering an empty tempo map.
    opts.audio_bpm_only = !with_audio && render.is_none();
    opts.audio_metronome = metronome;

    let stem = crate::pipe::output_stem(&src);
    let render_out = render.map(|explicit| {
        explicit.unwrap_or_else(|| {
            let dir = match out_dir.as_deref() {
                Some(p) if !p.as_os_str().is_empty() && !archive::is_archive_path(p) => {
                    p.to_path_buf()
                }
                _ => paths::export_dir(),
            };
            dir.join(format!("{stem}.flac"))
        })
    });

    // A halotext is already a converted project — `convert_file` only knows
    // the authoring formats (FLP/MIDI/…) and rejects `.halo.zip`.  Rendering
    // one can go straight to the offline renderer, exactly like `play`.
    let conv = if render_out.is_some() && is_halotext_source(&src) {
        None
    } else {
        Some(crate::pipe::convert_file(&src, &opts)?)
    };

    if let Some(out) = &render_out {
        match &conv {
            Some(conv) => render_audio(&src, conv, &stem, out, &opts)?,
            None => render_halotext(&src, out, &opts)?,
        }
    } else if archive_mode {
        write_archive_output(
            &src,
            conv.as_ref().expect("conversion required for bundle output"),
            &stem,
            out_dir.as_deref(),
            include_plugins.as_deref(),
        )?;
    } else {
        write_directory_output(
            &src,
            conv.as_ref().expect("conversion required for bundle output"),
            &stem,
            out_dir.as_deref(),
        )?;
    }

    if let Some(conv) = conv {
        print_footer(&conv.halotext);
    }
    Ok(())
}

// ── audio output ────────────────────────────────────────────────────

/// Halotext sources need no conversion before rendering.
fn is_halotext_source(src: &Path) -> bool {
    archive::is_archive_path(src)
        || matches!(
            crate::formats::common::source::SourceKind::from_path(src),
            Ok(crate::formats::common::source::SourceKind::Halotext)
        )
}

/// Render an existing halotext/archive directly.  `resolve_source` already
/// handles both spellings, so this matches `play --render` on the same file.
fn render_halotext(src: &Path, out: &Path, opts: &ConvertOptions) -> Result<()> {
    const RATE: u32 = 44100;
    crate::cli::play::offline::render_resolved(
        src,
        src,
        out,
        RATE,
        0.0,
        true,
        false,
        opts.sf2_path.as_deref(),
    )
}

/// Render the converted bundle through the same offline path as
/// `play --render`, so no live TUI mixer state can leak into the export.
fn render_audio(
    src: &Path,
    conv: &crate::pipe::Converted,
    stem: &str,
    out: &Path,
    opts: &ConvertOptions,
) -> Result<()> {
    const RATE: u32 = 44100;
    let bundle = crate::cli::play::resolve::TempBundle::new("export-render")?;
    let halotext = bundle.write(conv, stem)?;
    crate::cli::play::offline::render_resolved(
        src,
        &halotext,
        out,
        RATE,
        0.0,
        true,
        false,
        opts.sf2_path.as_deref(),
    )
}

// ── directory output ───────────────────────────────────────────────────

fn write_directory_output(
    src: &Path,
    conv: &crate::pipe::Converted,
    stem: &str,
    out_dir: Option<&Path>,
) -> Result<()> {
    let out = out_dir.map(Path::to_path_buf).unwrap_or_else(|| paths::export_dir().join(stem));
    std::fs::create_dir_all(&out).with_context(|| format!("creating {}", out.display()))?;
    let main_filename = format!("{}{}", stem, crate::formats::halotext::spec::SOURCE_EXT);
    let cover = find_cover_for_source(src);
    let cover_arg = cover.as_ref().map(|(n, b)| (n.as_str(), b.as_slice()));
    archive::write_bundle_directory(
        &out, conv, &main_filename,
        src.file_stem().and_then(|s| s.to_str()).unwrap_or(stem),
        44100, cover_arg,
    )?;
    println!("wrote {}", out.join(main_filename).display());
    Ok(())
}

// ── archive output ─────────────────────────────────────────────────────

fn write_archive_output(
    src: &Path,
    conv: &crate::pipe::Converted,
    stem: &str,
    out_dir: Option<&Path>,
    include_plugins: Option<&str>,
) -> Result<()> {
    let out_path = match out_dir {
        Some(p) => {
            if archive::is_archive_path(p) {
                p.to_path_buf()
            } else {
                std::fs::create_dir_all(p)
                .with_context(|| format!("creating {}", p.display()))?;
                p.join(format!("{}.{}", stem, archive::EXTENSION))
            }
        }
        None => {
            // FIX: Point to the standard user halotexts directory.
            let dir = paths::export_dir();
            std::fs::create_dir_all(&dir)
            .with_context(|| format!("creating {}", dir.display()))?;
            dir.join(format!("{}.{}", stem, archive::EXTENSION))
        }
    };

    let title = src.file_stem().and_then(|s| s.to_str()).unwrap_or(stem);

    let cover = find_cover_for_source(src);
    let cover_arg = cover.as_ref().map(|(n, b)| (n.as_str(), b.as_slice()));

    let include = match include_plugins {
        None | Some("none") => archive::IncludePlugins::None,
        Some("free") => archive::IncludePlugins::Free,
        Some("all") => archive::IncludePlugins::All,
        Some(other) => bail!("unknown --include-plugins value: {other}"),
    };

    let opts = archive::WriteOptions { include_plugins: include };

    let main_filename = format!("{}{}", stem, crate::formats::halotext::spec::SOURCE_EXT);
    let manifest = archive::write_archive(
        &out_path,
        conv,
        &main_filename,
        title,
        44100,
        cover_arg,
        opts,
    )?;

    let plugin_entries = manifest
    .entries
    .iter()
    .filter(|e| matches!(e.kind, archive::EntryKind::Plugin { .. }))
    .count();

    if plugin_entries > 0 {
        println!(
            "wrote {} ({} entries, {} format, {} plugin files embedded)",
                 out_path.display(),
                 manifest.entries.len(),
                 manifest.sample_format,
                 plugin_entries,
        );
    } else {
        println!(
            "wrote {} ({} entries, {} format)",
                 out_path.display(),
                 manifest.entries.len(),
                 manifest.sample_format,
        );
    }
    Ok(())
}

// ── cover lookup ───────────────────────────────────────────────────────

fn find_cover_for_source(src: &Path) -> Option<(String, Vec<u8>)> {
    let parent = src.parent()?;

    for name in [
        "cover.jpg",
        "cover.jpeg",
        "cover.png",
        "cover.webp",
        "cover.gif",
    ] {
        let candidate = parent.join(name);
        if candidate.is_file() {
            if let Ok(bytes) = std::fs::read(&candidate) {
                return Some((name.to_string(), bytes));
            }
        }
    }

    let rd = std::fs::read_dir(parent).ok()?;
    let mut matches: Vec<PathBuf> = rd
    .flatten()
    .map(|e| e.path())
    .filter(|p| p.is_file())
    .filter(|p| {
        p.file_stem()
        .and_then(|s| s.to_str())
        .map_or(false, |s| s.eq_ignore_ascii_case("cover"))
    })
    .collect();
    matches.sort();
    for path in matches {
        let name = path.file_name().and_then(|s| s.to_str())?.to_string();
        if let Ok(bytes) = std::fs::read(&path) {
            return Some((name, bytes));
        }
    }
    None
}

// ── footer printing ────────────────────────────────────────────────────

fn print_footer(halotext: &str) {
    let mut in_footer = false;
    for line in halotext.lines() {
        if line.starts_with("// ------") {
            in_footer = true;
        } else if in_footer && line.starts_with("//") {
            println!("  {}", line);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halotext_sources_skip_conversion_for_render() {
        assert!(is_halotext_source(Path::new("song.halo.zip")));
        assert!(is_halotext_source(Path::new("song.hlz")));
        assert!(is_halotext_source(Path::new("song.halo.txt")));
        assert!(is_halotext_source(Path::new("song.halotext")));
        assert!(!is_halotext_source(Path::new("song.flp")));
        assert!(!is_halotext_source(Path::new("song.mid")));
    }
}
