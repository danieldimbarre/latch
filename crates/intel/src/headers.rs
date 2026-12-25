//! The headers of the stream and the parameters that go with them.

use crate::{
    Config,
    bits::Bits,
    order::{Place, TEXTURES},
};

/// Digits of the frame number in a slice header.
const NUMBER_BITS: u32 = 6;
/// Blocks are coded in squares of this size.
const BLOCK: u32 = 64;

pub const SEQUENCE_BYTES: usize = 184;
pub const PICTURE_BYTES: usize = 592;
pub const SLICE_BYTES: usize = 256;

const VPS: u8 = 32;
const SPS: u8 = 33;
const PPS: u8 = 34;
const KEY_FRAME: u8 = 19;
/// A frame that others are predicted from.
const FRAME: u8 = 1;

/// The scaling list of the standard for blocks that are predicted from other
/// frames, by rows. Fine detail in motion is coded coarser.
const INTER: [u8; 64] = [
    16, 16, 16, 16, 17, 18, 20, 24, 16, 16, 16, 17, 18, 20, 24, 25, 16, 16, 17, 18, 20, 24, 25, 28,
    16, 17, 18, 20, 24, 25, 28, 33, 17, 18, 20, 24, 25, 28, 33, 41, 18, 20, 24, 25, 28, 33, 41, 54,
    20, 24, 25, 28, 33, 41, 54, 71, 24, 25, 28, 33, 41, 54, 71, 91,
];

fn put16(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 2].copy_from_slice(&(v as u16).to_le_bytes());
}

fn put32(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

impl Config {
    /// The size in whole blocks of 8, which is what the stream holds.
    pub(crate) fn coded(&self) -> (u32, u32) {
        (self.width.next_multiple_of(8), self.height.next_multiple_of(8))
    }

    /// The size of the decoder's input buffer in units of 8000 bits. oneVPL
    /// takes that of an uncompressed picture.
    fn buffer(&self) -> u32 {
        let (w, h) = self.coded();
        let samples = w * h * if self.full_colour { 6 } else { 3 } / 2;
        (if self.ten_bit { samples / 4 * 5 } else { samples }) / 1000
    }

    /// The lowest level of the high tier that allows this size, speed and
    /// buffer, times 30.
    fn level(&self) -> Option<u8> {
        let (w, h) = self.coded();
        let (picture, second) = (w * h, w as u64 * h as u64 * self.fps as u64);
        let buffer = self.buffer() * 8;
        [
            (120, 2_228_224, 66_846_720, 30_000),
            (123, 2_228_224, 133_693_440, 50_000),
            (150, 8_912_896, 267_386_880, 100_000),
            (153, 8_912_896, 534_773_760, 160_000),
            (156, 8_912_896, 1_069_547_520, 240_000),
            (180, 35_651_584, 1_069_547_520, 240_000),
            (183, 35_651_584, 2_139_095_040, 480_000),
            (186, 35_651_584, 4_278_190_080, 800_000),
        ]
        .into_iter()
        .find(|l| picture <= l.1 && second <= l.2 && buffer <= l.3)
        .map(|l| l.0)
    }

    fn profile(&self) -> u8 {
        match (self.full_colour, self.ten_bit) {
            (true, _) => 4,
            (false, true) => 2,
            (false, false) => 1,
        }
    }
}

/// Everything that is the same for all frames of a recording.
pub struct Stream {
    config: Config,
    level: u8,
    pub sequence: [u8; SEQUENCE_BYTES],
    /// The quantiser of every frequency, relative to that of the block.
    pub scaling: Vec<u8>,
    /// Goes in front of every key frame.
    pub sets: [Vec<u8>; 3],
}

impl Stream {
    /// `None` if no level of the standard allows this size and speed.
    pub fn new(config: &Config) -> Option<Self> {
        let level = config.level()?;
        let mut this = Self {
            config: *config,
            level,
            sequence: [0; SEQUENCE_BYTES],
            scaling: scaling(),
            sets: Default::default(),
        };
        this.sequence = this.sequence();
        this.sets = [this.vps(), this.sps(), this.pps()];
        Some(this)
    }

    fn sequence(&self) -> [u8; SEQUENCE_BYTES] {
        let c = &self.config;
        let (w, h) = c.coded();
        let mut s = [0; SEQUENCE_BYTES];
        put16(&mut s, 0, w / 8 - 1);
        put16(&mut s, 2, h / 8 - 1);
        // The high tier.
        (s[4], s[5], s[6]) = (c.profile(), self.level, 1);
        // Frames between key frames, and from one P-frame to the next.
        put16(&mut s, 8, c.fps * 2);
        s[10] = 1;
        s[12] = c.speed;
        // A constant quantiser.
        s[13] = 3;
        put32(&mut s, 28, c.fps);
        put32(&mut s, 32, 1);
        let depth = if c.ten_bit { 12 } else { 0 };
        put32(&mut s, 36, (c.quantiser as u32 + depth) * 8000);
        put32(&mut s, 40, c.buffer() * 8000);
        // NV12 or P010, AYUV or Y410, BGRA.
        let source = match (c.full_colour, c.ten_bit) {
            (false, _) => 0,
            (true, true) => 2,
            (true, false) => 3,
        };
        // No bitrate control, no buffer model, frames of different importance.
        let flags = 1 << 10 | 1 << 27 | 1 << 28;
        put32(&mut s, 44, flags | source << 15 | (c.ten_bit as u32) << 17);
        // Scaling lists, motion vectors of the last frame, uneven blocks and
        // sample adaptive offset. Then the colour of the stream, and that its
        // values have the limited range though those of BGRA have not.
        let tools = 1 | 1 << 1 | 1 << 3 | 1 << 4 | 1 << 6;
        let colour = if c.full_colour { 3 } else { 1 };
        put32(&mut s, 72, tools | colour << 8 | ((source == 3) as u32) << 18);
        // Blocks from 8 to 64, transforms from 4 to 32.
        s[76..82].copy_from_slice(&[3, 0, 3, 0, 2, 2]);
        s[84..86].fill(if c.ten_bit { 2 } else { 0 });
        // Recording of a game.
        put32(&mut s, 92, 7);
        s
    }

    /// Profile, tier and level.
    fn tier(&self, b: &mut Bits) {
        let c = &self.config;
        let profile = c.profile();
        b.u(2, 0);
        b.flag(true);
        b.u(5, profile as u32);
        // What a decoder has to know. One for ten bits can do eight too.
        b.u(32, 1 << (31 - profile) | ((profile == 1) as u32) << 29);
        // Progressive frames. The full profile then lists its limits.
        b.u(4, 0b1001);
        let limits = if c.ten_bit { 0b1_1000_0001 } else { 0b1_1100_0001 };
        b.u(9, if c.full_colour { limits } else { 0 });
        b.u(32, 0);
        b.u(3, 0);
        b.u(8, self.level as u32);
    }

    /// Pictures that a decoder has to hold, and that none waits to be shown.
    fn memory(b: &mut Bits) {
        b.flag(false);
        b.ue(TEXTURES as u32 - 1);
        b.ue(0);
        b.ue(0);
    }

    fn vps(&self) -> Vec<u8> {
        let mut b = Bits::unit(VPS);
        b.u(4, 0);
        b.u(2, 3);
        b.u(6, 0);
        b.u(3, 0);
        b.flag(true);
        b.u(16, 0xffff);
        self.tier(&mut b);
        Self::memory(&mut b);
        b.u(6, 0);
        b.ue(0);
        b.flag(false);
        b.flag(false);
        b.end();
        b.escaped()
    }

    fn sps(&self) -> Vec<u8> {
        let c = &self.config;
        let mut b = Bits::unit(SPS);
        b.u(4, 0);
        b.u(3, 0);
        b.flag(true);
        self.tier(&mut b);
        b.ue(0);
        b.ue(if c.full_colour { 3 } else { 1 });
        if c.full_colour {
            // The colours share the blocks of the brightness.
            b.flag(false);
        }
        let (w, h) = c.coded();
        b.ue(w);
        b.ue(h);
        let cropped = (w, h) != (c.width, c.height);
        b.flag(cropped);
        if cropped {
            let unit = if c.full_colour { 1 } else { 2 };
            b.ue(0);
            b.ue((w - c.width) / unit);
            b.ue(0);
            b.ue((h - c.height) / unit);
        }
        let depth = if c.ten_bit { 2 } else { 0 };
        b.ue(depth);
        b.ue(depth);
        b.ue(NUMBER_BITS - 4);
        Self::memory(&mut b);
        // Blocks from 8 to 64, transforms from 4 to 32, two splits.
        for v in [0, 3, 0, 3, 2, 2] {
            b.ue(v);
        }
        b.flag(true);
        scaling_lists(&mut b);
        // Uneven blocks, sample adaptive offset, no uncompressed blocks.
        b.flag(true);
        b.flag(true);
        b.flag(false);
        // Every slice lists its references itself, all of them short-term.
        b.ue(0);
        b.flag(false);
        // Motion vectors of the last frame, no strong smoothing.
        b.flag(true);
        b.flag(false);
        // What the values mean: BT.709 with limited range.
        b.flag(true);
        b.u(2, 0);
        b.flag(true);
        b.u(3, 5);
        b.flag(false);
        b.flag(true);
        for _ in 0..3 {
            b.u(8, 1);
        }
        // No position of the colours, no fields, no timing, no limits.
        b.u(7, 0);
        // No extensions.
        b.flag(false);
        b.end();
        b.escaped()
    }

    fn pps(&self) -> Vec<u8> {
        let mut b = Bits::unit(PPS);
        b.ue(0);
        b.ue(0);
        b.u(2, 0);
        b.u(3, 0);
        b.u(2, 0);
        b.ue(0);
        b.ue(0);
        b.se(self.config.quantiser as i32 - 26);
        // Predicted blocks may be used to predict others. Transforms may be
        // left out. The quantiser may change within a block.
        b.flag(false);
        b.flag(true);
        b.flag(true);
        b.ue(3);
        b.se(0);
        b.se(0);
        b.u(6, 0);
        // The deblocking filter crosses slices, with the usual strength.
        b.flag(true);
        b.flag(true);
        b.flag(true);
        b.flag(false);
        b.se(0);
        b.se(0);
        b.u(2, 0);
        b.ue(0);
        b.u(2, 0);
        b.end();
        b.escaped()
    }

    /// The parameters of one frame. `count` numbers all frames of the session.
    pub fn frame(&self, place: &Place, count: u32) -> Frame {
        let c = &self.config;
        let key = place.number == 0;
        let kind = if key { KEY_FRAME } else { FRAME };
        let from = place.from();

        let mut b = Bits::unit(kind);
        b.flag(true);
        if key {
            b.flag(false);
        }
        b.ue(0);
        b.ue(if key { 2 } else { 0 });
        if !key {
            b.u(NUMBER_BITS, place.number % (1 << NUMBER_BITS));
            // The references by their distance. All of them are used here, and
            // the decoder forgets the others.
            b.flag(false);
            b.ue(from.len() as u32);
            b.ue(0);
            let mut number = place.number;
            for (n, _) in from {
                b.ue(number - n - 1);
                b.flag(true);
                number = *n;
            }
            b.flag(true);
        }
        let offset_at = b.len();
        b.u(2, 3);
        if !key {
            // Both lists are the same: the references from the newest on. A
            // block may then mix two of them.
            let several = from.len() > 1;
            b.flag(several);
            if several {
                b.ue(from.len() as u32 - 1);
                b.ue(from.len() as u32 - 1);
            }
            b.flag(false);
            b.flag(true);
            if several {
                b.ue(0);
            }
            b.ue(0);
        }
        let quantiser_at = b.len();
        b.se(place.coarser as i32);
        b.flag(false);
        b.flag(true);
        b.end();

        let mut p = [0; PICTURE_BYTES];
        // The highest bit says that later frames are predicted from it.
        p[0] = place.texture | 0x80;
        p[1] = place.texture;
        p[2] = if key { 0xff } else { 0 };
        p[3..18].fill(0xff);
        put32(&mut p, 20, place.number);
        p[24..84].fill(0xff);
        for (i, (n, texture)) in from.iter().enumerate() {
            p[3 + i] = *texture;
            put32(&mut p, 24 + i * 4, *n);
        }
        p[84] = if key { 1 } else { 3 };
        p[85] = place.coarser as u8 + 1;
        put16(&mut p, 86, 1);
        // Transforms that are left out, quantisers within a block, filtering
        // across slices, scaling lists, and red and blue swapped.
        let bgra = c.full_colour && !c.ten_bit;
        put32(&mut p, 88, 1 << 4 | 1 << 6 | 1 << 9 | 1 << 11 | (bgra as u32) << 24);
        p[92] = c.quantiser;
        p[93] = 3;
        put32(&mut p, 192, count);
        p[197] = kind;

        let mut s = [0; SLICE_BYTES];
        put32(&mut s, 4, c.width.div_ceil(BLOCK) * c.height.div_ceil(BLOCK));
        s[8..38].fill(0xff);
        for i in 0..from.len() {
            (s[8 + i], s[23 + i]) = (i as u8, i as u8);
        }
        s[38..40].fill(from.len().saturating_sub(1) as u8);
        // The last slice, with offsets for brightness and colour. A key frame
        // has no prediction, any other one has two equal lists.
        put32(&mut s, 40, 1 | 1 << 2 | 3 << 5 | if key { 2 << 3 } else { 1 << 10 });
        s[44] = place.coarser as u8;
        s[231] = 5;
        put16(&mut s, 234, 48);
        // Where the driver finds the values that it may change.
        put32(&mut s, 240, quantiser_at);
        put32(&mut s, 252, offset_at);
        Frame { key, picture: p, slice: s, bits: b.len(), header: b.bytes }
    }
}

pub struct Frame {
    pub key: bool,
    pub picture: [u8; PICTURE_BYTES],
    pub slice: [u8; SLICE_BYTES],
    pub header: Vec<u8>,
    /// Length of the header, up to the next whole byte.
    pub bits: u32,
}

/// For the driver: six lists each of 4x4, 8x8 and 16x16, two of 32x32, and the
/// first value of the eight largest ones. Half of the lists of a size are for
/// blocks that are predicted from other frames.
fn scaling() -> Vec<u8> {
    let mut lists = vec![16; 6 * 16];
    for count in [6, 6, 2] {
        for list in 0..count {
            lists.extend(if list < count / 2 { [16; 64] } else { INTER });
        }
    }
    lists.extend([16; 8]);
    lists
}

/// The same for the stream. The list of the standard for the other blocks makes
/// fine detail coarser too, so those get a flat one.
fn scaling_lists(b: &mut Bits) {
    b.flag(true);
    for size in 0..4 {
        for list in (0..6).step_by(if size == 3 { 3 } else { 1 }) {
            let flat = size > 0 && list == 0;
            b.flag(flat);
            if flat {
                // The first value for large blocks, then 64 times the same.
                if size > 1 {
                    b.se(8);
                    b.se(0);
                } else {
                    b.se(8);
                }
                for _ in 1..64 {
                    b.se(0);
                }
            } else {
                // The one before, or the one of the standard.
                b.ue((size > 0 && list < 3) as u32);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::order::Order;

    fn config(width: u32, height: u32, fps: u32, ten_bit: bool, full_colour: bool) -> Config {
        Config { width, height, fps, ten_bit, full_colour, quantiser: 21, speed: 4 }
    }

    /// Size, speed, ten bits, full colour, and what oneVPL sends to the driver
    /// for them: level, buffer, flags and tools.
    #[test]
    fn the_parameters_are_those_of_onevpl() {
        for (c, level, buffer, flags, tools) in [
            (config(1920, 1080, 60, false, false), 123, 3110, 0x1800_0400, 0x15b),
            (config(2560, 1440, 60, false, false), 150, 5529, 0x1800_0400, 0x15b),
            (config(1920, 1080, 60, true, false), 123, 3888, 0x1802_0400, 0x15b),
            (config(1920, 1080, 60, true, true), 150, 7776, 0x1803_0400, 0x35b),
            // With BGRA instead of AYUV the flags and tools differ from these.
            (config(1280, 720, 60, false, true), 120, 2764, 0x1801_8400, 0x4035b),
            (config(1920, 1080, 60, false, true), 123, 6220, 0x1801_8400, 0x4035b),
            (config(1100, 1080, 60, false, true), 123, 3576, 0x1801_8400, 0x4035b),
            (config(2560, 1440, 60, false, true), 150, 11059, 0x1801_8400, 0x4035b),
            (config(3840, 2160, 60, false, true), 156, 24883, 0x1801_8400, 0x4035b),
            (config(1920, 1080, 30, false, true), 123, 6220, 0x1801_8400, 0x4035b),
            (config(1920, 1080, 120, false, true), 150, 6220, 0x1801_8400, 0x4035b),
        ] {
            let s = Stream::new(&c).unwrap().sequence;
            let at = |i: usize| u32::from_le_bytes(s[i..i + 4].try_into().unwrap());
            assert_eq!(
                (s[5], at(40) / 8000, at(44), at(72)),
                (level, buffer, flags, tools),
                "{c:?}"
            );
            assert_eq!(at(28), c.fps);
        }
        assert!(Stream::new(&config(7680, 4320, 240, true, true)).is_none());
    }

    #[test]
    fn the_frames_are_those_of_the_proofs() {
        let stream = Stream::new(&config(1920, 1080, 60, false, true)).unwrap();
        let mut order = Order::default();
        let mut frames = 0;
        for line in crate::expected("frame") {
            let place = order.next(line.starts_with('1'));
            let from: Vec<_> = place.from().iter().map(|(n, t)| format!("{n}:{t}")).collect();
            let from = if from.is_empty() { "-".into() } else { from.join(",") };
            let header = stream.frame(&place, frames).header;
            let header: String = header.iter().map(|b| format!("{b:02x}")).collect();
            let key = (place.number == 0) as u8;
            let ours = format!("{key} {} {} {from} {header}", place.number, place.texture);
            assert_eq!(ours, line, "frame {frames}");
            frames += 1;
        }
        assert_eq!(frames, 180);
    }

    #[test]
    fn a_header_points_at_the_values_that_the_driver_changes() {
        let stream = Stream::new(&config(1920, 1080, 60, false, true)).unwrap();
        let mut order = Order::default();
        for n in 0..20 {
            let place = order.next(n == 0);
            let frame = stream.frame(&place, n + 1);
            let word = |b: &[u8], i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
            let bit = |i: u32| frame.header[i as usize / 8] >> (7 - i % 8) & 1;
            let (quantiser, offset) = (word(&frame.slice, 240), word(&frame.slice, 252));
            assert_eq!((bit(offset), bit(offset + 1)), (1, 1), "frame {n}");
            // The number behind `n` zeros and a one.
            let zeros = (quantiser..).position(|i| bit(i) == 1).unwrap() as u32;
            let code = (quantiser..).skip(zeros as usize).take(zeros as usize + 1);
            let code = code.fold(0, |v, i| v << 1 | bit(i) as u32) - 1;
            assert_eq!(code, if n == 0 { 0 } else { place.coarser as u32 * 2 - 1 }, "frame {n}");
            assert_eq!(frame.bits, frame.header.len() as u32 * 8);
            assert_eq!(word(&frame.picture, 20), n);
        }
    }
}
