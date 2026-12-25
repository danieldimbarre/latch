//! Finds the best configuration for a PC by trying everything it can do.
//!
//! Every way to reach every video encoder runs three times: as fast as it can,
//! at the speed of the recording, and next to a stand-in for a game that wants
//! the whole GPU. What counts most is the last one: how much slower the game
//! gets, and whether the recording keeps up.
//!
//! This is a program of its own. A driver that crashes takes nothing with it,
//! the numbers contain no foreign work, and neither the daemon nor the settings
//! window has to carry it.

mod advice;
mod cycles;
mod disk;
mod encoders;
mod game;
mod picture;

use latch_core::config::{Codec, Config, EncoderPath};
use serde::{Deserialize, Serialize};

pub use advice::{Change, advise, changes};

/// One way to encode video.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Trial {
    pub codec: Codec,
    pub path: EncoderPath,
    pub result: Result<Speed, String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Speed {
    /// Frames per second when nothing holds it back.
    pub fps: f32,
    /// Processor time per frame in microseconds, on all cores together.
    pub cpu_us: f32,
    /// Size of the recording in megabits per second.
    pub mbps: f32,
    /// Share of the frames that were on time next to a game.
    pub kept: f32,
    /// Share of its frame rate that a game loses. Missing if the processor was too
    /// busy to measure it.
    pub game: Option<f32>,
    /// Whether the GPU could do ten bits per colour, if they were asked for.
    pub ten_bit: bool,
    /// Whether it could keep the colour of every pixel, if that was asked for.
    pub full_colour: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Disk {
    /// Megabytes per second, written like the replay is written.
    pub write: f32,
    pub free_mb: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub gpu: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub trials: Vec<Trial>,
    /// Missing if the folder cannot be written to.
    pub disk: Option<Disk>,
    pub ram_mb: u64,
}

/// What the benchmark tells while it runs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Event {
    /// Work that is done, 0..=1, and what comes next.
    Progress(f32, Step),
    Done(Box<Report>),
    Failed(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Step {
    Prepare,
    Encoder(Codec, EncoderPath),
    Disk,
}

/// Tries everything. Takes about 30 seconds.
pub fn run(config: &Config, tell: &mut dyn FnMut(Event)) {
    let last = match measure(config, tell) {
        Ok(report) => Event::Done(Box::new(report)),
        Err(e) => Event::Failed(e),
    };
    tell(last);
}

fn measure(config: &Config, tell: &mut dyn FnMut(Event)) -> Result<Report, String> {
    tell(Event::Progress(0.0, Step::Prepare));
    let (target, trials) = encoders::run(config, &mut |share, codec, path| {
        tell(Event::Progress(0.05 + share * 0.85, Step::Encoder(codec, path)));
    })?;
    tell(Event::Progress(0.9, Step::Disk));
    let folder = match config.buffer.dir.as_os_str().is_empty() {
        true => &config.save.dir,
        false => &config.buffer.dir,
    };
    let (width, height) = config.video.clip_size((target.monitor.width, target.monitor.height));
    Ok(Report {
        gpu: target.monitor.gpu.clone(),
        width,
        height,
        fps: config.capture.fps,
        trials,
        disk: disk::measure(folder),
        ram_mb: installed_memory(),
    })
}

fn installed_memory() -> u64 {
    use windows::Win32::System::SystemInformation::GetPhysicallyInstalledSystemMemory;
    let mut kilobytes = 0;
    // SAFETY: the out pointer is valid.
    let known = unsafe { GetPhysicallyInstalledSystemMemory(&mut kilobytes) }.is_ok();
    if known { kilobytes / 1024 } else { 8 * 1024 }
}
