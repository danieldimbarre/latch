//! Writes the headers of HEVC bit by bit. What it writes can be read back
//! exactly, see docs/proofs/Bits.lean.

/// A NAL unit behind its start code.
pub struct Bits {
    pub bytes: Vec<u8>,
    /// Unused bits of the last byte.
    free: u32,
}

impl Bits {
    pub fn unit(kind: u8) -> Self {
        Self { bytes: vec![0, 0, 0, 1, kind << 1, 1], free: 0 }
    }

    /// Bits so far, with the start code.
    pub fn len(&self) -> u32 {
        self.bytes.len() as u32 * 8 - self.free
    }

    /// The `n` lowest bits of `v`, the highest first.
    pub fn u(&mut self, n: u32, v: u32) {
        for i in (0..n).rev() {
            if self.free == 0 {
                self.bytes.push(0);
                self.free = 8;
            }
            self.free -= 1;
            *self.bytes.last_mut().unwrap() |= ((v >> i & 1) as u8) << self.free;
        }
    }

    pub fn flag(&mut self, v: bool) {
        self.u(1, v as u32);
    }

    /// Exp-Golomb: as many zeros as `v + 1` has bits behind its first one, then
    /// `v + 1`.
    pub fn ue(&mut self, v: u32) {
        let n = (v + 1).ilog2();
        self.u(n, 0);
        self.u(n + 1, v + 1);
    }

    /// The same for numbers with a sign: 0, 1, -1, 2, -2 and so on.
    pub fn se(&mut self, v: i32) {
        self.ue(if v > 0 { v as u32 * 2 - 1 } else { v.unsigned_abs() * 2 });
    }

    /// A one, and zeros up to the next byte.
    pub fn end(&mut self) {
        self.u(1, 1);
        self.free = 0;
    }

    /// Puts a byte 3 where a start code would appear inside the unit.
    pub fn escaped(self) -> Vec<u8> {
        let (code, unit) = self.bytes.split_at(4);
        let mut out = code.to_vec();
        let mut zeros = 0;
        for &byte in unit {
            if zeros == 2 && byte <= 3 {
                out.push(3);
                zeros = 0;
            }
            out.push(byte);
            zeros = if byte == 0 { zeros + 1 } else { 0 };
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_become_bits() {
        let mut bits = Bits::unit(33);
        bits.u(3, 5);
        for v in [0, 1, 4] {
            bits.ue(v);
        }
        for v in [0, 1, -1] {
            bits.se(v);
        }
        // 101 1 010 0 | 0101 1 010 | 011 1
        bits.end();
        assert_eq!(bits.bytes, [0, 0, 0, 1, 66, 1, 0b1011_0100, 0b0101_1010, 0b0111_0000]);
        assert_eq!(bits.len(), 72);
    }

    #[test]
    fn units_are_escaped_as_in_the_proof() {
        let mut cases = 0;
        for line in crate::expected("escape") {
            let (unit, escaped) = line.split_once(' ').unwrap();
            let mut bits = Bits { bytes: vec![0, 0, 0, 1], free: 0 };
            bits.bytes.extend(crate::bytes(unit));
            assert_eq!(bits.escaped()[4..], crate::bytes(escaped), "{unit}");
            cases += 1;
        }
        assert_eq!(cases, 30);
    }

    #[test]
    fn start_codes_are_kept_out() {
        let mut bits = Bits::unit(32);
        for byte in [0, 0, 1, 0, 0, 0, 0, 4, 0, 0, 3] {
            bits.u(8, byte);
        }
        let escaped = bits.escaped();
        assert_eq!(escaped[..6], [0, 0, 0, 1, 64, 1]);
        assert_eq!(escaped[6..], [0, 0, 3, 1, 0, 0, 3, 0, 0, 4, 0, 0, 3, 3]);
    }
}
