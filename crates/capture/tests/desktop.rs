//! Records the real desktop. `cargo test -p latch-capture -- --ignored`
//!
//! Set `LATCH_KEEP` to a folder to keep the clip and look at it.

use std::time::{Duration, Instant};

use latch_capture::{Duplication, Target, monitors};
use latch_core::{
    media::{Packet, TICKS_PER_SECOND, VideoCodec},
    ring::{Limits, Ring},
};
use latch_encode::{Encoded, Settings, open};
use latch_mux::{Movie, header};

#[test]
#[ignore = "needs a desktop and a supported GPU"]
fn desktop_ends_up_in_a_clip() {
    for monitor in monitors().unwrap() {
        println!("{monitor:?}");
    }
    let target = Target::open("").unwrap();
    // A different size than the monitor also covers scaling.
    let (width, height) = (1280, 720);
    let (codec, ten_bit, full_colour) = (VideoCodec::Av1, false, false);
    let settings = Settings { codec, width, height, fps: 60, ten_bit, full_colour, quantiser: 80 };
    let mut encoder = open(target.monitor.vendor, &target.device, &settings).unwrap();
    let surfaces = encoder.surfaces();
    let mut capture = Duplication::new(&target, (width, height), false, surfaces, true).unwrap();
    let mut ring = Ring::new(Limits { seconds: 60, max_bytes: u64::MAX }, 0, false);
    let mut store = |e: Encoded<'_>| {
        ring.push(Packet {
            track: 0,
            key: e.key,
            dts: e.dts,
            composition_offset: e.composition_offset,
            data: e.data,
        });
    };
    let frame = TICKS_PER_SECOND / 60;
    let start = Instant::now();
    let (mut last, mut new) = (None, 0);
    for n in 0..120 {
        let due = Duration::from_secs(n) / 60;
        std::thread::sleep(due.saturating_sub(start.elapsed()));
        let surface = encoder.free_surface().expect("the pool is too small");
        if let Some(picture) = capture.next(Duration::ZERO, Duration::ZERO).unwrap() {
            picture.convert(surface).unwrap();
            last = Some(surface);
            new += 1;
        }
        if let Some(surface) = last {
            encoder.encode(surface, n as i64 * frame, &mut store).unwrap();
        }
    }
    encoder.flush(&mut store).unwrap();
    println!("{new} new frames of 120");
    assert!(new > 0);

    let snapshot = ring.snapshot(ring.last_video_dts(), 60).unwrap();
    let format = encoder.format().unwrap();
    let movie = Movie { video: format, audio: &[], frame_ticks: frame, created: 0, title: "Test" };
    let mut file = header(&movie, &snapshot).unwrap();
    snapshot
        .for_each_piece(None, |block| {
            file.extend_from_slice(block);
            Ok(())
        })
        .unwrap();
    if let Some(folder) = std::env::var_os("LATCH_KEEP") {
        std::fs::write(std::path::Path::new(&folder).join("desktop.mp4"), file).unwrap();
    }
}
