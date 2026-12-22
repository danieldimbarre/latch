//! Runs the real encoder. `cargo test -p latch-encode -- --ignored`
//!
//! Set `LATCH_KEEP` to a folder to keep the clips and look at them.

use std::sync::{Mutex, MutexGuard, PoisonError};

use latch_core::{
    media::{Packet, TICKS_PER_SECOND, VideoCodec},
    ring::{Limits, Ring},
};
use latch_encode::{Backend, Settings, backends};
use latch_mux::{Movie, header};
use windows::Win32::{
    Foundation::HMODULE,
    Graphics::{Direct3D::*, Direct3D11::*, Dxgi::*},
};

/// The encoder that Intel registers in Windows crashes when a process runs two
/// at once. Latch never does that, so the tests take turns.
static TURN: Mutex<()> = Mutex::new(());

const FPS: u32 = 60;
const FRAME: i64 = TICKS_PER_SECOND / FPS as i64;

fn turn() -> MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(PoisonError::into_inner)
}

fn device() -> (u32, ID3D11Device, ID3D11DeviceContext) {
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().unwrap();
        let adapter = factory.EnumAdapters1(0).unwrap();
        let (mut device, mut context) = (None, None);
        D3D11CreateDevice(
            &adapter,
            D3D_DRIVER_TYPE_UNKNOWN,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
            Some(&[D3D_FEATURE_LEVEL_11_1]),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )
        .unwrap();
        (adapter.GetDesc1().unwrap().VendorId, device.unwrap(), context.unwrap())
    }
}

/// Encodes one frame at each of `at`, counted in frames.
fn run(backend: Backend, codec: VideoCodec, ten_bit: bool, quantiser: u16, at: &[i64], name: &str) {
    let (_, device, context) = device();
    let (width, height) = (1280u32, 720u32);
    let settings = Settings { codec, width, height, fps: FPS, ten_bit, quantiser };
    let mut encoder = match backend.open(&device, &settings) {
        Ok(encoder) => encoder,
        // Drivers may leave codecs out here. The preferred backend may not.
        Err(e) if backend == Backend::MediaFoundation => {
            return println!("Media Foundation, {codec:?}, ten bit {ten_bit}: {e}");
        }
        Err(e) => panic!("{backend:?}, {codec:?}: {e}"),
    };
    println!("{}", encoder.describe());

    let mut ring = Ring::new(Limits { seconds: 60, max_bytes: u64::MAX }, 0, false);
    let mut times = Vec::new();
    let mut keys = Vec::new();
    let mut sizes = Vec::new();
    let mut store = |e: latch_encode::Encoded<'_>| {
        sizes.push(e.data.len());
        times.push((e.dts, e.dts + e.composition_offset as i64));
        if e.key {
            keys.push(e.dts + e.composition_offset as i64);
        }
        ring.push(Packet {
            track: 0,
            key: e.key,
            dts: e.dts,
            composition_offset: e.composition_offset,
            data: e.data,
        });
    };
    let bytes = if ten_bit { 2 } else { 1 };
    let mut picture = vec![0u8; (width * height * 3 / 2) as usize * bytes];
    for (n, at) in at.iter().enumerate() {
        let n = n as u32;
        // A grid that moves four pixels per frame, on grey chroma.
        for (i, sample) in picture.chunks_exact_mut(bytes).enumerate() {
            let (x, y) = (i as u32 % width, i as u32 / width);
            let luma = if (x + n * 4) / 64 % 2 == y / 64 % 2 { 60 } else { 180 };
            sample[bytes - 1] = if y < height { luma } else { 128 };
        }
        let surface = encoder.free_surface().expect("the pool is too small");
        unsafe {
            let pitch = width * bytes as u32;
            let target = &encoder.surfaces()[surface];
            context.UpdateSubresource(target, 0, None, picture.as_ptr().cast(), pitch, 0);
            context.Flush();
        }
        encoder.encode(surface, at * FRAME, &mut store).unwrap();
    }
    encoder.flush(&mut store).unwrap();

    assert_eq!(times.len(), at.len());
    let gap = at.windows(2).map(|a| a[1] - a[0]).max().unwrap();
    assert!(
        keys.windows(2).all(|k| k[1] - k[0] < (120 + gap) * FRAME && k[1] - k[0] >= 120 * FRAME),
        "a key frame every two seconds, not {keys:?}"
    );
    assert_eq!(keys.len() as i64, 1 + at.last().unwrap() / 120);
    assert!(times.iter().all(|t| t.0 <= t.1), "nothing is shown before it is decoded");
    assert!(times.windows(2).all(|t| t[0].0 < t[1].0), "decode times must increase");
    let mut shown: Vec<_> = times.iter().map(|t| t.1).collect();
    shown.sort_unstable();
    assert!(shown.iter().zip(at).all(|(t, at)| *t == at * FRAME), "{:?}", &shown[..8]);

    let bytes: usize = sizes.iter().sum();
    println!("    {} bytes per frame", bytes / sizes.len());

    let snapshot = ring.snapshot(ring.last_video_dts(), 60).unwrap();
    let format = encoder.format().unwrap();
    let movie = Movie { video: format, audio: &[], frame_ticks: FRAME, created: 0, title: "Test" };
    let mut file = header(&movie, &snapshot).unwrap();
    snapshot
        .for_each_block(None, |block| {
            file.extend_from_slice(block);
            Ok(())
        })
        .unwrap();
    if let Some(folder) = std::env::var_os("LATCH_KEEP") {
        let name = format!("{backend:?}-{codec:?}{}{name}.mp4", if ten_bit { "10" } else { "" });
        std::fs::write(std::path::Path::new(&folder).join(name), file).unwrap();
    }
}

fn every_codec(backend: Backend) {
    let _turn = turn();
    let steady: Vec<_> = (0..300).collect();
    // One second of motion, eight with a frame every half second, one of motion.
    let quiet: Vec<_> = (0..60).chain((60..540).step_by(30)).chain(540..600).collect();
    for (at, name) in [(&steady, ""), (&quiet, "-quiet")] {
        run(backend, VideoCodec::Av1, false, 80, at, name);
        run(backend, VideoCodec::Av1, true, 80, at, name);
        run(backend, VideoCodec::Hevc, false, 25, at, name);
        run(backend, VideoCodec::Hevc, true, 25, at, name);
        run(backend, VideoCodec::H264, false, 25, at, name);
    }
}

#[test]
#[ignore = "needs a supported GPU"]
fn the_preferred_backend_produces_playable_clips() {
    every_codec(backends(device().0)[0]);
}

#[test]
#[ignore = "needs a supported GPU"]
fn the_generic_backend_produces_playable_clips() {
    every_codec(Backend::MediaFoundation);
}

/// The clocks inside drivers cannot count every frame rate exactly.
fn every_rate(backend: Backend) {
    let _turn = turn();
    let (_, device, _) = device();
    for fps in [24, 90, 144, 165, 240] {
        let codec = VideoCodec::Hevc;
        let settings =
            Settings { codec, width: 640, height: 360, fps, ten_bit: false, quantiser: 30 };
        let mut encoder = backend.open(&device, &settings).unwrap();
        let mut times = Vec::new();
        let mut store = |e: latch_encode::Encoded<'_>| {
            times.push((e.dts, e.dts + e.composition_offset as i64));
        };
        let frames = fps as i64 * 7;
        let mut surface = 0;
        for n in 0..frames {
            // Without a free one the last picture is repeated, like in the recorder.
            surface = encoder.free_surface().unwrap_or(surface);
            encoder.encode(surface, n * TICKS_PER_SECOND / fps as i64, &mut store).unwrap();
        }
        encoder.flush(&mut store).unwrap();
        assert_eq!(times.len() as i64, frames, "{fps}");
        let late = times.iter().filter(|t| t.0 > t.1).count();
        assert_eq!(late, 0, "frames at {fps} fps are shown before they are decoded");
        assert!(times.windows(2).all(|t| t[0].0 < t[1].0), "decode times at {fps} fps");
    }
}

#[test]
#[ignore = "needs a supported GPU"]
fn the_preferred_backend_keeps_time_at_every_rate() {
    every_rate(backends(device().0)[0]);
}

#[test]
#[ignore = "needs a supported GPU"]
fn the_generic_backend_keeps_time_at_every_rate() {
    every_rate(Backend::MediaFoundation);
}
