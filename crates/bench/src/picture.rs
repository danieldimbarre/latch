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
    pub width: usize,
    pub height: usize,
    stride: usize,
    pixels: Vec<[u8; 3]>,
}

impl Picture {
    pub fn new(width: u32, height: u32) -> Self {
        let (width, height) = (width as usize, height as usize);
        let stride = width + STEP.0 * FRAMES;
        let rows = height + STEP.1 * FRAMES;
        let pixels = (0..rows * stride)
            .map(|i| {
                let (x, y) = (i % stride, i / stride);
                // Large shapes and texture, with hard edges where one shape
                // ends.
                let shape = noise(x, y, 256, 1);
                let detail = noise(x, y, 32, 2) / 2 + noise(x, y, 8, 3) / 4;
                let edge = if shape > 128 { 40 } else { 0 };
                let light = 16 + shape / 3 + detail / 2 + edge;
                let tint = |seed| noise(x, y, 128, seed) / 2 - 64;
                [3, 4, 5].map(|seed| (light + tint(seed)).clamp(0, 255) as u8)
            })
            .collect();
        Self { width, height, stride, pixels }
    }

    /// Frame `index` in NV12 without padding. Every frame has its own grain:
    /// light and leaves in a game never repeat either, and that is what costs
    /// an encoder most.
    pub fn frame(&self, index: usize) -> Vec<u8> {
        let (left, top) = (STEP.0 * index, STEP.1 * index);
        let mut out = Vec::with_capacity(self.width * self.height * 4);
        for y in 0..self.height {
            let start = (top + y) * self.stride + left;
            for (x, colour) in self.pixels[start..start + self.width].iter().enumerate() {
                let (x, y) = (x as u32, y as u32);
                // One patch in four has grain. The grain is two pixels wide.
                let grain = match hash(x / 128, y / 128, 6) & 3 {
                    0 => (hash(x / 2, y / 2, 7 + index as u32) & GRAIN) as u8,
                    _ => 0,
                };
                out.extend(colour.map(|value| value.saturating_add(grain)));
                out.push(255);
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
        assert_eq!(first.len(), 64 * 32 * 4);
        // Pixel (6, 2) moves to the corner.
        assert_eq!(first[(2 * 64 + 6) * 4..][..4], second[..4]);
    }

    #[test]
    fn the_motion_turns_around() {
        let shown: Vec<_> = (0..12).map(order).collect();
        assert_eq!(shown, [0, 1, 2, 3, 4, 5, 4, 3, 2, 1, 0, 1]);
    }
}
