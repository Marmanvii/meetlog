//! Long-running capture. Each channel passes through a VAD gate, and every
//! finished utterance is transcribed and reported on the returned channel.

use crate::{audio, bridge, system};
use cpal::traits::StreamTrait;
use anyhow::Result;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const FRAME_MS: u32 = 30;
const HANG_FRAMES: usize = 16;
const PRE_FRAMES: usize = 6;
const MAX_SECS: usize = 30;

pub struct Line {
    pub channel: usize,
    pub at: f64,
    pub text: String,
}

pub struct Segment {
    channel: usize,
    start: f64,
    at: f64,
    samples: Vec<f32>,
    rate: u32,
}

fn offset(anchor: &Option<Instant>, started: &Instant, segment: &Segment) -> f64 {
    match anchor {
        Some(anchor) => {
            let lead = anchor.duration_since(*started).as_secs_f64();
            lead + segment.start
        }
        None => segment.start,
    }
}

pub struct Handle {
    stop: Arc<AtomicBool>,
}

impl Handle {
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

struct Gate {
    vad: webrtc_vad::Vad,
    channel: usize,
    rate: u32,
    pending: Vec<f32>,
    speech: Vec<f32>,
    pre: Vec<f32>,
    speaking: bool,
    voiced: usize,
    quiet: usize,
    start_sample: u64,
    seen: u64,
}

impl Gate {
    fn new(channel: usize, rate: u32) -> Self {
        use webrtc_vad::{SampleRate, Vad, VadMode};
        let sample_rate = match rate {
            8_000 => SampleRate::Rate8kHz,
            16_000 => SampleRate::Rate16kHz,
            32_000 => SampleRate::Rate32kHz,
            _ => SampleRate::Rate48kHz,
        };
        Self {
            vad: Vad::new_with_rate_and_mode(sample_rate, VadMode::Aggressive),
            channel,
            rate,
            pending: Vec::new(),
            speech: Vec::new(),
            pre: Vec::new(),
            speaking: false,
            voiced: 0,
            quiet: 0,
            start_sample: 0,
            seen: 0,
        }
    }

    fn frame_len(&self) -> usize {
        self.rate as usize * FRAME_MS as usize / 1000
    }

    fn push(&mut self, samples: &[f32]) -> Vec<Segment> {
        self.pending.extend_from_slice(samples);
        let frame = self.frame_len();
        let mut done = Vec::new();
        while self.pending.len() >= frame {
            let chunk: Vec<f32> = self.pending.drain(..frame).collect();
            if let Some(segment) = self.frame(&chunk) {
                done.push(segment);
            }
        }
        done
    }

    fn frame(&mut self, chunk: &[f32]) -> Option<Segment> {
        let pcm: Vec<i16> = chunk
            .iter()
            .map(|s| (s.clamp(-1.0, 1.0) * 32767.0) as i16)
            .collect();
        let voice = self.vad.is_voice_segment(&pcm).unwrap_or(false);
        self.seen += chunk.len() as u64;

        if !self.speaking {
            self.pre.extend_from_slice(chunk);
            let keep = PRE_FRAMES * self.frame_len();
            if self.pre.len() > keep {
                let cut = self.pre.len() - keep;
                self.pre.drain(..cut);
            }
            if voice {
                self.speaking = true;
                self.speech = std::mem::take(&mut self.pre);
                self.quiet = 0;
                self.voiced = 1;
                self.start_sample = self.seen.saturating_sub(self.speech.len() as u64);
            }
            return None;
        }

        self.speech.extend_from_slice(chunk);
        if voice {
            self.quiet = 0;
            self.voiced += 1;
        } else {
            self.quiet += 1;
        }

        let too_long = self.speech.len() >= self.rate as usize * MAX_SECS;
        if self.quiet < HANG_FRAMES && !too_long {
            return None;
        }

        let trim = if too_long {
            0
        } else {
            self.quiet * self.frame_len()
        };
        let keep = self.speech.len().saturating_sub(trim);
        self.speech.truncate(keep);
        let samples = std::mem::take(&mut self.speech);
        self.speaking = false;
        self.quiet = 0;
        self.pre.clear();
        if self.voiced < 3 {
            self.voiced = 0;
            return None;
        }
        self.voiced = 0;
        Some(Segment {
            channel: self.channel,
            start: self.start_sample as f64 / self.rate as f64,
            at: 0.0,
            samples,
            rate: self.rate,
        })
    }
}

pub fn start() -> Result<(Handle, Receiver<Line>)> {
    let stop = Arc::new(AtomicBool::new(false));
    let mic_sink: Arc<Mutex<Vec<f32>>> = Arc::new(Mutex::new(Vec::new()));
    let sys_sink: Arc<Mutex<Vec<f32>>> = Arc::new(Mutex::new(Vec::new()));
    let mic_rate = Arc::new(Mutex::new(None::<u32>));

    {
        let sink = mic_sink.clone();
        let stop = stop.clone();
        let rate = mic_rate.clone();
        thread::spawn(move || match audio::open_mic(sink) {
            Ok((stream, captured_rate)) => {
                *rate.lock().unwrap() = Some(captured_rate);
                if stream.play().is_err() {
                    return;
                }
                while !stop.load(Ordering::SeqCst) {
                    thread::sleep(Duration::from_millis(100));
                }
                drop(stream);
            }
            Err(err) => eprintln!("mic: {err:#}"),
        });
    }

    {
        let sink = sys_sink.clone();
        let stop = stop.clone();
        thread::spawn(move || match system::start(sink) {
            Ok(stream) => {
                while !stop.load(Ordering::SeqCst) {
                    thread::sleep(Duration::from_millis(100));
                }
                stream.stop_capture().ok();
            }
            Err(err) => eprintln!("system audio: {err:#}"),
        });
    }

    let (work_tx, work_rx) = mpsc::channel::<Segment>();
    let (line_tx, line_rx) = mpsc::channel::<Line>();

    let started = Instant::now();
    {
        let stop = stop.clone();
        thread::spawn(move || {
            let mut anchors: [Option<Instant>; 2] = [None, None];
            let mut gates: Option<(Gate, Gate)> = None;
            let mut mic_pos = 0usize;
            let mut sys_pos = 0usize;
            while !stop.load(Ordering::SeqCst) {
                if gates.is_none() {
                    if let Some(rate) = *mic_rate.lock().unwrap() {
                        gates = Some((Gate::new(0, rate), Gate::new(1, system::AUDIO_RATE)));
                    }
                }
                if let Some((mine, theirs)) = gates.as_mut() {
                    let mic_chunk = {
                        let mut sink = mic_sink.lock().unwrap();
                        if sink.len() > mic_pos {
                            let chunk = sink[mic_pos..].to_vec();
                            mic_pos = sink.len();
                            chunk
                        } else {
                            Vec::new()
                        }
                    };
                    if !mic_chunk.is_empty() && anchors[0].is_none() {
                        anchors[0] = Some(Instant::now());
                    }
                    for mut segment in mine.push(&mic_chunk) {
                        segment.at = offset(&anchors[0], &started, &segment);
                        let _ = work_tx.send(segment);
                    }
                    let sys_chunk = {
                        let mut sink = sys_sink.lock().unwrap();
                        if sink.len() > sys_pos {
                            let chunk = sink[sys_pos..].to_vec();
                            sys_pos = sink.len();
                            chunk
                        } else {
                            Vec::new()
                        }
                    };
                    if !sys_chunk.is_empty() && anchors[1].is_none() {
                        anchors[1] = Some(Instant::now());
                    }
                    for mut segment in theirs.push(&sys_chunk) {
                        segment.at = offset(&anchors[1], &started, &segment);
                        let _ = work_tx.send(segment);
                    }
                }
                thread::sleep(Duration::from_millis(20));
            }
        });
    }

    thread::spawn(move || {
        while let Ok(segment) = work_rx.recv() {
            let seconds = segment.samples.len() as f32 / segment.rate as f32;
            let rms = (segment
                .samples
                .iter()
                .map(|s| s * s)
                .sum::<f32>()
                / segment.samples.len().max(1) as f32)
                .sqrt();
            if seconds < 0.3 || rms < 0.005 {
                continue;
            }
            let recording = audio::Recording {
                samples: segment.samples,
                rate: segment.rate,
            };
            let Ok(wav) = audio::wav_16k(&recording) else {
                continue;
            };
            match bridge::transcribe(&wav, bridge::DEFAULT_BASE) {
                Ok(text) if !text.trim().is_empty() => {
                    let _ = line_tx.send(Line {
                        channel: segment.channel,
                        at: segment.at,
                        text: text.trim().to_string(),
                    });
                }
                Ok(_) => {}
                Err(err) => eprintln!("bridge: {err:#}"),
            }
        }
    });

    Ok((Handle { stop }, line_rx))
}
