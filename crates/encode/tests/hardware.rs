//! Runs the real encoder. `cargo test -p latch-encode -- --ignored`
//!
//! Set `LATCH_KEEP` to a folder to keep the clips and look at them.

use latch_core::{
    media::{Packet, TICKS_PER_SECOND, VideoCodec},
    ring::{Limits, Ring},
};
use latch_encode::{Settings, open};
use latch_mux::{Movie, header};
use windows::Win32::{
    Foundation::HMODULE,
    Graphics::{Direct3D::*, Direct3D11::*, Dxgi::*},
};

const FPS: u32 = 60;
const FRAME: i64 = TICKS_PER_SECOND / FPS as i64;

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

fn run(codec: VideoCodec, ten_bit: bool, quantiser: u16) {
    let (vendor, device, context) = device();
    let (width, height) = (1280u32, 720u32);
    let settings = Settings { codec, width, height, fps: FPS, ten_bit, quantiser };
    let mut encoder = open(vendor, &device, &settings).unwrap();
    println!("{}", encoder.describe());

    let mut ring = Ring::new(Limits { seconds: 60, max_bytes: u64::MAX }, 0, false);
    let mut times = Vec::new();
    let mut keys = 0;
    let mut store = |e: latch_encode::Encoded<'_>| {
        times.push((e.dts, e.dts + e.composition_offset as i64));
        keys += e.key as usize;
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
    for n in 0..300 {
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
        encoder.encode(surface, n as i64 * FRAME, &mut store).unwrap();
    }
    encoder.flush(&mut store).unwrap();

    assert_eq!(times.len(), 300);
    assert_eq!(keys, 3, "a key frame every two seconds");
    assert!(times.windows(2).all(|t| t[0].0 < t[1].0), "decode times must increase");
    let mut shown: Vec<_> = times.iter().map(|t| t.1).collect();
    shown.sort_unstable();
    assert!(shown.iter().enumerate().all(|(n, t)| *t == n as i64 * FRAME), "{:?}", &shown[..8]);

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
        let name = format!("{codec:?}{}.mp4", if ten_bit { "10" } else { "" });
        std::fs::write(std::path::Path::new(&folder).join(name), file).unwrap();
    }
}

#[test]
#[ignore = "needs a supported GPU"]
fn every_codec_produces_a_playable_clip() {
    run(VideoCodec::Av1, false, 80);
    run(VideoCodec::Av1, true, 80);
    run(VideoCodec::Hevc, false, 25);
    run(VideoCodec::Hevc, true, 25);
    run(VideoCodec::H264, false, 25);
}
