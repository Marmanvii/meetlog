//! Microphone capture, mixed to mono and resampled to the 16 kHz the bridge wants.

use anyhow::{anyhow, Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub struct Recording {
    pub samples: Vec<f32>,
    pub rate: u32,
}

/// Keeps the input open and appends mono samples to `sink`.
pub fn open_mic(sink: Arc<Mutex<Vec<f32>>>) -> Result<(cpal::Stream, u32)> {
    let host = cpal::default_host();
    let device = host
        .default_input_device()
        .ok_or_else(|| anyhow!("no input device"))?;
    let supported = device.default_input_config().context("input config")?;
    let rate = supported.sample_rate();
    let config: cpal::StreamConfig = supported.clone().into();
    let channels = config.channels as usize;

    let on_error = |err| eprintln!("audio: {err}");

    let stream = match supported.sample_format() {
        cpal::SampleFormat::F32 => {
            let sink = sink.clone();
            device.build_input_stream(
                config.clone(),
                move |data: &[f32], _: &_| {
                    let mono = to_mono(data, channels);
                    sink.lock().unwrap().extend_from_slice(&mono);
                },
                on_error,
                None,
            )?
        }
        cpal::SampleFormat::I16 => {
            let sink = sink.clone();
            device.build_input_stream(
                config.clone(),
                move |data: &[i16], _: &_| {
                    let floats: Vec<f32> = data.iter().map(|s| *s as f32 / 32768.0).collect();
                    let mono = to_mono(&floats, channels);
                    sink.lock().unwrap().extend_from_slice(&mono);
                },
                on_error,
                None,
            )?
        }
        other => return Err(anyhow!("unsupported sample format {other:?}")),
    };

    Ok((stream, rate))
}

pub fn record(seconds: f32) -> Result<Recording> {
    let sink = Arc::new(Mutex::new(Vec::new()));
    let (stream, rate) = open_mic(sink.clone())?;
    stream.play()?;
    std::thread::sleep(Duration::from_secs_f32(seconds));
    drop(stream);
    let samples = std::mem::take(&mut *sink.lock().unwrap());
    Ok(Recording { samples, rate })
}

fn to_mono(interleaved: &[f32], channels: usize) -> Vec<f32> {
    if channels <= 1 {
        return interleaved.to_vec();
    }
    interleaved
        .chunks(channels)
        .map(|frame| frame.iter().sum::<f32>() / channels as f32)
        .collect()
}

pub fn resample(samples: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || samples.is_empty() {
        return samples.to_vec();
    }
    let ratio = from as f64 / to as f64;
    let out_len = (samples.len() as f64 / ratio).floor() as usize;
    (0..out_len)
        .map(|i| {
            let pos = i as f64 * ratio;
            let idx = pos.floor() as usize;
            let frac = (pos - idx as f64) as f32;
            let a = samples[idx.min(samples.len() - 1)];
            let b = samples[(idx + 1).min(samples.len() - 1)];
            a + (b - a) * frac
        })
        .collect()
}

/// 16 kHz mono WAV, ready for `/v1/audio/transcriptions`.
pub fn wav_16k(recording: &Recording) -> Result<Vec<u8>> {
    let samples = resample(&recording.samples, recording.rate, 16_000);
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 16_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut out = std::io::Cursor::new(Vec::new());
    {
        let mut writer = hound::WavWriter::new(&mut out, spec)?;
        for sample in samples {
            writer.write_sample((sample.clamp(-1.0, 1.0) * 32767.0) as i16)?;
        }
        writer.finalize()?;
    }
    Ok(out.into_inner())
}

/// Two channels at 16 kHz, left padded or trimmed to match.
pub fn stereo_wav(left: &Recording, right: &Recording) -> Result<Vec<u8>> {
    let a = resample(&left.samples, left.rate, 16_000);
    let b = resample(&right.samples, right.rate, 16_000);
    let frames = a.len().max(b.len());
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: 16_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut out = std::io::Cursor::new(Vec::new());
    {
        let mut writer = hound::WavWriter::new(&mut out, spec)?;
        for frame in 0..frames {
            for side in [&a, &b] {
                let sample = side.get(frame).copied().unwrap_or(0.0);
                writer.write_sample((sample.clamp(-1.0, 1.0) * 32767.0) as i16)?;
            }
        }
        writer.finalize()?;
    }
    Ok(out.into_inner())
}
