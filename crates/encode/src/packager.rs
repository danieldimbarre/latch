//! What every backend does around the driver: decide when a key frame is due,
//! keep decode times and turn driver output into MP4 samples.

use std::collections::VecDeque;

use latch_core::media::{TICKS_PER_SECOND, VideoCodec, VideoFormat};
use latch_mux::bitstream;

use crate::{Encoded, Settings, Sink};

pub const GOP_SECONDS: u32 = 2;
/// How many places a frame can move between decoding and showing. The middle of
/// three B-frames is decoded first and the others refer to it.
const REORDER: i64 = 2;

pub struct Packager {
    codec: VideoCodec,
    ten_bit: bool,
    size: (u32, u32),
    /// Nominal duration of a frame in session ticks.
    frame_ticks: i64,
    /// Decode times of the packets to come, unused for AV1. Drivers derive them
    /// from the frame rate, which is wrong when frames are skipped.
    decode_times: VecDeque<i64>,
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
            size: (settings.width, settings.height),
            frame_ticks: TICKS_PER_SECOND / settings.fps as i64,
            decode_times: VecDeque::new(),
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
