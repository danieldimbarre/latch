//! `latch-bench [options] [folder]` prints what this PC can do. The folder
//! decides which drive is measured. `--maximum`, `--ten-bit` and `--full-colour`
//! ask for a better picture. `latch-bench --pipe` talks to the settings window.

use std::{
    io::{stdin, stdout},
    process::ExitCode,
};

use latch_bench::{Event, Report, advise, run};
use latch_capture::Target;
use latch_core::{
    config::{Config, Quality},
    ipc,
};

fn main() -> ExitCode {
    let device = |monitor: &str| Target::open(monitor).map(|target| target.device);
    if let Some(code) = latch_encode::answer_check(device) {
        return code;
    }
    if std::env::args().nth(1).as_deref() == Some("--pipe") {
        let Ok(config) = ipc::receive::<String>(&mut stdin().lock()) else {
            return ExitCode::FAILURE;
        };
        let config = toml::from_str(&config).unwrap_or_default();
        run(&config, &mut |event| {
            // Nobody listens any more: the window was closed.
            if ipc::send(&mut stdout().lock(), &event).is_err() {
                std::process::exit(0);
            }
        });
        return ExitCode::SUCCESS;
    }
    let mut config = Config::default();
    config.save.dir = std::env::temp_dir();
    for argument in std::env::args_os().skip(1) {
        match argument.to_str() {
            Some("--maximum") => config.video.quality = Quality::Maximum,
            Some("--ten-bit") => config.video.ten_bit = true,
            Some("--full-colour") => config.video.full_colour = true,
            Some(other) if other.starts_with('-') => fail(&format!("unknown option {other}")),
            _ => config.save.dir = argument.into(),
        }
    }
    run(&config, &mut |event| match event {
        Event::Progress(share, step) => println!("{:3.0} % {step:?}", share * 100.0),
        Event::Failed(e) => fail(&e),
        Event::Done(report) => print(&report, &config),
    });
    ExitCode::SUCCESS
}

/// Scripts look at the exit code.
fn fail(why: &str) -> ! {
    eprintln!("{why}");
    std::process::exit(1)
}

fn print(report: &Report, config: &Config) {
    let Report { gpu, width, height, fps, disk, ram_mb, .. } = report;
    let quality = config.video.quality;
    println!("\n{gpu}, {width}x{height} at {fps} fps, {quality:?}, {ram_mb} MB");
    println!("codec  path     picture         fps   µs/frame   Mbps   on time     game");
    for trial in &report.trials {
        let (codec, path) = (format!("{:?}", trial.codec), format!("{:?}", trial.path));
        match &trial.result {
            Ok(s) => println!(
                "{codec:6} {path:8} {:2} bit {} {:7.0} {:10.0} {:6.1} {:8.1}% {:>8}",
                if s.ten_bit { 10 } else { 8 },
                if s.full_colour { "4:4:4" } else { "4:2:0" },
                s.fps,
                s.cpu_us,
                s.mbps,
                s.kept * 100.0,
                s.game.map_or("?".into(), |loss| format!("{:.2}%", -loss * 100.0)),
            ),
            Err(e) => println!("{codec:6} {path:8} {e}"),
        }
    }
    if let Some(disk) = disk {
        println!("disk: {:.0} MB/s, {} MB free for a replay", disk.write, disk.free_mb);
    }
    let Some(new) = advise(report, config) else { return println!("best: none keeps up") };
    println!(
        "best: {:?} through {:?} at {} fps, {:?} buffer",
        new.video.codec, new.video.encoder, new.capture.fps, new.buffer.mode
    );
}
