use anyhow::Result;

fn main() -> Result<()> {
    println!("recording 10 s: mic on one channel, system audio on the other…");
    let sides = meetlog::meeting::record(10.0)?;
    let wav = meetlog::audio::stereo_wav(&sides.mine, &sides.theirs)?;
    println!("wav: {} KB, posting to the bridge…", wav.len() / 1024);
    let channels = meetlog::bridge::listen_channels(&wav, meetlog::bridge::DEFAULT_BASE)?;
    for (index, text) in channels.iter().enumerate() {
        let who = if index == 0 { "you" } else { "system" };
        println!("[{who}] {text}");
    }
    Ok(())
}
