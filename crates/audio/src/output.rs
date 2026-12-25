//! Plays a short sound that stays out of the clips.

use std::time::{Duration, Instant};

use windows::{
    Win32::{
        Media::Audio::*,
        System::Com::{
            CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
        },
    },
    core::Result,
};

/// Keeps a sound out of every recording of programs. The headers of Windows 10
/// had this flag for a while, the documentation does not mention it.
const PREVENT_LOOPBACK_CAPTURE: u32 = 0x0100_0000;

/// Plays samples of one channel on the default device and returns when they are
/// over. The desktop track records every program except one, but not this.
pub fn play(samples: &[i16], rate: u32) -> std::result::Result<(), crate::Error> {
    // SAFETY: COM is released on the same thread, after its last object is gone.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        // If Windows refuses the flag, a sound in the clip is better than none.
        let result =
            render(samples, rate, PREVENT_LOOPBACK_CAPTURE).or_else(|_| render(samples, rate, 0));
        CoUninitialize();
        Ok(result?)
    }
}

unsafe fn render(samples: &[i16], rate: u32, flags: u32) -> Result<()> {
    let format = WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_PCM as u16,
        nChannels: 1,
        nSamplesPerSec: rate,
        nAvgBytesPerSec: rate * 2,
        nBlockAlign: 2,
        wBitsPerSample: 16,
        cbSize: 0,
    };
    let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
    let device = devices.GetDefaultAudioEndpoint(eRender, eConsole)?;
    let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
    let convert = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
    // Long enough for the whole sound, so nothing has to be added later.
    let length = (samples.len() as u64 * 10_000_000).div_ceil(rate as u64) as i64;
    client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags | convert, length, 0, &format, None)?;
    let render: IAudioRenderClient = client.GetService()?;
    let count = samples.len() as u32;
    let buffer = render.GetBuffer(count)?;
    std::ptr::copy_nonoverlapping(samples.as_ptr(), buffer.cast(), samples.len());
    render.ReleaseBuffer(count, 0)?;
    client.Start()?;
    // A device that was asleep starts late, so the length alone says little.
    let end = Instant::now() + Duration::from_secs(3);
    while client.GetCurrentPadding().is_ok_and(|left| left > 0) && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(20));
    }
    // The last samples have left the buffer but not the mixer.
    std::thread::sleep(Duration::from_millis(50));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wasapi::Stream;
    use std::process::{Command, Stdio};

    const HZ: f32 = 19_000.0;
    const LEVEL: f32 = 0.001;

    /// Plays the tone and returns how much of it arrives in the recording, from
    /// 0 to about 1.
    fn recorded(stream: &mut Stream, flags: u32) -> f32 {
        let phase = |i: usize| i as f32 / 48_000.0 * HZ * std::f32::consts::TAU;
        let tone: Vec<i16> =
            (0..9_600).map(|i| (phase(i).sin() * LEVEL * 32_767.0).round() as i16).collect();
        // With the stack that the daemon gives to this thread.
        let player = std::thread::Builder::new().stack_size(256 << 10).spawn(move || unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).unwrap();
            render(&tone, 48_000, flags).unwrap();
            CoUninitialize();
        });
        let mut heard = Vec::new();
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(600) {
            stream.read(|_, frames| heard.extend(frames.iter().map(|f| f[0]))).unwrap();
            std::thread::sleep(Duration::from_millis(10));
        }
        player.unwrap().join().unwrap();
        let level = |part: &[f32]| {
            let sum = |f: fn(f32) -> f32| -> f32 {
                part.iter().enumerate().map(|(i, v)| v * f(phase(i))).sum()
            };
            2.0 * sum(f32::sin).hypot(sum(f32::cos)) / part.len() as f32
        };
        heard.as_chunks::<480>().0.iter().map(|part| level(part)).fold(0.0, f32::max) / LEVEL
    }

    #[test]
    #[ignore = "plays a tone that nobody can hear"]
    fn the_sound_stays_out_of_the_desktop_track() {
        // The desktop track leaves out another program and everything below it.
        let mut other = Command::new("cmd")
            .args(["/c", "pause"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).unwrap() };
        let mut stream = Stream::process(other.id(), true).unwrap();
        let usual = recorded(&mut stream, 0);
        let hidden = recorded(&mut stream, PREVENT_LOOPBACK_CAPTURE);
        other.kill().unwrap();
        other.wait().unwrap();
        println!("recorded without the flag: {usual:.3}, with it: {hidden:.3}");
        assert!(usual > 0.9, "the test does not hear anything");
        assert!(hidden < 0.1, "the sound is in the recording");
    }
}
