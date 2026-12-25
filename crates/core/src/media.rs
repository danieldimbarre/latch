//! Units and packet types shared by the encoders, the ring and the muxer.

/// Session clock rate. 720 kHz is the least common multiple of the video
/// (90 kHz) and audio (48 kHz) clocks, so both convert without rounding.
pub const TICKS_PER_SECOND: i64 = 720_000;

/// Ticks per sample of a 48 kHz stream.
pub const TICKS_PER_AUDIO_SAMPLE: i64 = TICKS_PER_SECOND / 48_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoCodec {
    Av1,
    Hevc,
    H264,
}

/// Everything the container needs to know about the video stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VideoFormat {
    pub codec: VideoCodec,
    pub width: u32,
    pub height: u32,
    pub ten_bit: bool,
    /// The colour of every pixel instead of every fourth.
    pub full_colour: bool,
    /// AV1: the sequence header OBU. HEVC and H.264: parameter set NAL units
    /// in Annex B form.
    pub headers: Vec<u8>,
}

/// One audio track: its name in the file and its AAC decoder configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioFormat {
    pub name: String,
    pub sample_rate: u32,
    pub channels: u16,
    pub bitrate: u32,
    pub specific_config: Vec<u8>,
}

/// One encoded access unit on its way into the ring.
#[derive(Clone, Copy, Debug)]
pub struct Packet<'a> {
    /// 0 is video, 1.. are the audio tracks in configuration order.
    pub track: u8,
    pub key: bool,
    /// Decode time in session ticks.
    pub dts: i64,
    /// Presentation time minus decode time, in ticks.
    pub composition_offset: i32,
    pub data: &'a [u8],
}

/// Start of a session on the Windows performance counter, in units of 100 ns.
/// Audio devices stamp their packets with this clock, so audio and video share
/// a timeline without any further synchronisation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Epoch(pub i64);

impl Epoch {
    /// Session ticks at a counter value.
    pub fn ticks(self, counter: i64) -> i64 {
        // 720 000 / 10 000 000
        (counter - self.0) * 9 / 125
    }

    /// Index of the audio sample that is played at a counter value.
    pub fn sample(self, counter: i64) -> i64 {
        // 48 000 / 10 000 000
        (counter - self.0) * 3 / 625
    }
}
