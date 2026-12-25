//! Turns measurements into a configuration.

use latch_core::config::{BufferMode, Codec, Config, EncoderPath};

use crate::{Report, Speed, Trial};

/// The encoder must be this much faster than the recording needs. A game that
/// uses the whole GPU slows it down as well.
const RESERVE: f32 = 2.0;
/// Smaller differences are noise.
const NOISE: f32 = 0.005;
/// The share of frames that must be on time next to a game.
const KEPT: f32 = 0.95;
/// A disk must be this much faster than the replay, so that writing it leaves
/// room for games.
const DISK_RESERVE: f32 = 5.0;
/// What a game takes per pixel and frame at high quality.
const BITS_PER_PIXEL: f32 = 0.15;

impl Trial {
    fn speed(&self) -> Option<&Speed> {
        self.result.as_ref().ok()
    }
}

/// The best way to encode at `fps`.
fn best(report: &Report, fps: u32) -> Option<&Trial> {
    let fits = |t: &&Trial| {
        // Recording fewer frames than in the test only makes it easier.
        let kept = |s: &Speed| s.kept * report.fps as f32 >= fps as f32 * KEPT;
        t.speed().is_some_and(|s| s.fps >= fps as f32 * RESERVE && kept(s))
    };
    // What was not measured only wins if nothing was.
    let loss = |t: &&Trial| t.speed().and_then(|s| s.game).unwrap_or(f32::INFINITY);
    let lightest = report.trials.iter().filter(fits).map(|t| loss(&t)).fold(f32::INFINITY, f32::min);
    let light = |t: &&Trial| loss(t) <= lightest + NOISE;
    // The interface of the GPU vendor comes first: through Windows the same
    // quality takes more space. Then the better codec, for the same reason.
    // `Codec` lists them in that order.
    let order = |t: &&Trial| (t.path != EncoderPath::Auto, t.codec as u8);
    report.trials.iter().filter(fits).filter(light).min_by_key(order)
}

/// The configuration that suits this PC. What is a matter of taste stays as it
/// is: length, quality, monitor, sound and shortcuts.
pub fn advise(report: &Report, config: &Config) -> Config {
    let mut new = config.clone();
    let slower = [120, 90, 60, 30].into_iter().filter(|fps| *fps < config.capture.fps);
    for fps in std::iter::once(config.capture.fps).chain(slower) {
        if let Some(trial) = best(report, fps) {
            new.capture.fps = fps;
            new.video.codec = trial.codec;
            new.video.encoder = trial.path;
            break;
        }
    }
    if new.video.codec == Codec::H264 {
        new.video.ten_bit = false;
    }

    let pixels = report.width as f32 * report.height as f32 * new.capture.fps as f32;
    let rate = pixels * BITS_PER_PIXEL / 8.0 / 1e6;
    let need = (rate * new.buffer.seconds as f32) as u64;
    // An eighth of the memory is what a replay may take from games.
    let share = report.ram_mb / 8;
    let disk = report.disk.filter(|d| d.write >= rate * DISK_RESERVE && d.free_mb > need);
    (new.buffer.mode, new.buffer.ram_mb) = if need <= share || disk.is_none() {
        (BufferMode::Ram, new.buffer.ram_mb)
    } else if report.ram_mb < 8 * 1024 {
        (BufferMode::Disk, new.buffer.ram_mb)
    } else {
        // Half of the share: the disk takes the rest anyway.
        (BufferMode::Hybrid, ((share / 2).div_ceil(512) * 512).clamp(512, 4096) as u32)
    };
    if new.buffer.mode == BufferMode::Ram && disk.is_none() {
        // Without a disk the replay must fit into memory.
        new.buffer.max_mb = new.buffer.max_mb.min((share as u32).max(512));
    }
    if new.buffer.mode == BufferMode::Hybrid {
        new.buffer.keep_free_mb = (report.ram_mb / 5 / 1024 * 1024).clamp(2048, 8192) as u32;
    }
    new
}

/// A setting that the advice wants to change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Codec,
    Encoder,
    Fps,
    TenBit,
    Mode,
    Memory,
    KeepFree,
    Limit,
}

pub fn changes(from: &Config, to: &Config) -> Vec<Change> {
    let hybrid = to.buffer.mode == BufferMode::Hybrid;
    [
        (Change::Codec, from.video.codec != to.video.codec),
        (Change::Encoder, from.video.encoder != to.video.encoder),
        (Change::Fps, from.capture.fps != to.capture.fps),
        (Change::TenBit, from.video.ten_bit != to.video.ten_bit),
        (Change::Mode, from.buffer.mode != to.buffer.mode),
        (Change::Memory, hybrid && from.buffer.ram_mb != to.buffer.ram_mb),
        (Change::KeepFree, hybrid && from.buffer.keep_free_mb != to.buffer.keep_free_mb),
        (Change::Limit, from.buffer.max_mb != to.buffer.max_mb),
    ]
    .into_iter()
    .filter_map(|(change, differs)| differs.then_some(change))
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Disk;

    fn trial(codec: Codec, path: EncoderPath, fps: f32, kept: f32, game: f32) -> Trial {
        Trial { codec, path, result: Ok(Speed { fps, cpu_us: 50.0, kept, game: Some(game) }) }
    }

    fn report(trials: Vec<Trial>) -> Report {
        Report {
            gpu: "GPU".into(),
            width: 2560,
            height: 1440,
            fps: 60,
            trials,
            disk: Some(Disk { write: 900.0, free_mb: 200_000 }),
            ram_mb: 16 * 1024,
        }
    }

    use EncoderPath::{Auto, Windows};

    #[test]
    fn the_better_codec_wins_while_games_do_not_notice() {
        let report = report(vec![
            trial(Codec::Av1, Windows, 300.0, 1.0, 0.009),
            trial(Codec::Hevc, Auto, 500.0, 1.0, 0.008),
            trial(Codec::Av1, Auto, 300.0, 1.0, 0.011),
        ]);
        let config = Config::default();
        let new = advise(&report, &config);
        assert_eq!((new.video.codec, new.video.encoder), (Codec::Av1, Auto));
        assert_eq!(changes(&config, &new), []);
    }

    #[test]
    fn a_codec_that_slows_games_down_loses() {
        let report = report(vec![
            trial(Codec::Av1, Auto, 300.0, 1.0, 0.02),
            trial(Codec::Hevc, Auto, 500.0, 1.0, 0.01),
        ]);
        assert_eq!(advise(&report, &Config::default()).video.codec, Codec::Hevc);
    }

    #[test]
    fn a_codec_that_falls_behind_a_game_loses() {
        let report = report(vec![
            trial(Codec::Av1, Auto, 300.0, 0.7, 0.0),
            trial(Codec::Hevc, Auto, 500.0, 1.0, 0.01),
        ]);
        assert_eq!(advise(&report, &Config::default()).video.codec, Codec::Hevc);
    }

    #[test]
    fn a_slow_encoder_records_fewer_frames() {
        let mut trials = vec![trial(Codec::H264, Windows, 70.0, 0.9, 0.01)];
        trials.push(Trial { codec: Codec::Av1, path: Auto, result: Err("no".into()) });
        let mut config = Config::default();
        config.video.ten_bit = true;
        let new = advise(&report(trials), &config);
        assert_eq!((new.capture.fps, new.video.codec), (30, Codec::H264));
        assert_eq!(new.video.encoder, Windows);
        assert!(!new.video.ten_bit);
    }

    #[test]
    fn a_missing_loss_is_not_a_small_one() {
        let mut trials = vec![
            trial(Codec::Av1, Auto, 300.0, 1.0, 0.01),
            trial(Codec::Hevc, Auto, 300.0, 1.0, 0.03),
        ];
        let advised =
            |trials: &[Trial]| advise(&report(trials.to_vec()), &Config::default()).video.codec;
        trials[0].result.as_mut().unwrap().game = None;
        assert_eq!(advised(&trials), Codec::Hevc);
        trials[1].result.as_mut().unwrap().game = None;
        assert_eq!(advised(&trials), Codec::Av1);
    }

    #[test]
    fn nothing_that_works_changes_nothing() {
        let new = advise(&report(Vec::new()), &Config::default());
        assert_eq!(new.video, Config::default().video);
    }

    #[test]
    fn memory_and_disk_share_the_replay() {
        let mode = |ram_gb: u64, seconds, disk: Option<Disk>| {
            let mut config = Config::default();
            config.buffer.seconds = seconds;
            let report = Report { ram_mb: ram_gb * 1024, disk, ..report(Vec::new()) };
            let new = advise(&report, &config).buffer;
            (new.mode, new.ram_mb, new.max_mb)
        };
        let ssd = Some(Disk { write: 900.0, free_mb: 200_000 });
        let full = Some(Disk { write: 900.0, free_mb: 1_000 });
        let slow = Some(Disk { write: 12.0, free_mb: 200_000 });
        assert_eq!(mode(16, 1200, ssd), (BufferMode::Hybrid, 1024, 6144));
        assert_eq!(mode(32, 1200, ssd), (BufferMode::Hybrid, 2048, 6144));
        assert_eq!(mode(64, 1200, ssd).0, BufferMode::Ram);
        assert_eq!(mode(16, 120, ssd).0, BufferMode::Ram);
        assert_eq!(mode(4, 1200, ssd).0, BufferMode::Disk);
        assert_eq!(mode(16, 1200, full), (BufferMode::Ram, 1024, 2048));
        assert_eq!(mode(16, 1200, slow).0, BufferMode::Ram);
        assert_eq!(mode(16, 1200, None).0, BufferMode::Ram);
    }
}
