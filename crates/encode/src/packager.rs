//! What every backend does around the driver: decide when a key frame is due,
//! keep decode times and turn driver output into MP4 samples.

use std::collections::VecDeque;

use latch_core::{
    media::{TICKS_PER_SECOND, VideoCodec, VideoFormat},
    ring::GAP,
};
use latch_mux::bitstream;

use crate::{Encoded, Settings, Sink};

/// Time from one key frame to the next.
pub const GOP_SECONDS: u32 = 2;
/// With B-frames, a frame can be decoded up to this many places later than it is
/// shown. The first of three needs the middle one, which needs the next P-frame.
const REORDER: i64 = 2;

pub struct Packager {
    codec: VideoCodec,
    ten_bit: bool,
    full_colour: bool,
    size: (u32, u32),
    /// Nominal duration of a frame in session ticks.
    frame_ticks: i64,
    /// Places that a frame can be late.
    reorder: i64,
    /// Decode times of the packets to come, unused for AV1. Drivers derive them
    /// from the frame rate, which is wrong when frames are skipped.
    decode_times: VecDeque<i64>,
    /// When each frame that the driver still holds is shown.
    held: Vec<i64>,
    /// When the last key frame that came out is shown.
    last_key: i64,
    /// When the newest frame that was passed on is shown. Without one only a key
    /// frame is.
    newest: Option<i64>,
    started: bool,
    /// Time of the last key frame that was asked for.
    key_at: Option<i64>,
    format: Option<VideoFormat>,
    scratch: Vec<u8>,
}

impl Packager {
    pub fn new(settings: &Settings) -> Self {
        Self {
            codec: settings.codec,
            ten_bit: settings.ten_bit,
            full_colour: settings.full_colour,
            size: (settings.width, settings.height),
            frame_ticks: TICKS_PER_SECOND / settings.fps as i64,
            reorder: REORDER,
            decode_times: VecDeque::new(),
            held: Vec::new(),
            last_key: i64::MIN,
            newest: None,
            started: false,
            key_at: None,
            format: None,
            scratch: Vec::new(),
        }
    }

    /// For an encoder without B-frames: every frame is shown when it is decoded.
    pub fn in_order(self) -> Self {
        Self { reorder: 0, ..self }
    }

    /// Notes a frame that goes to the driver. Returns whether it must become a
    /// key frame. Drivers count frames, but a still desktop has only a few per
    /// second. Clips can only start at a key frame, so time decides.
    pub fn submit(&mut self, pts: i64) -> bool {
        if self.codec != VideoCodec::Av1 {
            // A packet is decoded when the frame `reorder` places before it is
            // shown, so that every picture is ready in time. If that was before a
            // standstill, the replay would not notice the gap. So the times begin
            // again then. Frames that are still on their way keep theirs.
            let last = self.decode_times.back();
            if !self.started || last.is_some_and(|last| pts - last > GAP) {
                let keep = self.decode_times.len().saturating_sub(self.reorder as usize);
                self.decode_times.truncate(keep);
                let before = (1..=self.reorder).rev();
                self.decode_times.extend(before.map(|n| pts - n * self.frame_ticks));
            }
            self.decode_times.push_back(pts);
            self.held.push(pts);
        }
        self.started = true;
        let interval = GOP_SECONDS as i64 * TICKS_PER_SECOND;
        let due = self.key_at.is_none_or(|at| pts - at >= interval);
        if due {
            self.key_at = Some(pts);
        }
        due
    }

    /// Passes one access unit on, in the order the driver delivers them.
    pub fn deliver(&mut self, unit: &[u8], key: bool, pts: i64, sink: Sink<'_>) {
        self.held.retain(|at| *at != pts);
        if key && self.codec != VideoCodec::Av1 {
            // Some drivers drop frames and report no error. A decode time that
            // stays in the queue makes those of all later packets too early.
            // Frames older than the previous key frame will not come any more,
            // and after a standstill none from before it.
            let first = self.decode_times.front();
            let stood = first.is_some_and(|first| pts - first > GAP);
            let done = if stood { pts - 1 } else { self.last_key };
            let before = self.held.len();
            self.held.retain(|at| *at > done);
            let dropped = (before - self.held.len()).min(self.decode_times.len().saturating_sub(1));
            self.decode_times.drain(..dropped);
            self.last_key = pts;
        }
        let dts = match self.codec {
            // AV1 hides reordering inside temporal units.
            VideoCodec::Av1 => pts,
            _ => self.decode_times.pop_front().unwrap_or(pts),
        };
        // Its decode time can be one from before a standstill. Without a key frame
        // it would then end up in the replay of that time, so it stays out, and so
        // do all that may need it.
        let fits = key || self.newest.is_some_and(|newest| pts - newest <= GAP);
        self.newest = fits.then(|| self.newest.map_or(pts, |newest| newest.max(pts)));
        if !fits {
            return;
        }
        if key && self.format.is_none() {
            let headers = match self.codec {
                VideoCodec::Av1 => bitstream::av1_sequence_header(unit).unwrap_or(&[]).to_vec(),
                codec => bitstream::parameter_sets(codec, unit),
            };
            self.format = Some(VideoFormat {
                codec: self.codec,
                width: self.size.0,
                height: self.size.1,
                ten_bit: self.ten_bit,
                full_colour: self.full_colour,
                headers,
            });
        }
        let data = match self.codec {
            VideoCodec::Av1 => bitstream::av1_sample(unit),
            codec => {
                bitstream::annex_b_sample(codec, unit, &mut self.scratch);
                &self.scratch
            }
        };
        sink(Encoded { key, dts, composition_offset: (pts - dts) as i32, data });
    }

    pub fn format(&self) -> Option<&VideoFormat> {
        self.format.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SETTINGS: Settings = Settings {
        codec: VideoCodec::Hevc,
        width: 640,
        height: 360,
        fps: 60,
        ten_bit: false,
        full_colour: false,
        quantiser: 30,
    };

    #[test]
    fn without_b_frames_a_frame_is_shown_at_once() {
        let mut packager = Packager::new(&SETTINGS).in_order();
        // Two frames are on their way at once, and some are missing.
        let times = [0, 1, 2, 5, 6, 36, 66, 67].map(|n| n * TICKS_PER_SECOND / 60);
        let mut seen = Vec::new();
        let mut deliver = |packager: &mut Packager, pts| {
            packager.deliver(&[], pts == 0, pts, &mut |e| seen.push((e.dts, e.composition_offset)));
        };
        for (i, pts) in times.into_iter().enumerate() {
            packager.submit(pts);
            if i > 0 {
                deliver(&mut packager, times[i - 1]);
            }
        }
        deliver(&mut packager, times[7]);
        assert_eq!(seen, times.map(|pts| (pts, 0)));
    }

    /// The computer slept, or the program was stopped for a while.
    #[test]
    fn after_a_standstill_the_times_begin_again() {
        let frame = TICKS_PER_SECOND / 60;
        let hours = 8 * 3600 * TICKS_PER_SECOND;
        let shown = |n: i64| n * frame + if n < 30 { 0 } else { hours };
        // Without a frame that the driver drops, and with one.
        for dropped in [None, Some(10)] {
            let mut packager = Packager::new(&SETTINGS);
            let mut seen = Vec::new();
            for n in 0..60 {
                assert_eq!(packager.submit(shown(n)), n % 30 == 0);
                // Three frames are on their way all the time.
                if n >= 3 && dropped != Some(n - 3) {
                    packager.deliver(&[], n % 30 == 3, shown(n - 3), &mut |e| {
                        seen.push((n - 3, e.dts, e.composition_offset as i64));
                    });
                }
            }
            // One decode time too many is left until the standstill.
            let late = |n| REORDER + dropped.is_some_and(|at| at < n && n < 30) as i64;
            let right = (0..57).filter(|n| dropped != Some(*n));
            let right = right.map(|n| (n, shown(n) - late(n) * frame, late(n) * frame));
            assert!(seen.into_iter().eq(right), "{dropped:?}");
        }
    }

    /// A driver with three B-frames that makes key frames only when it wants to.
    #[test]
    fn a_frame_from_behind_a_standstill_waits_for_a_key_frame() {
        let mut packager = Packager::new(&SETTINGS);
        let frame = TICKS_PER_SECOND / 60;
        let shown = |n: i64| n * frame + if n < 32 { 0 } else { 600 * TICKS_PER_SECOND };
        // Four frames in the order in which they come out. All others are out
        // before a key frame. Frames 29 to 31 come behind the first one after the
        // standstill.
        let group = |n: i64| match n % 64 {
            0 => [n - 1, n - 2, n - 3, n],
            _ => [n, n - 2, n - 3, n - 1],
        };
        let (mut seen, mut last) = (Vec::new(), i64::MIN);
        for n in 0..=68 {
            packager.submit(shown(n));
            for n in group(n).into_iter().filter(|at| n % 4 == 0 && *at >= 0) {
                packager.deliver(&[], n % 64 == 0, shown(n), &mut |e| {
                    assert!(e.dts > last && (0..=5 * frame).contains(&(shown(n) - e.dts)));
                    last = e.dts;
                    seen.push(n);
                });
            }
        }
        let before = (4..=28).step_by(4).flat_map(group);
        assert!(seen.into_iter().eq([0].into_iter().chain(before).chain([64]).chain(group(68))));
    }

    /// A driver without B-frames that drops one frame.
    #[test]
    fn a_dropped_frame_does_not_delay_the_rest() {
        let mut packager = Packager::new(&SETTINGS);
        let frame = TICKS_PER_SECOND / 60;
        let mut delays = Vec::new();
        for n in 0..500 {
            let key = packager.submit(n * frame);
            if n == 50 {
                continue;
            }
            packager.deliver(&[], key, n * frame, &mut |e| {
                delays.push((n, e.composition_offset as i64 / frame));
            });
        }
        let delay = |n: i64| delays.iter().find(|d| d.0 == n).unwrap().1;
        assert_eq!((delay(49), delay(51)), (REORDER, REORDER + 1));
        assert_eq!(delay(120), REORDER + 1, "it may still come");
        assert_eq!((delay(240), delay(499)), (REORDER, REORDER));
        assert!(packager.held.is_empty());
    }
}
