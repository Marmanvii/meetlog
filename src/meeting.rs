//! Both sides of a call: microphone on channel 0, system audio on channel 1.

use crate::audio::{self, Recording};
use crate::system;

pub struct Sides {
    pub mine: Recording,
    pub theirs: Recording,
}

pub fn record(seconds: f32) -> anyhow::Result<Sides> {
    let system = std::thread::spawn(move || system::record(seconds));
    let mine = audio::record(seconds)?;
    let theirs = system.join().expect("system capture thread")?;
    Ok(Sides {
        mine,
        theirs: Recording {
            samples: theirs.samples,
            rate: theirs.rate,
        },
    })
}
