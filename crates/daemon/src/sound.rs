//! Short sounds for success and failure, generated in code.

use crate::log;

const RATE: u32 = 24_000;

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

/// Rises for success and falls for failure. Returns before the sound starts.
pub fn play(success: bool) {
    let pitches = if success { [660.0, 880.0] } else { [440.0, 330.0] };
    let thread = std::thread::Builder::new().name("sound".into()).stack_size(256 << 10);
    let _ = thread.spawn(move || {
        if let Err(e) = latch_audio::play(&tones(pitches), RATE) {
            log!("sound: {e}");
        }
    });
}
