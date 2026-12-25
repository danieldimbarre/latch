//! What each frame is predicted from. No frame waits for a later one, so there
//! are no B-frames, and the picture can go back to Windows at once.
//!
//! docs/proofs/Follow.lean shows that the textures and the memory of a decoder
//! are always enough, and that fewer never would be.

/// Every eighth frame since the key frame is an anchor.
const ROUND: u32 = 8;
/// The one before and the last two anchors.
pub const REFERENCES: usize = 3;
/// Textures for rebuilt pictures: the references and the new one.
pub const TEXTURES: usize = REFERENCES + 1;
/// How much coarser than the key frame each frame of a round is. Many frames
/// are predicted from the anchor, which comes last, so it is the best one.
const COARSER: [i8; ROUND as usize] = [5, 4, 5, 4, 5, 4, 5, 1];

/// The frames that frame `n` is predicted from, the newest first. Exactly these
/// are needed by it and all later ones.
pub fn references(n: u32) -> impl Iterator<Item = u32> {
    let anchor = n.saturating_sub(2) / ROUND * ROUND;
    let before = (n >= 1).then(|| n - 1);
    let last = (n >= 2).then_some(anchor);
    before.into_iter().chain(last).chain((anchor >= ROUND).then(|| anchor - ROUND))
}

/// Where a frame comes in the stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    /// Frames since the key frame. That one has number 0.
    pub number: u32,
    pub coarser: i8,
    /// The texture for the rebuilt picture.
    pub texture: u8,
    /// Number and texture of the references.
    from: [(u32, u8); REFERENCES],
    count: usize,
}

impl Place {
    pub fn from(&self) -> &[(u32, u8)] {
        &self.from[..self.count]
    }
}

#[derive(Default)]
pub struct Order {
    next: u32,
    /// The frame in each texture.
    held: [Option<u32>; TEXTURES],
}

impl Order {
    /// The place of the next frame.
    pub fn next(&mut self, key: bool) -> Place {
        if key {
            *self = Self::default();
        }
        let number = self.next;
        let (mut from, mut count) = ([(0, 0); REFERENCES], 0);
        for n in references(number) {
            let texture = self.held.iter().position(|held| *held == Some(n));
            from[count] = (n, texture.expect("every reference is held") as u8);
            count += 1;
        }
        let used = |t: &u8| from[..count].iter().any(|r| r.1 == *t);
        let texture = (0..TEXTURES as u8).find(|t| !used(t)).expect("one more than references");
        self.held[texture as usize] = Some(number);
        self.next += 1;
        let coarser = if number == 0 { 0 } else { COARSER[((number - 1) % ROUND) as usize] };
        Place { number, coarser, texture, from, count }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_needs_the_one_before_and_two_anchors() {
        let from = |n| references(n).collect::<Vec<_>>();
        assert_eq!(from(0), []);
        assert_eq!(from(1), [0]);
        assert_eq!(from(2), [1, 0]);
        assert_eq!(from(9), [8, 0]);
        assert_eq!(from(10), [9, 8, 0]);
        assert_eq!(from(17), [16, 8, 0]);
        assert_eq!(from(18), [17, 16, 8]);
        assert_eq!(from(119), [118, 112, 104]);
    }

    /// The same as `texture_is_free` and `needed` in the proof.
    #[test]
    fn nothing_is_overwritten_that_is_still_needed() {
        let mut order = Order::default();
        let mut held = [None; TEXTURES];
        for (i, key) in (0..700).map(|i| (i, i % 300 == 0 || i == 5)) {
            let place = order.next(key);
            if key {
                held = [None; TEXTURES];
            }
            assert_eq!(place.number == 0, key, "frame {i}");
            for (n, texture) in place.from() {
                assert_eq!(held[*texture as usize], Some(*n), "frame {i}");
            }
            held[place.texture as usize] = Some(place.number);
            for n in references(place.number + 1) {
                assert!(held.contains(&Some(n)), "frame {i} lost {n}");
            }
        }
    }
}
