//! Decode a plain audio file through Symphonia.
//!
//! The FLP converter already uses Symphonia for compressed samples; this
//! module exposes the same capability to the audio source format, plus a
//! mono f32 view for tempo analysis.

use anyhow::{Context, Result};
use std::io::Cursor;
use std::path::Path;

use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

pub struct DecodedAudioFile {
    /// 16-bit PCM WAV bytes, suitable for `samples.json`.
    pub wav: Vec<u8>,
    /// Mono float samples used by the tempo analyser.
    pub mono: Vec<f32>,
    pub rate: u32,
    pub channels: u16,
    pub duration_s: f64,
}

pub fn decode_file(path: &Path) -> Result<DecodedAudioFile> {
    let raw = std::fs::read(path)
        .with_context(|| format!("reading {}", path.display()))?;

    let mss = MediaSourceStream::new(Box::new(Cursor::new(raw)), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|s| s.to_str()) {
        hint.with_extension(ext);
    }

    let probed = symphonia::default::get_probe()
        .format(
            &hint,
            mss,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .with_context(|| format!("probing {}", path.display()))?;
    let mut format = probed.format;

    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .ok_or_else(|| anyhow::anyhow!("no audio track in {}", path.display()))?
        .clone();
    let track_id = track.id;

    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .with_context(|| format!("creating decoder for {}", path.display()))?;

    let mut interleaved: Vec<i16> = Vec::new();
    let mut sample_buffer: Option<SampleBuffer<i16>> = None;
    let mut rate = track.codec_params.sample_rate.unwrap_or(44_100);
    let mut channels = track
        .codec_params
        .channels
        .map(|c| c.count())
        .unwrap_or(2)
        .max(1) as u16;

    loop {
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(symphonia::core::errors::Error::IoError(ref e))
                if e.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(e) => {
                return Err(e).with_context(|| format!("reading {}", path.display()))
            }
        };
        if packet.track_id() != track_id {
            continue;
        }
        match decoder.decode(&packet) {
            Ok(decoded) => {
                let spec = *decoded.spec();
                rate = spec.rate;
                channels = spec.channels.count().max(1) as u16;
                let capacity = decoded.capacity() as u64;
                if sample_buffer
                    .as_ref()
                    .is_some_and(|b| (b.capacity() as u64) < capacity)
                {
                    sample_buffer = None;
                }
                let buf = sample_buffer.get_or_insert_with(|| SampleBuffer::<i16>::new(capacity, spec));
                buf.copy_interleaved_ref(decoded);
                interleaved.extend_from_slice(buf.samples());
            }
            Err(symphonia::core::errors::Error::DecodeError(_)) => continue,
            Err(e) => return Err(e).with_context(|| format!("decoding {}", path.display())),
        }
    }

    if interleaved.is_empty() {
        anyhow::bail!("no decodable audio in {}", path.display());
    }

    let ch = channels as usize;
    let frames = interleaved.len() / ch;
    let mut mono = Vec::with_capacity(frames);
    for frame in interleaved.chunks_exact(ch) {
        let sum: f32 = frame.iter().map(|s| *s as f32 / 32768.0).sum();
        mono.push(sum / ch as f32);
    }

    let wav = encode_wav_i16(&interleaved, rate, channels);
    let duration_s = frames as f64 / rate as f64;

    crate::log_event!(
        "audio.decode.done",
        path: path.display().to_string(),
        rate: rate.to_string(),
        channels: channels.to_string(),
        seconds: format!("{duration_s:.3}")
    );

    Ok(DecodedAudioFile {
        wav,
        mono,
        rate,
        channels,
        duration_s,
    })
}

fn encode_wav_i16(samples: &[i16], rate: u32, channels: u16) -> Vec<u8> {
    let data_len = samples.len() * 2;
    let mut body: Vec<u8> = Vec::with_capacity(44 + data_len);
    body.extend_from_slice(b"WAVE");
    body.extend_from_slice(b"fmt ");
    body.extend_from_slice(&16u32.to_le_bytes());
    body.extend_from_slice(&1u16.to_le_bytes()); // PCM
    body.extend_from_slice(&channels.to_le_bytes());
    body.extend_from_slice(&rate.to_le_bytes());
    body.extend_from_slice(&(rate * 2 * channels as u32).to_le_bytes());
    body.extend_from_slice(&(2 * channels).to_le_bytes());
    body.extend_from_slice(&16u16.to_le_bytes());
    body.extend_from_slice(b"data");
    body.extend_from_slice(&(data_len as u32).to_le_bytes());
    for s in samples {
        body.extend_from_slice(&s.to_le_bytes());
    }

    let mut file: Vec<u8> = Vec::with_capacity(8 + body.len());
    file.extend_from_slice(b"RIFF");
    file.extend_from_slice(&(body.len() as u32).to_le_bytes());
    file.extend_from_slice(&body);
    file
}
