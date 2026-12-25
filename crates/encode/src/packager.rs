//! What every backend does around the driver: decide when a key frame is due,
//! keep decode times and turn driver output into MP4 samples.

use std::collections::VecDeque;

use latch_core::media::{TICKS_PER_SECOND, VideoCodec, VideoFormat};
use latch_mux::bitstream;

use crate::{Encoded, Settings, Sink};

/// Time from one key frame to the next.
pub const GOP_SECONDS: u32 = 2;
/// A frame can be decoded up to this many places later than it is shown. The
/// first of three B-frames needs the middle one, which needs the next P-frame.
const REORDER: i64 = 2;

pub struct Packager {
    codec: VideoCodec,
    ten_bit: bool,
    full_colour: bool,
    size: (u32, u32),
    /// Nominal duration of a frame in session ticks.
    frame_ticks: i64,
    /// Decode times of the packets to come, unused for AV1. Drivers derive them
    /// from the frame rate, which is wrong when frames are skipped.
    decode_times: VecDeque<i64>,
    /// When each frame that the driver still holds is shown.
    held: Vec<i64>,
    /// When the last key frame that came out is shown.
    last_key: i64,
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
            decode_times: VecDeque::new(),
            held: Vec::new(),
            last_key: i64::MIN,
            started: false,
            key_at: None,
            format: None,
            scratch: Vec::new(),
        }
    }

    /// Notes a frame that goes to the driver. Returns whether it must become a
    /// key frame. Drivers count frames, but a still desktop has only a few per
    /// second. Clips can only start at a key frame, so time decides.
    pub fn submit(&mut self, pts: i64) -> bool {
        if self.codec != VideoCodec::Av1 {
            // A packet is decoded when the frame `REORDER` places before it is
            // shown, so that every picture is ready in time.
            if !self.started {
                self.decode_times.extend((1..=REORDER).rev().map(|n| pts - n * self.frame_ticks));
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
            // Frames older than the previous key frame will not come any more.
            let before = self.held.len();
            self.held.retain(|at| *at > self.last_key);
            let dropped = (before - self.held.len()).min(self.decode_times.len().saturating_sub(1));
            self.decode_times.drain(..dropped);
            self.last_key = pts;
        }
        let dts = match self.codec {
            // AV1 hides reordering inside temporal units.
            VideoCodec::Av1 => pts,
            _ => self.decode_times.pop_front().unwrap_or(pts),
        };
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

    /// A driver without B-frames that drops one frame.
    #[test]
    fn a_dropped_frame_does_not_delay_the_rest() {
        let settings = Settings {
            codec: VideoCodec::Hevc,
            width: 640,
            height: 360,
            fps: 60,
            ten_bit: false,
            full_colour: false,
            quantiser: 30,
        };
        let mut packager = Packager::new(&settings);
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
