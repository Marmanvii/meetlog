use anyhow::Result;

fn main() -> Result<()> {
    println!("recording 10 s from the default input…");
    let recording = meetlog::audio::record(10.0)?;
    println!(
        "captured {} samples at {} Hz",
        recording.samples.len(),
        recording.rate
    );
    let wav = meetlog::audio::wav_16k(&recording)?;
    println!("wav: {} KB, posting to the bridge…", wav.len() / 1024);
    let text = meetlog::bridge::transcribe(&wav, meetlog::bridge::DEFAULT_BASE)?;
    println!("--- transcript ---\n{text}");
    Ok(())
}
