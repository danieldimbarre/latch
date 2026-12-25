//! Reads the written file back the way a player does and compares every sample
//! with what went into the ring.

use latch_core::{
    media::{
        AudioFormat, Packet, TICKS_PER_AUDIO_SAMPLE, TICKS_PER_SECOND, VideoCodec, VideoFormat,
    },
    ring::{Limits, PAGE, Ring, Sample, Snapshot},
};
use latch_mux::{Movie, header};

const FRAME: i64 = TICKS_PER_SECOND / 60;

fn payload(track: u8, n: i64) -> Vec<u8> {
    let len = if track == 0 { 3000 + n as usize * 37 % 5000 } else { 200 + n as usize % 60 };
    (0..len).map(|i| (track as usize * 101 + n as usize * 31 + i * 7) as u8).collect()
}

/// Video and one audio track. Audio runs ahead, as when B-frames delay video.
fn record(frames: i64) -> Snapshot {
    let mut ring = Ring::new(Limits { seconds: 10, max_bytes: u64::MAX }, 0, false);
    let mut audio = 0;
    for n in 0..frames {
        let dts = n * FRAME;
        while audio * 1024 * TICKS_PER_AUDIO_SAMPLE <= dts + TICKS_PER_SECOND / 10 {
            let data = payload(1, audio);
            let dts = audio * 1024 * TICKS_PER_AUDIO_SAMPLE;
            ring.push(Packet { track: 1, key: true, dts, composition_offset: 0, data: &data });
            audio += 1;
        }
        let data = payload(0, n);
        ring.push(Packet { track: 0, key: n % 120 == 0, dts, composition_offset: 0, data: &data });
    }
    ring.snapshot(ring.last_video_dts(), 10).unwrap()
}

/// The body of the box at `path`, with the first match on every level.
fn find<'a>(data: &'a [u8], path: &[&[u8; 4]]) -> &'a [u8] {
    let mut at = 0;
    while at + 8 <= data.len() {
        let size = u32::from_be_bytes(data[at..at + 4].try_into().unwrap()) as usize;
        if &data[at + 4..at + 8] == path[0] {
            let body = &data[at + 8..at + size];
            return if path.len() == 1 { body } else { find(body, &path[1..]) };
        }
        at += size.max(8);
    }
    panic!("box {:?} not found", std::str::from_utf8(path[0]));
}

fn words(body: &[u8]) -> Vec<u32> {
    body.as_chunks().0.iter().map(|c| u32::from_be_bytes(*c)).collect()
}

/// Expands the sample tables into the file range of every sample. A `wide` file
/// has offsets of 64 bits.
fn samples(stbl: &[u8], wide: bool) -> Vec<(u64, u32)> {
    let sizes = words(find(stbl, &[b"stsz"]));
    let table = find(stbl, &[if wide { b"co64" } else { b"stco" }]);
    let offsets: Vec<u64> = if wide {
        table[8..].as_chunks().0.iter().map(|c| u64::from_be_bytes(*c)).collect()
    } else {
        words(&table[8..]).into_iter().map(u64::from).collect()
    };
    assert_eq!(offsets.len(), words(table)[1] as usize);
    let runs = words(find(stbl, &[b"stsc"]));
    let mut out = Vec::new();
    for (chunk, mut at) in (1..).zip(offsets) {
        let run = runs[2..].as_chunks::<3>().0.iter().rfind(|r| r[0] <= chunk).unwrap();
        for _ in 0..run[1] {
            let len = sizes[3 + out.len()];
            out.push((at, len));
            at += len as u64;
        }
    }
    assert_eq!(out.len() as u32, sizes[2]);
    out
}

/// The tracks of a file with one video and one audio track.
fn traks(file: &[u8]) -> [&[u8]; 2] {
    let moov = find(file, &[b"moov"]);
    let video = find(moov, &[b"trak"]);
    let after = moov.windows(4).position(|w| w == b"trak").unwrap() + 4 + video.len();
    [video, find(&moov[after..], &[b"trak"])]
}

fn av1() -> VideoFormat {
    VideoFormat {
        codec: VideoCodec::Av1,
        width: 1920,
        height: 1080,
        ten_bit: false,
        full_colour: false,
        headers: vec![0x0a, 6, 0, 0, 0, 0x4a, 0, 0],
    }
}

fn aac() -> AudioFormat {
    AudioFormat {
        name: "Microfone".into(),
        sample_rate: 48_000,
        channels: 2,
        bitrate: 160_000,
        specific_config: vec![0x11, 0x90],
    }
}

#[test]
fn every_sample_is_where_the_tables_say() {
    let (video, audio) = (av1(), [aac()]);
    let snapshot = record(1500);
    let movie =
        Movie { video: &video, audio: &audio, frame_ticks: FRAME, created: 0, title: "Teste" };
    let mut file = header(&movie, &snapshot).unwrap();
    assert_eq!(file.len() % PAGE, 0);
    let start = file.len();
    snapshot
        .for_each_piece(None, |block| {
            file.extend_from_slice(block);
            Ok(())
        })
        .unwrap();
    file.truncate(start + snapshot.len() as usize);

    let traks = traks(&file);
    for (track, trak) in (0u8..).zip(traks) {
        let table = samples(find(trak, &[b"mdia", b"minf", b"stbl"]), false);
        let source: Vec<_> = snapshot.samples.iter().filter(|s| s.track == track).collect();
        assert_eq!(table.len(), source.len());
        for ((at, len), sample) in table.into_iter().zip(source) {
            let unit = if track == 0 { FRAME } else { 1024 * TICKS_PER_AUDIO_SAMPLE };
            let data = &file[at as usize..][..len as usize];
            assert_eq!(data, payload(track, sample.dts / unit));
        }
    }

    // The audio edit list removes exactly the lead-in before the first frame.
    let elst = find(traks[1], &[b"edts", b"elst"]);
    let skip = i64::from_be_bytes(elst[16..24].try_into().unwrap());
    let first = snapshot.samples.iter().find(|s| s.track == 1).unwrap().dts;
    assert_eq!(skip, (snapshot.start - first) / TICKS_PER_AUDIO_SAMPLE);
    assert!(skip >= 1024, "the decoder has no frame to settle on");
}

/// A header is made without the data, so only the numbers have to be this large.
#[test]
fn a_clip_above_4_gb_has_offsets_that_fit() {
    let (video, audio) = (av1(), [aac()]);
    let mut snapshot = record(1500);
    // As if several gigabytes lay between the two halves of the clip.
    let (middle, more) = (snapshot.samples.len() / 2, 6 << 30);
    snapshot.samples[middle..].iter_mut().for_each(|s| s.position += more);
    snapshot.end += more;
    let movie =
        Movie { video: &video, audio: &audio, frame_ticks: FRAME, created: 0, title: "Teste" };
    let head = header(&movie, &snapshot).unwrap();

    // A size of one means that the real one follows the name.
    let mdat = head.last_chunk::<16>().unwrap();
    assert_eq!(mdat[..8], *b"\0\0\0\x01mdat");
    assert_eq!(mdat[8..], (16 + snapshot.len()).to_be_bytes());

    for (track, trak) in (0u8..).zip(traks(&head)) {
        let table = samples(find(trak, &[b"mdia", b"minf", b"stbl"]), true);
        let source = snapshot.samples.iter().filter(|s| s.track == track);
        let place = |s: &Sample| s.position - snapshot.base + head.len() as u64;
        assert!(source.map(|s| (place(s), s.len)).eq(table));
    }
}

#[test]
fn reordered_frames_are_all_shown() {
    let video = av1();
    let mut ring = Ring::new(Limits { seconds: 10, max_bytes: u64::MAX }, 0, false);
    // Decoding order of a key frame and two groups with three B-frames each.
    for (n, shown) in [0, 4, 2, 1, 3, 8, 6, 5, 7].into_iter().enumerate() {
        let dts = (n as i64 - 2) * FRAME;
        let composition_offset = (shown * FRAME - dts) as i32;
        ring.push(Packet { track: 0, key: n == 0, dts, composition_offset, data: &[n as u8; 50] });
    }
    let snapshot = ring.snapshot(ring.last_video_dts(), 10).unwrap();
    let movie = Movie { video: &video, audio: &[], frame_ticks: FRAME, created: 0, title: "" };
    let file = header(&movie, &snapshot).unwrap();
    let moov = find(&file, &[b"moov"]);
    let shown = u64::from_be_bytes(find(moov, &[b"mvhd"])[24..32].try_into().unwrap());
    let scale = u32::from_be_bytes(find(moov, &[b"mvhd"])[20..24].try_into().unwrap());
    assert_eq!(shown, 9 * scale as u64 / 60);
}
