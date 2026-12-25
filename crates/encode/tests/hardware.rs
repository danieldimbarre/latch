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
    Graphics::{
        Direct3D::*,
        Direct3D11::*,
        Dxgi::{Common::*, *},
    },
};

/// The encoder that Intel registers in Windows crashes when a process runs two
/// at once, so the tests take turns.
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

/// A picture of `size` in one of the input formats, and its bytes per row. It
/// shows a grid without colour that moves four pixels per frame.
fn grid(format: DXGI_FORMAT, (width, height): (u32, u32), n: u32) -> (Vec<u8>, u32) {
    let luma = |i: u32| if (i % width + n * 4) / 64 % 2 == i / width / 64 % 2 { 60 } else { 180 };
    let pixels = 0..width * height;
    let planes = || pixels.clone().map(luma).chain((0..width * height / 2).map(|_| 128));
    match format {
        DXGI_FORMAT_NV12 => (planes().collect(), width),
        DXGI_FORMAT_P010 => (planes().flat_map(|v| [0, v]).collect(), width * 2),
        DXGI_FORMAT_AYUV => (pixels.flat_map(|i| [128, 128, luma(i), 255]).collect(), width * 4),
        DXGI_FORMAT_B8G8R8A8_UNORM => {
            (pixels.flat_map(|i| [luma(i), luma(i), luma(i), 255]).collect(), width * 4)
        }
        DXGI_FORMAT_Y410 => {
            let pixel = |i| (3 << 30 | 512 << 20 | (luma(i) as u32) << 12 | 512).to_le_bytes();
            (pixels.flat_map(pixel).collect(), width * 4)
        }
        other => panic!("unexpected format {other:?}"),
    }
}

/// Encodes one frame at each of `at`, counted in frames.
fn run(backend: Backend, settings: Settings, at: &[i64], name: &str) {
    let (_, device, context) = device();
    let (codec, size) = (settings.codec, (settings.width, settings.height));
    let mut encoder = match backend.open(&device, &settings) {
        Ok(encoder) => encoder,
        // Drivers may leave codecs out of Media Foundation. Through their own
        // runtime every codec must open.
        Err(e) if backend == Backend::MediaFoundation => {
            return println!("Media Foundation, {codec:?}: {e}");
        }
        Err(e) => panic!("{backend:?}, {codec:?}: {e}"),
    };
    println!("{}", encoder.describe());
    let format = encoder.input_format();
    if matches!(backend, Backend::Vpl | Backend::Nvenc) {
        assert_eq!(format, settings.input_format(), "{codec:?}");
    }
    // The grid looks the same after 32 frames.
    let pictures: Vec<_> = (0..32).map(|n| grid(format, size, n)).collect();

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
    for (n, at) in at.iter().enumerate() {
        let (picture, pitch) = &pictures[n % pictures.len()];
        let surface = encoder.free_surface().expect("the pool is too small");
        unsafe {
            let target = &encoder.surfaces()[surface];
            context.UpdateSubresource(target, 0, None, picture.as_ptr().cast(), *pitch, 0);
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
        .for_each_piece(None, |block| {
            file.extend_from_slice(block);
            Ok(())
        })
        .unwrap();
    if let Some(folder) = std::env::var_os("LATCH_KEEP") {
        let bits = if settings.ten_bit { "10" } else { "" };
        let colour = if settings.full_colour { "-444" } else { "" };
        let name = format!("{backend:?}-{codec:?}{bits}{colour}{name}.mp4");
        std::fs::write(std::path::Path::new(&folder).join(name), file).unwrap();
    }
}

fn every_codec(backend: Backend) {
    let _turn = turn();
    let steady: Vec<_> = (0..300).collect();
    // One second of motion, eight with a frame every half second, one of motion.
    let quiet: Vec<_> = (0..60).chain((60..540).step_by(30)).chain(540..600).collect();
    for (at, name) in [(&steady, ""), (&quiet, "-quiet")] {
        for (codec, ten_bit, full_colour, quantiser) in [
            (VideoCodec::Av1, false, false, 80),
            (VideoCodec::Av1, true, false, 80),
            (VideoCodec::Hevc, false, false, 25),
            (VideoCodec::Hevc, true, false, 25),
            (VideoCodec::Hevc, false, true, 25),
            (VideoCodec::Hevc, true, true, 25),
            (VideoCodec::H264, false, false, 25),
        ] {
            let missing = match backend {
                Backend::Intel => codec != VideoCodec::Hevc,
                Backend::Vpl => false,
                Backend::Nvenc => ten_bit && full_colour,
                Backend::MediaFoundation => full_colour,
            };
            if !missing {
                let (width, height, fps) = (1280, 720, FPS);
                let settings =
                    Settings { codec, width, height, fps, ten_bit, full_colour, quantiser };
                run(backend, settings, at, name);
            }
        }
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

#[test]
#[ignore = "needs an Intel Arc of the B series"]
fn the_intel_driver_produces_playable_clips() {
    every_codec(Backend::Intel);
}

/// The clocks inside drivers cannot count every frame rate exactly.
fn every_rate(backend: Backend) {
    let _turn = turn();
    let (_, device, _) = device();
    for fps in [24, 90, 144, 165, 240] {
        let (codec, width, height) = (VideoCodec::Hevc, 640, 360);
        let (ten_bit, full_colour) = (false, false);
        let settings = Settings { codec, width, height, fps, ten_bit, full_colour, quantiser: 30 };
        let mut encoder = backend.open(&device, &settings).unwrap();
        let mut times = Vec::new();
        let mut store = |e: latch_encode::Encoded<'_>| {
            times.push((e.dts, e.dts + e.composition_offset as i64));
        };
        let frames = fps as i64 * 7;
        let mut surface = 0;
        for n in 0..frames {
            // Without a free surface the last picture is repeated.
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

#[test]
#[ignore = "needs an Intel Arc of the B series"]
fn the_intel_driver_keeps_time_at_every_rate() {
    every_rate(Backend::Intel);
}

/// The frames of the encoders for Intel GPUs come back as they were.
#[test]
#[ignore = "needs an Intel GPU, for the encoder without oneVPL one of the B series"]
fn decoded_pictures_are_right() {
    let _turn = turn();
    let (_, device, _) = device();
    let (codec, fps, quantiser) = (VideoCodec::Hevc, 60, 21);
    for (ten_bit, full_colour) in [(false, true), (true, true), (false, false), (true, false)] {
        let (width, height) = (1920, 1080);
        let settings = Settings { codec, width, height, fps, ten_bit, full_colour, quantiser };
        // Neither side is a multiple of eight.
        let odd = Settings { width: 1100, height: 1050, ..settings };
        let coarse = Settings { quantiser: 32, ..odd };
        for (backend, settings) in
            [(Backend::Vpl, odd), (Backend::Intel, settings), (Backend::Intel, coarse)]
        {
            let error = latch_encode::check(backend, &device, &settings)
                .unwrap_or_else(|e| panic!("{backend:?}, {settings:?}: {e}"));
            println!("{backend:?}, {settings:?}: {error:.1}");
        }
    }
}
