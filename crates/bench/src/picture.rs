//! Moving pictures that are about as hard to encode as a game.

/// How far the picture moves from one frame to the next. Even, because chroma
/// has half the resolution.
const STEP: (usize, usize) = (6, 2);
/// A mask for the strength of the grain.
const GRAIN: u32 = 15;
pub const FRAMES: usize = 6;

fn hash(x: u32, y: u32, seed: u32) -> u32 {
    let mut h = x.wrapping_mul(0x8da6_b343) ^ y.wrapping_mul(0xd816_3841) ^ seed;
    h = (h ^ h >> 13).wrapping_mul(0x9e37_79b1);
    h ^ h >> 16
}

/// Smooth noise with features of `size` pixels, 0..=255.
fn noise(x: usize, y: usize, size: usize, seed: u32) -> i32 {
    let (cx, cy) = ((x / size) as u32, (y / size) as u32);
    let (fx, fy) = ((x % size) as i32, (y % size) as i32);
    let size = size as i32;
    let at = |dx, dy| (hash(cx + dx, cy + dy, seed) & 255) as i32;
    let top = at(0, 0) * (size - fx) + at(1, 0) * fx;
    let bottom = at(0, 1) * (size - fx) + at(1, 1) * fx;
    (top * (size - fy) + bottom * fy) / (size * size)
}

/// A landscape in NV12, large enough for every frame to show another part.
pub struct Picture {
    width: usize,
    height: usize,
    stride: usize,
    luma: Vec<u8>,
    chroma: Vec<u8>,
}

impl Picture {
    pub fn new(width: u32, height: u32) -> Self {
        let (width, height) = (width as usize, height as usize);
        let stride = width + STEP.0 * FRAMES;
        let rows = height + STEP.1 * FRAMES;
        let luma = (0..rows * stride)
            .map(|i| {
                let (x, y) = (i % stride, i / stride);
                // Large shapes and texture, with hard edges where one shape
                // ends.
                let shape = noise(x, y, 256, 1);
                let detail = noise(x, y, 32, 2) / 2 + noise(x, y, 8, 3) / 4;
                let edge = if shape > 128 { 40 } else { 0 };
                (16 + shape / 3 + detail / 2 + edge).clamp(16, 235) as u8
            })
            .collect();
        let chroma = (0..rows / 2 * stride)
            .map(|i| {
                let (x, y) = (i % stride / 2, i / stride);
                (64 + noise(x, y, 64, 5 + (i % 2) as u32) / 2) as u8
            })
            .collect();
        Self { width, height, stride, luma, chroma }
    }

    /// Frame `index` in NV12 without padding. Every frame has its own grain:
    /// light and leaves in a game never repeat either, and that is what costs
    /// an encoder most.
    pub fn frame(&self, index: usize) -> Vec<u8> {
        let (left, top) = (STEP.0 * index, STEP.1 * index);
        let mut out = Vec::with_capacity(self.width * self.height * 3 / 2);
        for (plane, top, rows) in
            [(&self.luma, top, self.height), (&self.chroma, top / 2, self.height / 2)]
        {
            for row in top..top + rows {
                let start = row * self.stride + left;
                out.extend_from_slice(&plane[start..start + self.width]);
            }
        }
        for (i, luma) in out[..self.width * self.height].iter_mut().enumerate() {
            let (x, y) = ((i % self.width) as u32, (i / self.width) as u32);
            // Patches with and without grain, two pixels wide.
            if hash(x / 128, y / 128, 6) & 3 == 0 {
                *luma += (hash(x / 2, y / 2, 7 + index as u32) & GRAIN) as u8;
            }
        }
        out
    }
}

/// The order in which frames are shown: back and forth, so that the motion
/// never jumps.
pub fn order(n: usize) -> usize {
    let n = n % (2 * FRAMES - 2);
    if n < FRAMES { n } else { 2 * FRAMES - 2 - n }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_show_the_same_picture_moved() {
        let picture = Picture::new(64, 32);
        assert_ne!(hash(0, 0, 6) & 3, 0, "this patch must have no grain");
        let (first, second) = (picture.frame(0), picture.frame(1));
        assert_eq!(first.len(), 64 * 32 * 3 / 2);
        // Pixel (6, 2) moves to the corner.
        assert_eq!(first[2 * 64 + 6], second[0]);
        assert_eq!(first[(32 + 1) * 64 + 6], second[32 * 64]);
    }

    #[test]
    fn the_motion_turns_around() {
        let shown: Vec<_> = (0..12).map(order).collect();
        assert_eq!(shown, [0, 1, 2, 3, 4, 5, 4, 3, 2, 1, 0, 1]);
    }
}
