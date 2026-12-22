//! Turns a frozen replay into an MP4 file.
//!
//! The ring already stores samples the way an `mdat` box does, so the only work
//! left is the sample table. [`header`] returns everything that precedes the
//! sample data, padded to a page. A caller can therefore write the ring blocks
//! after it with unbuffered I/O, without copying or evicting the file cache
//! that a running game depends on.

pub mod bitstream;

use latch_core::{
    media::{AudioFormat, TICKS_PER_SECOND, VideoCodec, VideoFormat},
    ring::{PAGE, Sample, Snapshot},
};

/// Clock of the movie and of the video track.
const VIDEO_SCALE: i64 = 90_000;
/// Seconds between 1904, the MP4 epoch, and 1970.
const MP4_EPOCH: u64 = 2_082_844_800;

pub struct Movie<'a> {
    pub video: &'a VideoFormat,
    /// Audio tracks 1.. of the snapshot, in order.
    pub audio: &'a [AudioFormat],
    /// Nominal duration of a video frame in session ticks.
    pub frame_ticks: i64,
    /// Seconds since 1970.
    pub created: u64,
    pub title: &'a str,
}

/// Boxes are written front to back; sizes are patched when a box is closed.
#[derive(Default)]
struct Boxes(Vec<u8>);

impl Boxes {
    fn put(&mut self, bytes: &[u8]) -> &mut Self {
        self.0.extend_from_slice(bytes);
        self
    }

    fn u16(&mut self, value: u16) -> &mut Self {
        self.put(&value.to_be_bytes())
    }

    fn u32(&mut self, value: u32) -> &mut Self {
        self.put(&value.to_be_bytes())
    }

    fn u64(&mut self, value: u64) -> &mut Self {
        self.put(&value.to_be_bytes())
    }

    fn zeros(&mut self, count: usize) -> &mut Self {
        self.0.resize(self.0.len() + count, 0);
        self
    }

    fn nest(&mut self, kind: &[u8; 4], body: impl FnOnce(&mut Self)) -> &mut Self {
        let at = self.0.len();
        self.u32(0).put(kind);
        body(self);
        let size = (self.0.len() - at) as u32;
        self.0[at..at + 4].copy_from_slice(&size.to_be_bytes());
        self
    }

    /// A box that starts with a version and 24 bits of flags.
    fn full(
        &mut self,
        kind: &[u8; 4],
        version: u8,
        flags: u32,
        body: impl FnOnce(&mut Self),
    ) -> &mut Self {
        self.nest(kind, |b| {
            b.u32((version as u32) << 24 | flags);
            body(b);
        })
    }

    /// Run-length encodes `values` as `(count, value)` pairs.
    fn runs(&mut self, values: impl Iterator<Item = u32>) {
        let at = self.0.len();
        self.u32(0);
        let (mut entries, mut count, mut last) = (0u32, 0u32, None);
        for value in values {
            if last == Some(value) {
                count += 1;
                continue;
            }
            if let Some(last) = last {
                self.u32(count).u32(last);
                entries += 1;
            }
            (count, last) = (1, Some(value));
        }
        if let Some(last) = last {
            self.u32(count).u32(last);
            entries += 1;
        }
        self.0[at..at + 4].copy_from_slice(&entries.to_be_bytes());
    }
}

const MATRIX: [u32; 9] = [0x10000, 0, 0, 0, 0x10000, 0, 0, 0, 0x4000_0000];

/// One track, prepared for writing.
struct Track<'a> {
    samples: Vec<Sample>,
    scale: i64,
    /// Media units in front of the first presented sample.
    skip: i64,
    /// Session ticks by which the track starts after the video.
    delay: i64,
    /// Duration of the last sample, which has no successor to measure.
    last: i64,
    kind: Kind<'a>,
}

enum Kind<'a> {
    Video(&'a VideoFormat),
    Audio(&'a AudioFormat),
}

impl Track<'_> {
    fn units(&self, ticks: i64) -> i64 {
        (ticks as i128 * self.scale as i128 / TICKS_PER_SECOND as i128) as i64
    }

    /// Times relative to the first sample, in the clock of the track. Rounding
    /// absolute times instead of durations keeps errors from adding up.
    fn time(&self, i: usize) -> i64 {
        match self.samples.get(i) {
            Some(s) => self.units(s.dts - self.samples[0].dts),
            None => self.time(self.samples.len() - 1) + self.units(self.last),
        }
    }

    fn duration(&self) -> i64 {
        self.time(self.samples.len())
    }

    /// When the last picture disappears. Reordered frames are shown later than
    /// they are decoded, so this can be after [`Self::duration`].
    fn end(&self) -> i64 {
        let first = self.samples[0].dts;
        let shown = self.samples.iter().map(|s| s.dts + s.composition_offset as i64 - first);
        self.units(shown.max().unwrap_or(0)) + self.units(self.last)
    }

    /// Consecutive samples that are adjacent in the file: first sample, count.
    fn chunks(&self) -> Vec<(usize, u32)> {
        let mut chunks: Vec<(usize, u32)> = Vec::new();
        for (i, s) in self.samples.iter().enumerate() {
            let adjacent = i > 0
                && self.samples[i - 1].position + self.samples[i - 1].len as u64 == s.position;
            match chunks.last_mut() {
                Some(chunk) if adjacent => chunk.1 += 1,
                _ => chunks.push((i, 1)),
            }
        }
        chunks
    }
}

/// Everything in front of the sample data. Its length is a multiple of
/// [`PAGE`]; the blocks of `snapshot` follow it directly.
///
/// Returns `None` if there is no video or the codec headers are unusable.
pub fn header(movie: &Movie<'_>, snapshot: &Snapshot) -> Option<Vec<u8>> {
    let tracks = tracks(movie, snapshot)?;
    // The size of the sample table does not depend on the offsets in it, so a
    // first pass with dummy offsets gives the final layout.
    let wide = snapshot.len() > u32::MAX as u64 - (64 << 20);
    let mut head = Boxes::default();
    head.nest(b"ftyp", |b| {
        b.put(b"isom").u32(512).put(b"isomiso2iso6mp41");
        b.put(match movie.video.codec {
            VideoCodec::Av1 => b"av01",
            VideoCodec::Hevc => b"hvc1",
            VideoCodec::H264 => b"avc1",
        });
    });
    let moov = moov(movie, &tracks, 0, wide)?.len();
    let mdat = if wide { 16 } else { 8 };
    let used = head.0.len() + moov + mdat;
    let mut pad = used.next_multiple_of(PAGE) - used;
    if (1..8).contains(&pad) {
        pad += PAGE;
    }
    let data = (used + pad) as u64;
    // Offsets in the ring are relative to `snapshot.base`.
    let shift = data.wrapping_sub(snapshot.base);
    head.put(&self::moov(movie, &tracks, shift, wide)?);
    if pad > 0 {
        head.nest(b"free", |b| {
            b.zeros(pad - 8);
        });
    }
    if wide {
        head.u32(1).put(b"mdat").u64(16 + snapshot.len());
    } else {
        head.u32((8 + snapshot.len()) as u32).put(b"mdat");
    }
    debug_assert_eq!(head.0.len() as u64, data);
    Some(head.0)
}

fn tracks<'a>(movie: &Movie<'a>, snapshot: &Snapshot) -> Option<Vec<Track<'a>>> {
    let of = |track: usize| -> Vec<Sample> {
        snapshot.samples.iter().filter(|s| s.track as usize == track).copied().collect()
    };
    let samples = of(0);
    let first = samples.first()?;
    let shown = first.dts + first.composition_offset as i64;
    let mut video = Track {
        scale: VIDEO_SCALE,
        skip: 0,
        delay: 0,
        last: movie.frame_ticks,
        kind: Kind::Video(movie.video),
        samples,
    };
    video.skip = video.units(shown - video.samples[0].dts);
    let mut tracks = vec![video];
    for (i, format) in movie.audio.iter().enumerate() {
        let samples = of(i + 1);
        let Some(first) = samples.first() else { continue };
        let ahead = shown - first.dts;
        let mut track = Track {
            scale: format.sample_rate as i64,
            skip: 0,
            delay: (-ahead).max(0),
            last: 1024 * TICKS_PER_SECOND / format.sample_rate as i64,
            kind: Kind::Audio(format),
            samples,
        };
        track.skip = track.units(ahead.max(0));
        tracks.push(track);
    }
    Some(tracks)
}

fn moov(movie: &Movie<'_>, tracks: &[Track<'_>], shift: u64, wide: bool) -> Option<Vec<u8>> {
    let created = movie.created + MP4_EPOCH;
    let shown = |t: &Track| {
        (t.end() - t.skip) * VIDEO_SCALE / t.scale + t.delay * VIDEO_SCALE / TICKS_PER_SECOND
    };
    let longest = tracks.iter().map(shown).max()? as u64;
    let entries: Vec<_> = tracks.iter().map(|t| sample_entry(&t.kind)).collect::<Option<_>>()?;
    let mut out = Boxes::default();
    out.nest(b"moov", |b| {
        b.full(b"mvhd", 1, 0, |b| {
            b.u64(created).u64(created).u32(VIDEO_SCALE as u32).u64(longest);
            b.u32(0x10000).u16(0x100).zeros(10);
            MATRIX.iter().for_each(|v| {
                b.u32(*v);
            });
            b.zeros(24).u32(tracks.len() as u32 + 1);
        });
        for (i, (track, entry)) in tracks.iter().zip(&entries).enumerate() {
            trak(b, track, entry, i, created, shown(track), shift, wide);
        }
        b.nest(b"udta", |b| {
            b.full(b"meta", 0, 0, |b| {
                b.full(b"hdlr", 0, 0, |b| {
                    b.u32(0).put(b"mdirappl").zeros(9);
                });
                b.nest(b"ilst", |b| {
                    for (kind, text) in [(b"\xa9nam", movie.title), (b"\xa9too", "Latch")] {
                        b.nest(kind, |b| {
                            b.nest(b"data", |b| {
                                b.u32(1).u32(0).put(text.as_bytes());
                            });
                        });
                    }
                });
            });
        });
    });
    Some(out.0)
}

#[allow(clippy::too_many_arguments)]
fn trak(
    b: &mut Boxes,
    track: &Track<'_>,
    entry: &[u8],
    index: usize,
    created: u64,
    shown: i64,
    shift: u64,
    wide: bool,
) {
    let (audio, name) = match &track.kind {
        Kind::Video(_) => (false, "Video"),
        Kind::Audio(format) => (true, format.name.as_str()),
    };
    b.nest(b"trak", |b| {
        // Simple players mix every enabled audio track. Only the first one is
        // enabled, the others are alternatives in the same group.
        let enabled = index <= 1;
        b.full(b"tkhd", 1, 2 | enabled as u32, |b| {
            b.u64(created).u64(created).u32(index as u32 + 1).u32(0).u64(shown as u64);
            b.zeros(8).u16(0).u16(audio as u16);
            b.u16(if audio { 0x100 } else { 0 }).u16(0);
            MATRIX.iter().for_each(|v| {
                b.u32(*v);
            });
            match &track.kind {
                Kind::Video(v) => b.u32(v.width << 16).u32(v.height << 16),
                Kind::Audio(_) => b.zeros(8),
            };
        });
        b.nest(b"edts", |b| {
            b.full(b"elst", 1, 0, |b| {
                let delay = track.delay * VIDEO_SCALE / TICKS_PER_SECOND;
                b.u32(1 + (delay > 0) as u32);
                if delay > 0 {
                    b.u64(delay as u64).u64(u64::MAX).u32(0x10000);
                }
                b.u64((shown - delay) as u64).u64(track.skip as u64).u32(0x10000);
            });
        });
        b.nest(b"mdia", |b| {
            b.full(b"mdhd", 1, 0, |b| {
                b.u64(created).u64(created).u32(track.scale as u32).u64(track.duration() as u64);
                // Undetermined language, packed as three five-bit letters.
                b.u16(0x55c4).u16(0);
            });
            b.full(b"hdlr", 0, 0, |b| {
                b.u32(0).put(if audio { b"soun" } else { b"vide" }).zeros(12);
                b.put(name.as_bytes()).put(&[0]);
            });
            b.nest(b"minf", |b| {
                if audio {
                    b.full(b"smhd", 0, 0, |b| {
                        b.zeros(4);
                    });
                } else {
                    b.full(b"vmhd", 0, 1, |b| {
                        b.zeros(8);
                    });
                }
                b.nest(b"dinf", |b| {
                    b.full(b"dref", 0, 0, |b| {
                        b.u32(1).full(b"url ", 0, 1, |_| {});
                    });
                });
                b.nest(b"stbl", |b| stbl(b, track, entry, shift, wide));
            });
        });
        b.nest(b"udta", |b| {
            b.nest(b"name", |b| {
                b.put(name.as_bytes());
            });
        });
    });
}

fn stbl(b: &mut Boxes, track: &Track<'_>, entry: &[u8], shift: u64, wide: bool) {
    let samples = &track.samples;
    b.full(b"stsd", 0, 0, |b| {
        b.u32(1).put(entry);
    });
    b.full(b"stts", 0, 0, |b| {
        b.runs((0..samples.len()).map(|i| (track.time(i + 1) - track.time(i)) as u32));
    });
    if samples.iter().any(|s| s.composition_offset != 0) {
        b.full(b"ctts", 0, 0, |b| {
            b.runs(samples.iter().map(|s| track.units(s.composition_offset as i64) as u32));
        });
    }
    if matches!(track.kind, Kind::Video(_)) {
        b.full(b"stss", 0, 0, |b| {
            b.u32(samples.iter().filter(|s| s.key).count() as u32);
            for (i, _) in samples.iter().enumerate().filter(|(_, s)| s.key) {
                b.u32(i as u32 + 1);
            }
        });
    }
    let chunks = track.chunks();
    b.full(b"stsc", 0, 0, |b| {
        let at = b.0.len();
        b.u32(0);
        let (mut entries, mut last) = (0u32, 0);
        for (i, (_, count)) in chunks.iter().enumerate() {
            if *count != last {
                b.u32(i as u32 + 1).u32(*count).u32(1);
                (entries, last) = (entries + 1, *count);
            }
        }
        b.0[at..at + 4].copy_from_slice(&entries.to_be_bytes());
    });
    b.full(b"stsz", 0, 0, |b| {
        b.u32(0).u32(samples.len() as u32);
        samples.iter().for_each(|s| {
            b.u32(s.len);
        });
    });
    let offsets = chunks.iter().map(|(first, _)| samples[*first].position.wrapping_add(shift));
    b.full(if wide { b"co64" } else { b"stco" }, 0, 0, |b| {
        b.u32(chunks.len() as u32);
        for offset in offsets {
            if wide {
                b.u64(offset);
            } else {
                b.u32(offset as u32);
            }
        }
    });
    if matches!(track.kind, Kind::Audio(_)) {
        // An AAC decoder needs the previous frame before its output is right.
        b.full(b"sgpd", 1, 0, |b| {
            b.put(b"roll").u32(2).u32(1).u16(-1i16 as u16);
        });
        b.full(b"sbgp", 0, 0, |b| {
            b.put(b"roll").u32(1).u32(samples.len() as u32).u32(1);
        });
    }
}

fn sample_entry(kind: &Kind<'_>) -> Option<Vec<u8>> {
    let mut b = Boxes::default();
    match kind {
        Kind::Video(v) => {
            let (entry, config, body) = match v.codec {
                VideoCodec::Av1 => {
                    (b"av01", b"av1C", bitstream::av1_config(&v.headers, v.ten_bit)?)
                }
                VideoCodec::Hevc => {
                    (b"hvc1", b"hvcC", bitstream::hevc_config(&v.headers, v.ten_bit)?)
                }
                VideoCodec::H264 => (b"avc1", b"avcC", bitstream::h264_config(&v.headers)?),
            };
            b.nest(entry, |b| {
                b.zeros(6).u16(1).zeros(16).u16(v.width as u16).u16(v.height as u16);
                b.u32(0x48_0000).u32(0x48_0000).u32(0).u16(1).zeros(32).u16(24).u16(0xffff);
                b.nest(config, |b| {
                    b.put(&body);
                });
                // BT.709, limited range.
                b.nest(b"colr", |b| {
                    b.put(b"nclx").u16(1).u16(1).u16(1).put(&[0]);
                });
                b.nest(b"pasp", |b| {
                    b.u32(1).u32(1);
                });
            });
        }
        Kind::Audio(a) => {
            b.nest(b"mp4a", |b| {
                b.zeros(6).u16(1).zeros(8).u16(a.channels).u16(16).u32(0).u32(a.sample_rate << 16);
                b.full(b"esds", 0, 0, |b| {
                    // Descriptor sizes stay below 128, so one length byte is enough.
                    let config = a.specific_config.len() as u8;
                    b.put(&[3, 23 + config]).u16(0).put(&[0]);
                    b.put(&[4, 15 + config, 0x40, 0x15, 0, 0, 0]).u32(a.bitrate).u32(a.bitrate);
                    b.put(&[5, config]).put(&a.specific_config);
                    b.put(&[6, 1, 2]);
                });
            });
        }
    }
    Some(b.0)
}
