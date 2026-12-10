//! Talks to stt-bridge over its OpenAI-compatible route.

use anyhow::{Context, Result};

pub const DEFAULT_BASE: &str = "http://127.0.0.1:8477/v1";

pub fn transcribe(wav: &[u8], base: &str) -> Result<String> {
    const BOUNDARY: &str = "----meetlog-boundary";
    let mut body = Vec::new();
    body.extend_from_slice(
        format!(
            "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"clip.wav\"\r\n\
             Content-Type: audio/wav\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(wav);
    body.extend_from_slice(
        format!(
            "\r\n--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\nmeetlog\r\n\
             --{BOUNDARY}--\r\n"
        )
        .as_bytes(),
    );

    let response = ureq::post(&format!("{}/audio/transcriptions", base.trim_end_matches('/')))
        .header(
            "Content-Type",
            &format!("multipart/form-data; boundary={BOUNDARY}"),
        )
        .send(&body)
        .context("bridge request failed")?;
    let json: serde_json::Value = response.into_body().read_json().context("bridge json")?;
    Ok(json["text"].as_str().unwrap_or_default().to_string())
}

pub fn health(base: &str) -> Result<serde_json::Value> {
    let response = ureq::get(&format!("{}/health", base.trim_end_matches("/v1")))
        .call()
        .context("bridge unreachable")?;
    Ok(response.into_body().read_json()?)
}
