//! Decides whether Latch may talk to the driver of Intel itself.
//!
//! Intel does not document these calls, so a new driver may change what they
//! mean. For each driver and each kind of video a short film is therefore
//! encoded first, decoded with oneVPL and compared. This happens in a process of
//! its own, because a misunderstanding with the driver can end the process.
//! Whatever goes wrong later is counted too, and after three times oneVPL takes
//! over until there is a new driver.

use std::{
    fs,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
    sync::atomic::{AtomicBool, Ordering::Relaxed},
    time::{Duration, Instant},
};

use latch_capture::Target;
use latch_core::media::VideoCodec;
use latch_encode::{Backend, INTEL_REVISION, Settings};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

use crate::log;

/// Starts the process that encodes the film, and nothing else of Latch.
pub const OPTION: &str = "--try-encoder";

/// How often something may go wrong with one driver.
const STRIKES: u32 = 3;
/// Longest wait for the film. It usually takes less than two seconds.
const PATIENCE: Duration = Duration::from_secs(20);

/// What is known about one driver and one kind of video.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Record {
    /// Whether the film came out right.
    passed: bool,
    strikes: u32,
}

/// The encoder for Intel GPUs without oneVPL is in use.
pub struct Trust {
    file: PathBuf,
    driver: String,
    video: String,
    record: Record,
    /// Whether this recording counts as a strike. It does until some time has
    /// passed without trouble, so a crash is counted without anybody noticing it.
    open: bool,
}

/// The record of `driver` and `video`, which is one line of the file.
fn find(text: &str, driver: &str, video: &str) -> Record {
    let record = |line: &str| match line.split(' ').collect::<Vec<_>>()[..] {
        [d, v, passed, strikes] if (d, v) == (driver, video) => {
            Some(Record { passed: passed == "passed", strikes: strikes.parse().ok()? })
        }
        _ => None,
    };
    text.lines().find_map(record).unwrap_or_default()
}

/// The text with a new record. Those of other drivers are not needed any more.
fn replace(text: &str, driver: &str, video: &str, record: Record) -> String {
    let start = format!("{driver} {video} ");
    let kept =
        text.lines().filter(|l| l.starts_with(&format!("{driver} ")) && !l.starts_with(&start));
    let passed = if record.passed { "passed" } else { "unknown" };
    let line = format!("{start}{passed} {}", record.strikes);
    kept.chain([&line[..]]).flat_map(|line| [line, "\n"]).collect()
}

impl Trust {
    /// What is known about the driver of `target` and this kind of video. `None`
    /// if only oneVPL can do it.
    fn known(folder: &Path, target: &Target, settings: &Settings) -> Option<Self> {
        let monitor = &target.monitor;
        if !latch_encode::knows_driver(monitor.vendor, monitor.device, settings.codec) {
            return None;
        }
        let Settings { width, height, fps, ten_bit, full_colour, quantiser, .. } = *settings;
        let bits = if ten_bit { 10 } else { 8 };
        let colour = if full_colour { 444 } else { 420 };
        let file = folder.join("intel.txt");
        let driver = format!("{}/{:x}/{INTEL_REVISION}", target.driver()?, monitor.device);
        let video = format!("{width}x{height}@{fps}/{colour}/{bits}/{quantiser}");
        let record = find(&fs::read_to_string(&file).unwrap_or_default(), &driver, &video);
        Some(Self { file, driver, video, record, open: false })
    }

    /// `None` if this GPU or this video needs oneVPL, or if too much went wrong.
    /// The first time this takes as long as the film.
    pub fn earned(
        folder: &Path,
        target: &Target,
        settings: &Settings,
        stop: &AtomicBool,
    ) -> Option<Self> {
        let mut trust = Self::known(folder, target, settings)?;
        if trust.record.strikes >= STRIKES {
            return None;
        }
        // Counts as a strike until the opposite is known.
        trust.open = true;
        trust.record.strikes += 1;
        trust.write();
        if !trust.record.passed {
            let result = film(&target.monitor.id, settings, stop);
            if stop.load(Relaxed) {
                trust.keep();
                return None;
            }
            match result {
                Ok(error) => log!("{} works without oneVPL: {error}", trust.driver),
                Err(e) => {
                    log!("{} needs oneVPL: {e}", trust.driver);
                    return None;
                }
            }
            trust.record.passed = true;
            trust.write();
        }
        Some(trust)
    }

    /// Everything went well for a while, or until the end.
    pub fn keep(&mut self) {
        if std::mem::take(&mut self.open) {
            self.record.strikes -= 1;
            self.write();
        }
    }

    /// Something went wrong. If the encoder itself had `doubts`, it has to show
    /// the film again.
    pub fn strike(mut self, doubts: bool) {
        self.record.strikes += u32::from(!self.open);
        self.record.passed &= !doubts;
        self.write();
        if self.record.strikes >= STRIKES {
            log!("{} went wrong too often, so oneVPL takes over", self.driver);
        }
    }

    fn write(&self) {
        let text = fs::read_to_string(&self.file).unwrap_or_default();
        let text = replace(&text, &self.driver, &self.video, self.record);
        if let Err(e) = fs::write(&self.file, text) {
            log!("{}: {e}", self.file.display());
        }
    }
}

/// Lets another process encode the film. Returns what it says.
fn film(monitor: &str, settings: &Settings, stop: &AtomicBool) -> Result<String, String> {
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

/// The work of that process. `args` are those after [`OPTION`].
pub fn try_encoder(mut args: impl Iterator<Item = String>) -> ExitCode {
    let result = args.next().ok_or("no monitor".into()).and_then(|monitor| {
        let numbers: Vec<u32> = args.map_while(|n| n.parse().ok()).collect();
        let [width, height, fps, ten_bit, full_colour, quantiser] = numbers[..] else {
            return Err("numbers are missing".into());
        };
        let (codec, quantiser) = (VideoCodec::Hevc, quantiser as u16);
        let (ten_bit, full_colour) = (ten_bit != 0, full_colour != 0);
        let settings = Settings { codec, width, height, fps, ten_bit, full_colour, quantiser };
        let target = Target::open(&monitor).map_err(|e| e.to_string())?;
        latch_encode::check(Backend::Intel, &target.device, &settings).map_err(|e| e.to_string())
    });
    match result {
        Ok(error) => {
            println!("the worst block is {error:.1} off");
            ExitCode::SUCCESS
        }
        Err(e) => {
            println!("{e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use latch_core::config::Config;

    /// Lets a recording with `config` do without the film. A test cannot start
    /// the program that encodes it.
    pub fn vouch(folder: &Path, config: &Config) {
        let target = Target::open(&config.capture.monitor).unwrap();
        let settings = crate::recorder::settings(config, &target.monitor, None);
        let mut trust = Trust::known(folder, &target, &settings).expect("not a tested GPU");
        trust.record.passed = true;
        trust.write();
    }

    #[test]
    fn each_driver_and_video_has_its_own_record() {
        let good = Record { passed: true, strikes: 0 };
        let bad = Record { passed: false, strikes: 3 };
        let text = replace("", "1.2/e20b/1", "a", good);
        let text = replace(&text, "1.2/e20b/1", "ab", bad);
        assert_eq!(text, "1.2/e20b/1 a passed 0\n1.2/e20b/1 ab unknown 3\n");
        assert_eq!(find(&text, "1.2/e20b/1", "a"), good);
        assert_eq!(find(&text, "1.2/e20b/1", "ab"), bad);
        assert_eq!(find(&text, "1.2/e20b/1", "b"), Record::default());
        // The same video again, and then a new driver.
        let text = replace(&text, "1.2/e20b/1", "ab", good);
        assert_eq!(text, "1.2/e20b/1 a passed 0\n1.2/e20b/1 ab passed 0\n");
        assert_eq!(find(&text, "1.3/e20b/1", "a"), Record::default());
        assert_eq!(replace(&text, "1.3/e20b/1", "a", bad), "1.3/e20b/1 a unknown 3\n");
        // Somebody edited the file.
        assert_eq!(find("1.2/e20b/1 a passed many\n\nx", "1.2/e20b/1", "a"), Record::default());
    }

    #[test]
    fn three_strikes_end_the_trust() {
        let folder = std::env::temp_dir().join(format!("latch-trust-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let trust = |record| Trust {
            file: folder.join("intel.txt"),
            driver: "1.2/e20b/1".into(),
            video: "a".into(),
            record,
            open: true,
        };
        let known =
            || find(&fs::read_to_string(folder.join("intel.txt")).unwrap(), "1.2/e20b/1", "a");
        // A recording that ends well leaves nothing behind.
        let mut first = trust(Record { passed: true, strikes: 1 });
        first.write();
        assert_eq!(known().strikes, 1, "a crash now would count");
        first.keep();
        first.keep();
        assert_eq!(known(), Record { passed: true, strikes: 0 });
        // Trouble after that counts once.
        first.strike(false);
        assert_eq!(known(), Record { passed: true, strikes: 1 });
        trust(Record { passed: true, strikes: 2 }).strike(true);
        assert_eq!(known(), Record { passed: false, strikes: 2 });
        fs::remove_dir_all(&folder).unwrap();
    }
}
