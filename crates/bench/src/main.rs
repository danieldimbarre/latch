//! `latch-bench` prints what this PC can do, `latch-bench --pipe` talks to the
//! settings window.

use std::io::{stdin, stdout};

use latch_bench::{Event, Report, advise, run};
use latch_core::{config::Config, ipc};

fn main() {
    if std::env::args().nth(1).as_deref() == Some("--pipe") {
        let Ok(config) = ipc::receive::<String>(&mut stdin().lock()) else { return };
        let config = toml::from_str(&config).unwrap_or_default();
        run(&config, &mut |event| {
            // Nobody listens any more: the window was closed.
            if ipc::send(&mut stdout().lock(), &event).is_err() {
                std::process::exit(0);
            }
        });
        return;
    }
    let mut config = Config::default();
    config.save.dir = std::env::temp_dir();
    run(&config, &mut |event| match event {
        Event::Progress(share, step) => println!("{:3.0} % {step:?}", share * 100.0),
        Event::Failed(e) => println!("{e}"),
        Event::Done(report) => print(&report, &config),
    });
}

fn print(report: &Report, config: &Config) {
    let Report { gpu, width, height, fps, disk, ram_mb, .. } = report;
    println!("\n{gpu}, {width}x{height} at {fps} fps, {ram_mb} MB");
    println!("codec  path       fps   µs/frame   on time     game");
    for trial in &report.trials {
        let (codec, path) = (format!("{:?}", trial.codec), format!("{:?}", trial.path));
        match &trial.result {
            Ok(s) => println!(
                "{codec:6} {path:8} {:5.0} {:10.0} {:8.1}% {:>8}",
                s.fps,
                s.cpu_us,
                s.kept * 100.0,
                s.game.map_or("?".into(), |loss| format!("{:.2}%", -loss * 100.0)),
            ),
            Err(e) => println!("{codec:6} {path:8} {e}"),
        }
    }
    if let Some(disk) = disk {
        println!("disk: {:.0} MB/s, {} MB free", disk.write, disk.free_mb);
    }
    let new = advise(report, config);
    println!(
        "best: {:?} through {:?} at {} fps, {:?} buffer",
        new.video.codec, new.video.encoder, new.capture.fps, new.buffer.mode
    );
}
