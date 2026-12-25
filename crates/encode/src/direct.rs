use std::time::Duration;

use latch_core::media::TICKS_PER_SECOND;

/// Decides which pictures the encoder reads straight from Windows.
///
/// That spares the game the conversion, but such a picture is gone afterwards and
/// cannot be repeated. So it is only done while new pictures keep coming, and
/// one of them is converted now and then. Windows also gets each of these
/// pictures back late. If the GPU needs too long, the next ones would get lost.
#[derive(Default)]
pub struct Direct {
    /// Pictures in a row that came soon after the one before.
    flow: u32,
    /// Grows with every picture that took long, and shrinks with the others.
    slow: u32,
    /// Whether the last one took long.
    late: bool,
    /// Pictures until it is tried again.
    rest: u32,
    /// All pictures, and those that were read from Windows.
    pub pictures: (u64, u64),
}

impl Direct {
    /// A picture later than this after the last one ends the flow.
    const SOON: i64 = TICKS_PER_SECOND / 10;
    /// Pictures of a flow before the first direct one, and between two that are
    /// converted.
    const FLOW: u32 = 30;
    /// So many more slow pictures than others are too many.
    const TOO_SLOW: u32 = 30;
    /// Five minutes at 60 fps.
    const REST: u32 = 18_000;

    /// Counts a picture that came `gap` after the one before. Returns whether the
    /// encoder may read it from Windows.
    pub fn next(&mut self, gap: i64) -> bool {
        self.pictures.0 += 1;
        self.rest = self.rest.saturating_sub(1);
        self.flow = if gap < Self::SOON { self.flow + 1 } else { 0 };
        self.rest == 0 && self.flow > Self::FLOW && !self.flow.is_multiple_of(Self::FLOW)
    }

    /// Learns that a picture was held for `time`. Returns whether that was one too
    /// many.
    pub fn held(&mut self, time: Duration, frame: Duration) -> bool {
        self.pictures.1 += 1;
        self.late = time > frame * 3 / 4;
        self.slow = if self.late { self.slow + 1 } else { self.slow.saturating_sub(1) };
        let too_slow = self.slow >= Self::TOO_SLOW;
        if too_slow {
            (self.slow, self.rest) = (0, Self::REST);
        }
        too_slow
    }

    /// Whether the picture before was held for so long that Windows could not
    /// deliver the next ones. Asked once per picture.
    pub fn was_late(&mut self) -> bool {
        std::mem::take(&mut self.late)
    }

    /// The flow is over, however soon the next picture comes.
    pub fn interrupt(&mut self) {
        self.flow = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pictures that came at once after the one before, and how many of them the
    /// encoder read from Windows.
    fn flow(direct: &mut Direct, pictures: u32) -> u32 {
        (0..pictures).map(|_| direct.next(TICKS_PER_SECOND / 60) as u32).sum()
    }

    #[test]
    fn only_a_steady_flow_is_read_from_windows() {
        let mut direct = Direct::default();
        assert_eq!(flow(&mut direct, Direct::FLOW), 0);
        // One of thirty is converted, so that there is always one to repeat.
        assert_eq!(flow(&mut direct, 300), 290);
        // A text cursor that blinks, or a page that is scrolled now and then.
        assert!(!(0..100).any(|_| direct.next(TICKS_PER_SECOND / 2)));
        assert_eq!(flow(&mut direct, 40), 10);
        assert!(!direct.next(i64::MAX));
        // A capture that starts again.
        flow(&mut direct, 100);
        direct.interrupt();
        assert_eq!(flow(&mut direct, Direct::FLOW), 0);
    }

    #[test]
    fn a_slow_gpu_gives_the_pictures_back_at_once() {
        let mut direct = Direct::default();
        let frame = Duration::from_millis(16);
        flow(&mut direct, 100);
        // Now and then a slow one does no harm.
        assert!(!(0..3000).any(|n| direct.held(frame * if n % 3 == 0 { 2 } else { 1 } / 2, frame)));
        assert!(!direct.was_late());
        let needed = (1..).find(|_| direct.held(frame, frame)).unwrap();
        assert!((Direct::TOO_SLOW - 1..=Direct::TOO_SLOW).contains(&needed));
        assert!(direct.was_late() && !direct.was_late());
        assert_eq!(flow(&mut direct, Direct::REST - 1), 0);
        assert!(flow(&mut direct, 100) > 90, "it is tried again later");
    }
}
