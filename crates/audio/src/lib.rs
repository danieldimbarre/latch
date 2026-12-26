//! Separate audio tracks per application, encoded as AAC.
//!
//! One thread serves all tracks. It wakes up every 20 ms, copies what Windows
//! has buffered, puts it on the session timeline and encodes full blocks. A
//! silent track costs neither encoder time nor meaningful space.

mod aac;
mod apps;
mod engine;
mod microphone;
mod output;
mod timeline;
mod wasapi;

use std::fmt;

use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

pub use apps::playing as playing_apps;
pub use engine::{Engine, Sink};
pub use output::play;
pub use wasapi::{Device, microphones};

pub const SAMPLE_RATE: u32 = 48_000;
/// Samples per channel in one AAC packet.
pub const BLOCK: usize = 1024;

#[derive(Debug)]
pub struct Error(windows::core::Error);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl std::error::Error for Error {}

impl From<windows::core::Error> for Error {
    fn from(e: windows::core::Error) -> Self {
        Self(e)
    }
}

/// The performance counter in units of 100 ns, as WASAPI reports it.
pub fn counter() -> i64 {
    let mut value = 0;
    // SAFETY: only writes to its argument and cannot fail.
    let _ = unsafe { QueryPerformanceCounter(&mut value) };
    units(value)
}

/// A value of the performance counter in units of 100 ns.
pub fn units(counter: i64) -> i64 {
    let mut frequency = 0;
    // SAFETY: only writes to its argument and cannot fail.
    let _ = unsafe { QueryPerformanceFrequency(&mut frequency) };
    (counter as i128 * 10_000_000 / frequency.max(1) as i128) as i64
}
