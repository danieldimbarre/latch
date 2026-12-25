//! Lets another process run [`check`], because a misunderstanding with the driver
//! can end the process.

use std::{
    os::windows::process::CommandExt,
    process::{Command, ExitCode, Stdio},
    sync::atomic::{AtomicBool, Ordering::Relaxed},
    time::{Duration, Instant},
};

use latch_core::media::VideoCodec;
use windows::Win32::{
    Graphics::Direct3D11::ID3D11Device,
    System::Threading::{CREATE_NO_WINDOW, GetCurrentProcess, TerminateProcess},
};

use crate::{Backend, Settings, check};

/// The first argument of that process. The monitor and the settings follow.
const OPTION: &str = "--try-encoder";
/// Longest wait. It usually takes less than two seconds.
const PATIENCE: Duration = Duration::from_secs(20);

/// Checks [`Backend::Intel`] with the GPU of a monitor. Returns what the other
/// process says. That is this program once more, so its `main` has to begin with
/// [`answer_check`].
pub fn check_apart(
    monitor: &str,
    settings: &Settings,
    stop: &AtomicBool,
) -> Result<String, String> {
    let Settings { width, height, fps, ten_bit, full_colour, quantiser, .. } = *settings;
    let numbers =
        [width, height, fps, ten_bit.into(), full_colour.into(), quantiser.into()] as [u32; 6];
    let mut process = std::env::current_exe()
        .and_then(|exe| {
            Command::new(exe)
                .args([OPTION, monitor])
                .args(numbers.map(|n| n.to_string()))
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .creation_flags(CREATE_NO_WINDOW.0)
                .spawn()
        })
        .map_err(|e| e.to_string())?;
    let started = Instant::now();
    while !matches!(process.try_wait(), Ok(Some(_))) {
        if stop.load(Relaxed) || started.elapsed() > PATIENCE {
            let _ = process.kill();
            let _ = process.wait();
            return Err("no answer".into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let output = process.wait_with_output().map_err(|e| e.to_string())?;
    let said = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if output.status.success() { Ok(said) } else { Err(format!("{said} ({})", output.status)) }
}

/// The work of that process, and its exit code. `None` if this one was started
/// for something else. `open` returns the GPU of a monitor.
pub fn answer_check<E: std::error::Error>(
    open: impl FnOnce(&str) -> Result<ID3D11Device, E>,
) -> Option<ExitCode> {
    let mut args = std::env::args_os().skip(1).map(|arg| arg.to_string_lossy().into_owned());
    if args.next()? != OPTION {
        return None;
    }
    // If the driver hangs, the process that waits may be gone when it should end
    // this one.
    std::thread::spawn(|| {
        std::thread::sleep(2 * PATIENCE);
        // SAFETY: the driver cannot delay this like a normal end.
        let _ = unsafe { TerminateProcess(GetCurrentProcess(), 1) };
    });
    let result = args.next().ok_or("no monitor".into()).and_then(|monitor| {
        let numbers: Vec<u32> = args.map_while(|n| n.parse().ok()).collect();
        let [width, height, fps, ten_bit, full_colour, quantiser] = numbers[..] else {
            return Err("numbers are missing".into());
        };
        let (codec, quantiser) = (VideoCodec::Hevc, quantiser as u16);
        let (ten_bit, full_colour) = (ten_bit != 0, full_colour != 0);
        let settings = Settings { codec, width, height, fps, ten_bit, full_colour, quantiser };
        let device = open(&monitor).map_err(|e| e.to_string())?;
        check(Backend::Intel, &device, &settings).map_err(|e| e.to_string())
    });
    let (words, code) = match result {
        Ok(error) => (format!("the worst block is {error:.1} off"), ExitCode::SUCCESS),
        Err(e) => (e, ExitCode::FAILURE),
    };
    println!("{words}");
    Some(code)
}
