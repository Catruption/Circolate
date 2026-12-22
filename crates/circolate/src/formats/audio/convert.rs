//! Convert plain audio into a Halotext bundle with a detected tempo map.

use anyhow::Result;
use std::path::Path;

use crate::conversion::{ConvertOptions, Converted, SampleOut, fmt, note_name};
use crate::formats::halotext::spec;

use super::analyze::{
    analyze_decoded, BpmAnalysis, SplitKind, DEFAULT_MAX_BPM, DEFAULT_MIN_BPM,
};
use super::decode::decode_file;

pub fn convert_audio(src: &Path, opts: &ConvertOptions) -> Result<Converted> {
    let decoded = decode_file(src)?;
    let analysis = analyze_decoded(&decoded, DEFAULT_MIN_BPM, DEFAULT_MAX_BPM);

    let subs = opts.subdivisions.max(1);
    let total_measures = (analysis.total_beats / 4.0).ceil().max(1.0) as usize;
    let with_audio = !opts.audio_bpm_only;
    let with_click = opts.audio_metronome;

    let mut shims_by_measure: Vec<Vec<String>> = vec![Vec::new(); total_measures];
    let mut lyrics_by_measure: Vec<Vec<String>> = vec![Vec::new(); total_measures];
    let mut clicks_by_measure: Vec<Vec<String>> = vec![Vec::new(); total_measures];

    for &(beat, bpm) in &analysis.beat_bpm {
        let (measure, pos) = beat_position(beat, subs);
        if measure < total_measures {
            shims_by_measure[measure].push(spec::tempo_shim(&pos, &fmt(bpm, 2)));
            if with_click {
                clicks_by_measure[measure].push(spec::note(
                    &pos,
                    &note_name(60),
                    "0.25",
                    "80",
                    "",
                ));
            }
        }
    }

    for split in &analysis.splits {
        let beat = beat_at_time(&analysis, split.time_s);
        let (measure, pos) = beat_position(beat, subs);
        if measure >= total_measures {
            continue;
        }
        let label = match split.kind {
            SplitKind::Start => "tempo start",
            SplitKind::Reset => "tempo reset",
            SplitKind::Loop => "loop restart",
        };
        lyrics_by_measure[measure].push(format!(
            "<{},♫\"{}: {} BPM\">",
            pos,
            label,
            fmt(split.bpm, 1)
        ));
    }

    let mut samples = Vec::new();
    let mut parts: Vec<(String, String, Vec<String>)> = Vec::new();

    if with_audio {
        samples.push(SampleOut {
            rel_path: "samples/song.wav".into(),
            wav: decoded.wav,
        });
        let mut body = Vec::with_capacity(total_measures);
        for m in 0..total_measures {
            if m == 0 {
                body.push(spec::note(
                    "§1/1",
                    &note_name(60),
                    &fmt(analysis.total_beats, 2),
                    "100",
                    "",
                ));
            } else {
                body.push(String::new());
            }
        }
        parts.push((
            "Audio".into(),
            spec::source_arg("samples/song.wav", None),
            body,
        ));
    }

    if with_click {
        samples.push(SampleOut {
            rel_path: "samples/click.wav".into(),
            wav: click_wav(decoded.rate),
        });
        let click_body = clicks_by_measure
            .into_iter()
            .map(|events| events.join(","))
            .collect();
        parts.push((
            "Click".into(),
            spec::source_arg("samples/click.wav", None),
            click_body,
        ));
    }

    let halotext = write_halotext(
        &analysis,
        subs,
        total_measures,
        &shims_by_measure,
        &lyrics_by_measure,
        &parts,
    );

    let samples_json = serde_json::json!({
        "format": "halotext-sample-library",
        "version": 2,
        "samples": samples
            .iter()
            .enumerate()
            .map(|(i, s)| serde_json::json!({
                "id": i + 1,
                "file": s.rel_path,
            }))
            .collect::<Vec<_>>(),
        "instruments": [],
    })
    .to_string();

    crate::log_event!(
        "audio.convert.written",
        source: src.display().to_string(),
        measures: total_measures.to_string(),
        splits: analysis.splits.len().to_string()
    );

    Ok(Converted {
        halotext,
        samples,
        samples_json,
        aux: Vec::new(),
    })
}

fn beat_position(beat: f64, subs: u32) -> (usize, String) {
    let row = (beat * subs as f64).round().max(0.0) as usize;
    let rows_per_measure = 4 * subs as usize;
    let measure = row / rows_per_measure;
    let local = row % rows_per_measure;
    let beat_in_measure = local / subs as usize + 1;
    let sub = local % subs as usize + 1;
    (measure, format!("§{}/{}", beat_in_measure, sub))
}

fn beat_at_time(analysis: &BpmAnalysis, time_s: f64) -> f64 {
    let mut beats = 0.0f64;
    for pair in analysis.points.windows(2) {
        if pair[1].time_s <= time_s {
            beats += (pair[0].bpm + pair[1].bpm) * 0.5 * (pair[1].time_s - pair[0].time_s) / 60.0;
            continue;
        }
        if pair[0].time_s >= time_s {
            break;
        }
        let frac = (time_s - pair[0].time_s) / (pair[1].time_s - pair[0].time_s);
        let bpm = pair[0].bpm + (pair[1].bpm - pair[0].bpm) * frac;
        beats += (pair[0].bpm + bpm) * 0.5 * (time_s - pair[0].time_s) / 60.0;
        break;
    }
    beats
}

fn click_wav(rate: u32) -> Vec<u8> {
    let rate = rate.clamp(8_000, 96_000);
    let frames = (rate as f64 * 0.05) as usize;
    let mut pcm = Vec::with_capacity(frames);
    for i in 0..frames {
        let t = i as f64 / rate as f64;
        let env = (-t * 90.0).exp();
        let v = (2.0 * std::f64::consts::PI * 1_200.0 * t).sin() * env * 0.6;
        pcm.push((v * 32767.0) as i16);
    }

    let data_len = pcm.len() * 2;
    let mut body = Vec::with_capacity(44 + data_len);
    body.extend_from_slice(b"WAVE");
    body.extend_from_slice(b"fmt ");
    body.extend_from_slice(&16u32.to_le_bytes());
    body.extend_from_slice(&1u16.to_le_bytes());
    body.extend_from_slice(&1u16.to_le_bytes());
    body.extend_from_slice(&rate.to_le_bytes());
    body.extend_from_slice(&(rate * 2).to_le_bytes());
    body.extend_from_slice(&2u16.to_le_bytes());
    body.extend_from_slice(&16u16.to_le_bytes());
    body.extend_from_slice(b"data");
    body.extend_from_slice(&(data_len as u32).to_le_bytes());
    for s in pcm {
        body.extend_from_slice(&s.to_le_bytes());
    }

    let mut out = Vec::with_capacity(8 + body.len());
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&body);
    out
}

#[allow(clippy::too_many_arguments)]
fn write_halotext(
    analysis: &BpmAnalysis,
    subs: u32,
    measures: usize,
    shims: &[Vec<String>],
    lyrics: &[Vec<String>],
    parts: &[(String, String, Vec<String>)],
) -> String {
    let mut out = String::new();

    out.push_str("Config\n{\n");
    out.push_str("    HalotextVersion: 1.12;\n");
    out.push_str(&format!(
        "    BeatsPerMinute: {};\n",
        crate::conversion::fmt(analysis.initial_bpm, 2)
    ));
    out.push_str("    TimeSignature: 4/4;\n");
    out.push_str(&format!("    Subdivisions: {};\n", subs));
    out.push_str("    SongVolume: 100%;\n");
    out.push_str("    PanningLaw: equal_power;\n");
    out.push_str("}\n\n");

    out.push_str("// Tempo detected from audio by Circolate.\n");
    out.push_str(&format!(
        "// {:.2} beats, {:.2}s, {} split(s).\n\n",
        analysis.total_beats,
        analysis.duration_s,
        analysis.splits.len()
    ));

    out.push_str("Lyrics [\n");
    for m in 0..measures {
        if lyrics[m].is_empty() {
            out.push_str("    ;\n");
        } else {
            out.push_str("    ");
            out.push_str(&lyrics[m].join(","));
            out.push_str(",\n");
        }
    }
    out.push_str("]\n\n");

    out.push_str("BlockList()\n{\n");
    for m in 0..measures {
        let mut items: Vec<String> = Vec::new();
        if m == 0 {
            for (name, _, _) in parts {
                items.push(spec::call(name, "1"));
            }
        }
        items.extend(shims[m].iter().cloned());
        if items.is_empty() {
            out.push_str("    ;\n");
        } else {
            out.push_str("    ");
            out.push_str(&items.join(" "));
            out.push('\n');
        }
    }
    out.push_str("}\n\n");

    out.push_str("BlockArray()\n{\n");
    for (_name, source, body) in parts {
        out.push_str(&format!(
            "    {}{}(<{}, {}>)[\n",
            spec::FIELD_SOURCE,
            _name,
            spec::section_frame(4, subs),
            source
        ));
        for (i, events) in body.iter().enumerate() {
            if i > 0 {
                out.push_str("    ]\n    |4/4[\n");
            }
            if !events.is_empty() {
                out.push_str("        ");
                out.push_str(events);
                out.push('\n');
            }
        }
        out.push_str("    ]\n    ;\n\n");
    }
    out.push_str("}\n");

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn beat_position_maps_rows_to_measures() {
        assert_eq!(beat_position(0.0, 4), (0, "§1/1".into()));
        assert_eq!(beat_position(3.0, 4), (0, "§4/1".into()));
        assert_eq!(beat_position(4.0, 4), (1, "§1/1".into()));
    }

    #[test]
    fn click_wav_is_readable() {
        let wav = click_wav(44_100);
        let mut rdr = hound::WavReader::new(std::io::Cursor::new(wav)).unwrap();
        assert_eq!(rdr.spec().sample_rate, 44_100);
        assert!(rdr.samples::<i16>().count() > 100);
    }
}
