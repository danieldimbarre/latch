//! What the replay buffer itself costs the processor.
//!
//!     cargo run --release -p latch-bench --example ring -- [minutes] [Mbps]
//!
//! Nothing is written to a drive, and the memory stays small.

use std::{
    hint::black_box,
    io,
    time::{Duration, Instant},
};

use latch_core::{
    media::{Packet, TICKS_PER_SECOND},
    ring::{BlockStore, Limits, Ring},
};

const FPS: i64 = 60;
const AUDIO_TRACKS: u8 = 4;
/// Seconds that are measured once the buffer is full.
const MEASURED: i64 = 60;

/// Forgets every block, because only the bookkeeping is measured.
struct Nowhere;

impl BlockStore for Nowhere {
    fn write(&self, _: u32, _: &[u8]) -> io::Result<()> {
        Ok(())
    }

    fn read(&self, _: u32, _: &mut [u8]) -> io::Result<()> {
        Ok(())
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let minutes = args.next().and_then(|a| a.parse().ok()).unwrap_or(20u32).max(1);
    let rates = match args.next().and_then(|a| a.parse().ok()) {
        Some(rate) => vec![rate],
        None => vec![15.7, 40.0],
    };
    println!("| {minutes} minutes, {FPS} fps, {AUDIO_TRACKS} sound tracks | Median | Longest |");
    println!("|---|---|---|");
    for mbps in rates {
        measure(minutes * 60, mbps);
    }
}

fn measure(seconds: u32, mbps: f64) {
    let mut ring = Ring::new(Limits { seconds, max_bytes: u64::MAX }, 0, true);
    let frame = vec![7; (mbps * 1e6 / 8.0 / FPS as f64) as usize];
    let sound = vec![3; 430];
    let (mut n, mut packet) = (0, 0);
    let mut second = |ring: &mut Ring| {
        let end = n + FPS;
        while n < end {
            let dts = n * TICKS_PER_SECOND / FPS;
            let key = n % (2 * FPS) == 0;
            ring.push(Packet { track: 0, key, dts, composition_offset: 0, data: &frame });
            n += 1;
            while packet * 1024 * FPS < n * 48_000 {
                let dts = packet * 1024 * TICKS_PER_SECOND / 48_000;
                for track in 1..=AUDIO_TRACKS {
                    ring.push(Packet {
                        track,
                        key: true,
                        dts,
                        composition_offset: 0,
                        data: &sound,
                    });
                }
                packet += 1;
            }
            for job in ring.take_jobs() {
                let _ = job.run(&Nowhere);
            }
        }
    };
    for _ in 0..seconds + 10 {
        second(&mut ring);
    }
    // A game takes the caches of the processor. They are emptied before each
    // measurement, not between packets.
    let mut other = vec![0u8; 64 << 20];
    let mut cold = |work: &mut dyn FnMut()| {
        other.iter_mut().step_by(64).for_each(|b| *b = b.wrapping_add(1));
        let start = Instant::now();
        work();
        start.elapsed()
    };
    let mut added: Vec<_> = (0..MEASURED).map(|_| cold(&mut || second(&mut ring))).collect();
    let end = ring.last_video_dts();
    let (mut frozen, mut listed) = (Vec::new(), Vec::new());
    for _ in 0..25 {
        let mut clip = None;
        frozen.push(cold(&mut || clip = ring.freeze(end, seconds)));
        listed.push(cold(&mut || _ = black_box(clip.take().map(|clip| clip.index()))));
    }
    row(&format!("Adding one second, {mbps} Mbps"), &mut added);
    row(&format!("Freezing a clip, {mbps} Mbps"), &mut frozen);
    row(&format!("Listing its samples, {mbps} Mbps"), &mut listed);
}

fn row(name: &str, times: &mut [Duration]) {
    times.sort();
    let show = |t: Duration| format!("{:.2} ms", t.as_secs_f64() * 1e3);
    println!("| {name} | {} | {} |", show(times[times.len() / 2]), show(times[times.len() - 1]));
}
