//! System audio through ScreenCaptureKit, mixed down to mono.

use anyhow::{Context, Result};
use screencapturekit::prelude::*;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const AUDIO_RATE: u32 = 48_000;

pub struct Capture {
    pub samples: Vec<f32>,
    pub rate: u32,
}

type Sink = Arc<Mutex<Vec<f32>>>;

struct Tap {
    sink: Sink,
    rate: u32,
    seen: Arc<Mutex<bool>>,
}

impl SCStreamOutputTrait for Tap {
    fn did_output_sample_buffer(&self, sample: CMSampleBuffer, output_type: SCStreamOutputType) {
        if output_type != SCStreamOutputType::Audio {
            return;
        }
        let Ok(list) = sample.audio_buffer_list() else {
            return;
        };
        if let Ok(mut seen) = self.seen.lock() {
            if !*seen {
                *seen = true;
                eprintln!(
                    "first audio buffer: {} buffers, {} bytes each, {} Hz",
                    list.num_buffers(),
                    list.get(0).map(|b| b.data_byte_size()).unwrap_or(0),
                    self.rate
                );
            }
        }

        let mut channels: Vec<Vec<f32>> = Vec::new();
        for index in 0..list.num_buffers() {
            let Some(buffer) = list.get(index) else {
                continue;
            };
            let samples: Vec<f32> = buffer
                .data()
                .chunks_exact(4)
                .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                .collect();
            let count = buffer.number_channels.max(1) as usize;
            if count == 1 {
                channels.push(samples);
            } else {
                for channel in 0..count {
                    channels.push(samples.iter().skip(channel).step_by(count).copied().collect());
                }
            }
        }
        if channels.is_empty() {
            return;
        }

        let frames = channels.iter().map(Vec::len).min().unwrap_or(0);
        let mut sink = self.sink.lock().unwrap();
        for frame in 0..frames {
            let sum: f32 = channels.iter().map(|c| c[frame]).sum();
            sink.push(sum / channels.len() as f32);
        }
    }
}

/// Starts the tap; the caller stops it when done.
pub fn start(sink: Sink) -> Result<SCStream> {
    let content = SCShareableContent::get().context(
        "screen capture unavailable. Grant Screen Recording to this terminal in System Settings > Privacy & Security.",
    )?;
    let display = content
        .displays()
        .into_iter()
        .next()
        .context("no display found")?;

    let filter = SCContentFilter::create()
        .with_display(&display)
        .with_excluding_windows(&[])
        .build()?;

    let rate = AUDIO_RATE;
    let config = SCStreamConfiguration::new()
        .with_width(2)
        .with_height(2)
        .with_captures_audio(true)
        .with_excludes_current_process_audio(true)
        .with_sample_rate(rate as i32)
        .with_channel_count(2);

    let tap = Tap {
        sink,
        rate,
        seen: Arc::new(Mutex::new(false)),
    };

    let mut stream = SCStream::new(&filter, &config)?;
    stream.add_output_handler(tap, SCStreamOutputType::Audio)?;
    stream.start_capture()?;
    Ok(stream)
}

/// Starts a short capture to learn whether system audio is allowed.
pub fn probe() -> Result<()> {
    let sink: Sink = Arc::new(Mutex::new(Vec::new()));
    let stream = start(sink.clone())?;
    let mut waited = 0;
    let mut heard = false;
    while waited < 3_000 {
        std::thread::sleep(Duration::from_millis(100));
        waited += 100;
        if !sink.lock().unwrap().is_empty() {
            heard = true;
            break;
        }
    }
    stream.stop_capture().ok();
    if heard {
        Ok(())
    } else {
        Err(anyhow::anyhow!("No audio arrived from the system."))
    }
}

pub fn record(seconds: f32) -> Result<Capture> {
    let sink: Sink = Arc::new(Mutex::new(Vec::new()));
    let stream = start(sink.clone())?;
    std::thread::sleep(Duration::from_secs_f32(seconds));
    stream.stop_capture().ok();
    let samples = std::mem::take(&mut *sink.lock().unwrap());
    Ok(Capture { samples, rate: AUDIO_RATE })
}
