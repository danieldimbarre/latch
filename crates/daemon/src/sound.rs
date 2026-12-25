//! Short sounds for success and failure, generated in code.

use std::sync::OnceLock;

use windows::{
    Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT},
    core::PCWSTR,
};

const RATE: u32 = 24_000;

/// A WAV file with two soft tones, rising for success and falling for failure.
fn wave(tones: [f32; 2]) -> Vec<u8> {
    let part = RATE as usize / 11;
    let samples = (0..part * 2).flat_map(|i| {
        let (hz, t) = (tones[i / part], (i % part) as f32 / RATE as f32);
        // A fast attack and an exponential decay avoid clicks.
        let envelope = (t * 400.0).min(1.0) * (-t * 32.0).exp();
        let value = (t * hz * std::f32::consts::TAU).sin() * envelope * 0.18;
        ((value * 32_767.0) as i16).to_le_bytes()
    });
    let data: Vec<u8> = samples.collect();
    let mut file = Vec::with_capacity(44 + data.len());
    file.extend_from_slice(b"RIFF");
    file.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
    file.extend_from_slice(b"WAVEfmt ");
    file.extend_from_slice(&16u32.to_le_bytes());
    // PCM, one channel.
    file.extend_from_slice(&[1, 0, 1, 0]);
    file.extend_from_slice(&RATE.to_le_bytes());
    file.extend_from_slice(&(RATE * 2).to_le_bytes());
    file.extend_from_slice(&[2, 0, 16, 0]);
    file.extend_from_slice(b"data");
    file.extend_from_slice(&(data.len() as u32).to_le_bytes());
    file.extend_from_slice(&data);
    file
}

pub fn play(success: bool) {
    // Windows reads the memory while it plays, so it must never go away.
    static SOUNDS: OnceLock<[Vec<u8>; 2]> = OnceLock::new();
    let sounds = SOUNDS.get_or_init(|| [wave([440.0, 330.0]), wave([660.0, 880.0])]);
    let sound = PCWSTR(sounds[success as usize].as_ptr().cast());
    // SAFETY: the data is static and a valid WAV file.
    let _ = unsafe { PlaySoundW(sound, None, SND_MEMORY | SND_ASYNC | SND_NODEFAULT) };
}
