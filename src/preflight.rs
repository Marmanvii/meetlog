//! What has to be true before a session starts, checked in the background.

use crate::audio;
use anyhow::{anyhow, Result};
use cpal::traits::StreamTrait;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
}

const SCREEN_SETTINGS: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture";
const MIC_SETTINGS: &str = "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone";

pub struct Report {
    pub bridge: Option<String>,
    pub screen: Option<String>,
    pub mic: Option<String>,
    pub settings: Option<&'static str>,
}

impl Report {
    pub fn ok(&self) -> bool {
        self.bridge.is_none() && self.screen.is_none() && self.mic.is_none()
    }

    pub fn summary(&self) -> String {
        if let Some(reason) = &self.bridge {
            return format!("The endpoint did not answer. {reason}");
        }
        if let Some(reason) = &self.screen {
            return format!("Screen recording is blocked. {reason}");
        }
        if let Some(reason) = &self.mic {
            return format!("The microphone is not sending audio. {reason}");
        }
        "Ready".to_string()
    }

    pub fn fix(&self) -> Option<&'static str> {
        self.settings
    }
}

fn bridge_ok(base: &str) -> Result<()> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(4)))
        .timeout_connect(Some(Duration::from_secs(2)))
        .build()
        .into();
    agent
        .get(&format!("{}/models", base.trim_end_matches('/')))
        .call()
        .map(|_| ())
        .map_err(|err| anyhow!("{err}"))
}

fn screen_ok() -> Result<()> {
    if unsafe { CGPreflightScreenCaptureAccess() } {
        Ok(())
    } else {
        Err(anyhow!("Grant it to Meetlog in Privacy and Security."))
    }
}

fn mic_ok() -> Result<()> {
    let sink = Arc::new(Mutex::new(Vec::new()));
    let (stream, _) = audio::open_mic(sink.clone())?;
    stream.play()?;
    std::thread::sleep(Duration::from_millis(500));
    drop(stream);
    let peak = sink
        .lock()
        .unwrap()
        .iter()
        .fold(0.0f32, |peak, sample| peak.max(sample.abs()));
    if peak < 1e-4 {
        Err(anyhow!("No signal arrived. Check the input device."))
    } else {
        Ok(())
    }
}

pub fn run(base: &str) -> Report {
    let mut report = Report {
        bridge: bridge_ok(base).err().map(|err| err.to_string()),
        screen: None,
        mic: None,
        settings: None,
    };
    if report.bridge.is_some() {
        return report;
    }
    if let Err(err) = screen_ok() {
        report.screen = Some(err.to_string());
        report.settings = Some(SCREEN_SETTINGS);
        return report;
    }
    if let Err(err) = mic_ok() {
        report.mic = Some(err.to_string());
        report.settings = Some(MIC_SETTINGS);
    }
    report
}
