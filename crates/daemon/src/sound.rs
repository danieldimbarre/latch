//! Short sounds for success and failure, generated in code.

use std::{cell::Cell, thread::JoinHandle};

use crate::log;

const RATE: u32 = 24_000;

thread_local! {
    /// The thread of the last sound. All of them are started by the main thread.
    static LAST: Cell<Option<JoinHandle<()>>> = const { Cell::new(None) };
}

/// Two soft tones, one after the other.
fn tones(pitches: [f32; 2]) -> Vec<i16> {
    let part = RATE as usize / 11;
    let sample = |i: usize| {
        let (hz, t) = (pitches[i / part], (i % part) as f32 / RATE as f32);
        // A fast attack and an exponential decay avoid clicks.
        let envelope = (t * 400.0).min(1.0) * (-t * 32.0).exp();
        let value = (t * hz * std::f32::consts::TAU).sin() * envelope * 0.18;
        (value * 32_767.0) as i16
    };
    (0..part * 2).map(sample).collect()
}

/// Rises for success and falls for failure. Returns before the sound starts. It
/// waits for the one before, because a failure during a success sounds like one.
pub fn play(success: bool) {
    let pitches = if success { [660.0, 880.0] } else { [440.0, 330.0] };
    let before = LAST.take();
    let thread = std::thread::Builder::new().name("sound".into()).stack_size(256 << 10);
    let started = thread.spawn(move || {
        if let Some(before) = before {
            let _ = before.join();
        }
        if let Err(e) = latch_audio::play(&tones(pitches), RATE) {
            log!("sound: {e}");
        }
    });
    LAST.set(started.ok());
}
