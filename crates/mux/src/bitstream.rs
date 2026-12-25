//! Turns encoder output into MP4 samples and decoder configurations.

use latch_core::media::VideoCodec;

/// Reads bits most significant first.
struct Bits<'a> {
    data: &'a [u8],
    at: usize,
}

impl Bits<'_> {
    fn take(&mut self, count: usize) -> Option<u32> {
        let mut value = 0;
        for _ in 0..count {
            let byte = *self.data.get(self.at / 8)?;
            value = value << 1 | (byte >> (7 - self.at % 8) & 1) as u32;
            self.at += 1;
        }
        Some(value)
    }

    /// An Exp-Golomb number: a one between as many zeros and other bits.
    fn golomb(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while self.take(1)? == 0 {
            zeros += 1;
        }
        let rest = self.take(zeros)?;
        1u32.checked_shl(zeros as u32)?.checked_add(rest)?.checked_sub(1)
    }
}

/// Splits off the first OBU: its type, its size with header, and its payload.
fn obu(data: &[u8]) -> Option<(u8, usize, &[u8])> {
    let header = *data.first()?;
    let mut at = if header & 4 != 0 { 2 } else { 1 };
    let mut len = 0usize;
    if header & 2 == 0 {
        len = data.len() - at;
    } else {
        for shift in (0..56).step_by(7) {
            let byte = *data.get(at)?;
            at += 1;
            len |= ((byte & 127) as usize) << shift;
            if byte & 128 == 0 {
                break;
            }
        }
    }
    Some((header >> 3 & 15, at + len, data.get(at..at.checked_add(len)?)?))
}

/// The part of an AV1 temporal unit that belongs in a sample. The container
/// already separates temporal units, so the delimiter is dropped.
pub fn av1_sample(unit: &[u8]) -> &[u8] {
    match obu(unit) {
        Some((2, len, _)) => &unit[len..],
        _ => unit,
    }
}

/// Finds the sequence header OBU, including its own header.
pub fn av1_sequence_header(mut unit: &[u8]) -> Option<&[u8]> {
    while let Some((kind, len, _)) = obu(unit) {
        if kind == 1 {
            return Some(&unit[..len]);
        }
        unit = &unit[len..];
    }
    None
}

/// The `av1C` box body.
pub fn av1_config(header: &[u8], ten_bit: bool) -> Option<Vec<u8>> {
    let (_, _, payload) = obu(header)?;
    let mut bits = Bits { data: payload, at: 0 };
    let profile = bits.take(3)?;
    let (_still, reduced) = (bits.take(1)?, bits.take(1)?);
    let (mut level, mut tier) = (0, 0);
    if reduced == 1 {
        level = bits.take(5)?;
    } else if bits.take(1)? == 0 {
        // Without timing information the first operating point follows.
        let (_display_delay, _points, _idc) = (bits.take(1)?, bits.take(5)?, bits.take(12)?);
        level = bits.take(5)?;
        tier = if level > 7 { bits.take(1)? } else { 0 };
    }
    let mut out = vec![
        0x81,
        (profile << 5 | level) as u8,
        // 4:2:0 with unknown chroma position.
        (tier << 7) as u8 | (ten_bit as u8) << 6 | 0b1100,
        0,
    ];
    out.extend_from_slice(header);
    Some(out)
}

/// Where the first start code begins. A large frame has one at its beginning and
/// none in the rest, so this looks at many places together.
fn start_code(data: &[u8]) -> Option<usize> {
    const PLACES: usize = 32;
    let mut at = 0;
    while let Some(part) = data[at..].first_chunk::<{ PLACES + 2 }>() {
        let begins = |i: usize| (part[i] | part[i + 1] | (part[i + 2] ^ 1)) == 0;
        // A loop that always runs to its end becomes a few vector instructions.
        if (0..PLACES).fold(false, |found, i| found | begins(i)) {
            break;
        }
        at += PLACES;
    }
    data[at..].windows(3).position(|w| w == [0, 0, 1]).map(|i| at + i)
}

/// Iterates over NAL units of an Annex B stream, without start codes.
fn nal_units(data: &[u8]) -> impl Iterator<Item = &[u8]> {
    let code = |from: usize| start_code(data.get(from..)?).map(|i| from + i);
    let mut next = code(0);
    std::iter::from_fn(move || {
        let start = next? + 3;
        next = code(start);
        let mut end = next.unwrap_or(data.len());
        while end > start && data[end - 1] == 0 {
            end -= 1;
        }
        Some(&data[start..end])
    })
}

enum Nal {
    Parameters,
    Delimiter,
    Picture,
}

fn classify(codec: VideoCodec, nal: &[u8]) -> Nal {
    match (codec, nal.first().copied().unwrap_or(0)) {
        (VideoCodec::Hevc, b) => match b >> 1 & 63 {
            32..=34 => Nal::Parameters,
            35 => Nal::Delimiter,
            _ => Nal::Picture,
        },
        (_, b) => match b & 31 {
            7 | 8 => Nal::Parameters,
            9 => Nal::Delimiter,
            _ => Nal::Picture,
        },
    }
}

/// Rewrites an Annex B access unit with four-byte lengths into `out`. Parameter
/// sets go to the sample description and are left out.
pub fn annex_b_sample(codec: VideoCodec, unit: &[u8], out: &mut Vec<u8>) {
    out.clear();
    for nal in nal_units(unit) {
        if matches!(classify(codec, nal), Nal::Picture) {
            out.extend_from_slice(&(nal.len() as u32).to_be_bytes());
            out.extend_from_slice(nal);
        }
    }
}

/// Collects the parameter sets of an access unit, still in Annex B form.
pub fn parameter_sets(codec: VideoCodec, unit: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for nal in nal_units(unit).filter(|n| matches!(classify(codec, n), Nal::Parameters)) {
        out.extend_from_slice(&[0, 0, 0, 1]);
        out.extend_from_slice(nal);
    }
    out
}

/// A NAL unit without the bytes that keep start codes out of it.
fn unescape(nal: &[u8]) -> Vec<u8> {
    let (mut out, mut zeros) = (Vec::with_capacity(nal.len()), 0);
    for byte in nal {
        if zeros >= 2 && *byte == 3 {
            zeros = 0;
            continue;
        }
        zeros = if *byte == 0 { zeros + 1 } else { 0 };
        out.push(*byte);
    }
    out
}

/// The `hvcC` box body.
pub fn hevc_config(sets: &[u8]) -> Option<Vec<u8>> {
    let of = |kind: u8| nal_units(sets).filter(move |n| n[0] >> 1 & 63 == kind);
    let sps = unescape(of(33).next()?);
    let (more_layers, nested) = (sps.get(2)? >> 1 & 7, sps[2] & 1);
    // Profile, tier and level.
    let profile = sps.get(3..15)?;
    let mut bits = Bits { data: &sps, at: 15 * 8 };
    if more_layers > 0 {
        // Two bits for each of eight layers: has a profile, has a level.
        let has = bits.take(16)?;
        for layer in 0..more_layers {
            let has = has >> (14 - 2 * layer);
            bits.at += (has >> 1 & 1) as usize * 88 + (has & 1) as usize * 8;
        }
    }
    let _id = bits.golomb()?;
    let chroma = bits.golomb()?;
    if chroma == 3 {
        let _separate_planes = bits.take(1)?;
    }
    let _size = (bits.golomb()?, bits.golomb()?);
    if bits.take(1)? == 1 {
        let _cropped = (bits.golomb()?, bits.golomb()?, bits.golomb()?, bits.golomb()?);
    }
    let depths = (bits.golomb()?, bits.golomb()?);

    let mut out = vec![1];
    out.extend_from_slice(profile);
    // No spatial segmentation limit, unknown parallelism and frame rate, lengths
    // of four bytes, three kinds of parameter sets.
    out.extend_from_slice(&[0xf0, 0, 0xfc, 0xfc | chroma as u8]);
    out.extend_from_slice(&[0xf8 | depths.0 as u8, 0xf8 | depths.1 as u8, 0, 0]);
    out.extend_from_slice(&[(more_layers + 1) << 3 | nested << 2 | 3, 3]);
    for kind in [32, 33, 34] {
        let nals: Vec<_> = of(kind).collect();
        out.push(0x80 | kind);
        out.extend_from_slice(&(nals.len() as u16).to_be_bytes());
        for nal in nals {
            out.extend_from_slice(&(nal.len() as u16).to_be_bytes());
            out.extend_from_slice(nal);
        }
    }
    Some(out)
}

/// The `avcC` box body.
pub fn h264_config(sets: &[u8]) -> Option<Vec<u8>> {
    let of = |kind: u8| nal_units(sets).filter(move |n| n[0] & 31 == kind);
    let sps = of(7).next()?;
    let mut out = vec![1, *sps.get(1)?, *sps.get(2)?, *sps.get(3)?, 0xff];
    for (kind, marker) in [(7, 0xe0), (8, 0)] {
        let nals: Vec<_> = of(kind).collect();
        out.push(marker | nals.len() as u8);
        for nal in nals {
            out.extend_from_slice(&(nal.len() as u16).to_be_bytes());
            out.extend_from_slice(nal);
        }
    }
    if sps[1] >= 100 {
        // High profiles add the chroma format and bit depths.
        out.extend_from_slice(&[0xfd, 0xf8, 0xf8, 0]);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delimiter_is_removed_once() {
        assert_eq!(av1_sample(&[0x12, 0, 0x32, 1, 9]), &[0x32, 1, 9]);
        assert_eq!(av1_sample(&[0x32, 1, 9]), &[0x32, 1, 9]);
    }

    #[test]
    fn sequence_header_is_found_after_the_delimiter() {
        let unit = [0x12, 0, 0x0a, 2, 7, 8, 0x32, 1, 9];
        assert_eq!(av1_sequence_header(&unit), Some(&[0x0a, 2, 7, 8][..]));
        assert_eq!(av1_sequence_header(&[0x32, 1, 9]), None);
    }

    #[test]
    fn truncated_obus_do_not_panic() {
        for unit in [&[][..], &[0x0a], &[0x0a, 0x80], &[0x0a, 200, 1], &[0x0a, 0xff, 0xff]] {
            assert_eq!(av1_sequence_header(unit), None);
        }
    }

    #[test]
    fn a_start_code_is_found_at_every_place() {
        for len in 0..120 {
            // Full of rows that only look like one.
            let quiet: Vec<u8> = (0..len).map(|i| [0, 0, 2, 0, 1][i % 5]).collect();
            assert_eq!(start_code(&quiet), None, "{len}");
            for at in 0..len.saturating_sub(2) {
                let mut data = quiet.clone();
                data[at..at + 3].copy_from_slice(&[0, 0, 1]);
                let first = data.windows(3).position(|w| w == [0, 0, 1]);
                assert_eq!(start_code(&data), first, "{at} of {len}");
            }
        }
    }

    #[test]
    fn numbers_of_any_length_are_read() {
        let read = |data: &[u8]| Bits { data, at: 0 }.golomb();
        assert_eq!(read(&[0b1000_0000]), Some(0));
        assert_eq!(read(&[0b0110_0000]), Some(2));
        assert_eq!(read(&[0b0001_1110]), Some(14));
        assert_eq!(read(&[0, 0, 0, 1, 255, 255, 255, 254]), Some(u32::MAX - 1));
        for broken in [&[][..], &[0], &[0b0000_1000], &[0, 0, 0, 0, 255, 255, 255, 255, 255]] {
            assert_eq!(read(broken), None);
        }
    }

    #[test]
    fn only_the_added_bytes_are_removed() {
        assert_eq!(unescape(&[0, 0, 3, 1, 3, 0, 0, 3, 3, 0, 3]), [0, 0, 1, 3, 0, 0, 3, 0, 3]);
        assert_eq!(unescape(&[0, 0, 3, 0, 0, 3, 0]), [0, 0, 0, 0, 0]);
    }

    #[test]
    fn hevc_repeats_the_colour_of_the_stream() {
        // The start of real ones: ten bits, full colour, and both.
        let streams: [(&[u8], [u8; 3]); 3] = [
            (
                &[
                    0x42, 1, 1, 0x22, 0x20, 0, 0, 3, 0, 0x90, 0, 0, 3, 0, 0, 3, 0, 0x7b, 0xa0, 3,
                    0xc0, 0x80, 0x10, 0xe4, 0xdb, 0x11, 0xe4, 0x91, 0xbe,
                ],
                [0xfd, 0xfa, 0xfa],
            ),
            (
                &[
                    0x42, 1, 1, 0x24, 8, 0, 0, 3, 0, 0x9e, 8, 0, 0, 3, 0, 0, 0x7b, 0x90, 0, 0x78,
                    0x10, 2, 0x1c, 0xb6, 0x23, 0xc9, 0x23, 0x7c,
                ],
                [0xff, 0xf8, 0xf8],
            ),
            (
                &[
                    0x42, 1, 1, 0x24, 8, 0, 0, 3, 0, 0x9c, 8, 0, 0, 3, 0, 0, 0x96, 0x90, 0, 0x78,
                    0x10, 2, 0x1c, 0x9b, 0x62, 0x3c, 0x92, 0x37,
                ],
                [0xff, 0xfa, 0xfa],
            ),
        ];
        for (sps, colour) in streams {
            let unit = [&[0, 0, 0, 1], sps].concat();
            let config = hevc_config(&unit).unwrap();
            assert_eq!(config[1], sps[3]);
            assert_eq!(config[16..19], colour);
            assert_eq!(config[21], 0x0f);
            assert_eq!(hevc_config(&unit[..20]), None);
        }
    }

    #[test]
    fn annex_b_becomes_length_prefixed() {
        let unit = [0, 0, 0, 1, 9, 16, 0, 0, 0, 1, 0x67, 1, 0, 0, 1, 0x68, 2, 0, 0, 1, 0x65, 5, 5];
        let mut out = Vec::new();
        annex_b_sample(VideoCodec::H264, &unit, &mut out);
        assert_eq!(out, [0, 0, 0, 3, 0x65, 5, 5]);
        let sets = parameter_sets(VideoCodec::H264, &unit);
        assert_eq!(sets, [0, 0, 0, 1, 0x67, 1, 0, 0, 0, 1, 0x68, 2]);
    }
}
