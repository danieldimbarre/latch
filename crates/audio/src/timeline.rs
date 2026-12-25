//! Places audio packets on the session timeline.

use std::collections::VecDeque;

use crate::SAMPLE_RATE;

pub type Frame = [f32; 2];

/// Deviations above this are gaps or overlaps, not clock drift: 20 ms.
const JUMP: i64 = 960;
/// Drift is corrected once it exceeds 1 ms.
const TOLERANCE: f32 = 48.0;
/// Nobody is silent for this long: the computer slept. 30 s.
pub const SLEPT: i64 = 30 * SAMPLE_RATE as i64;

/// A queue whose elements have absolute sample positions. Gaps become silence,
/// overlaps are dropped and slow drift between the clock of a sound device and
/// the system clock is removed one sample at a time.
#[derive(Default)]
pub struct Timeline {
    frames: VecDeque<Frame>,
    start: i64,
    drift: f32,
}

impl Timeline {
    pub fn new(start: i64) -> Self {
        Self { start, ..Default::default() }
    }

    fn end(&self) -> i64 {
        self.start + self.frames.len() as i64
    }

    /// Adds a packet whose first frame belongs to position `at`. If the computer
    /// slept before it, a new timeline has to take over, because the silence of a
    /// night takes gigabytes.
    pub fn write(&mut self, at: i64, packet: &[Frame]) {
        let error = at - self.end();
        if error > SLEPT {
            return;
        }
        if error.abs() > JUMP || self.frames.is_empty() {
            self.drift = 0.0;
            if error >= 0 {
                self.frames.extend(std::iter::repeat_n([0.0; 2], error as usize));
                self.frames.extend(packet);
            } else {
                self.frames.extend(packet.iter().skip(-error as usize));
            }
            return;
        }
        // Timestamps jitter by a fraction of a packet, so only the average counts.
        self.drift += (error as f32 - self.drift) * 0.05;
        if self.drift.abs() < TOLERANCE || packet.len() < 3 {
            self.frames.extend(packet);
            return;
        }
        // Stretch or shrink the packet by one sample. At 480 samples per packet
        // this changes the pitch by 0.2 %, which is far below what is audible.
        let len = if self.drift > 0.0 { packet.len() + 1 } else { packet.len() - 1 };
        let step = (packet.len() - 1) as f32 / (len - 1) as f32;
        self.frames.extend((0..len).map(|i| {
            let x = i as f32 * step;
            let (a, t) = (x as usize, x.fract());
            let b = (a + 1).min(packet.len() - 1);
            [0, 1].map(|c| packet[a][c] + (packet[b][c] - packet[a][c]) * t)
        }));
    }

    /// Removes the next frames into `out`, with silence where data is missing.
    /// Returns false if there was no data at all.
    pub fn read(&mut self, out: &mut [Frame]) -> bool {
        let have = self.frames.len().min(out.len());
        for (to, from) in out.iter_mut().zip(self.frames.drain(..have)) {
            *to = from;
        }
        out[have..].fill([0.0; 2]);
        self.start += out.len() as i64;
        have > 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(t: &mut Timeline, n: usize) -> Vec<f32> {
        let mut out = vec![[9.0; 2]; n];
        t.read(&mut out);
        out.iter().map(|f| f[0]).collect()
    }

    #[test]
    fn gaps_are_silent_and_overlaps_are_dropped() {
        let mut t = Timeline::new(100);
        t.write(102, &[[1.0; 2]; 3]);
        assert_eq!(read(&mut t, 7), [0.0, 0.0, 1.0, 1.0, 1.0, 0.0, 0.0]);
        // 107 comes next, so three of these five frames are too late.
        t.write(104, &[[2.0; 2]; 5]);
        assert_eq!(read(&mut t, 3), [2.0, 2.0, 0.0]);
    }

    /// Two devices, one 100 ppm fast and one 100 ppm slow, over 20 minutes.
    #[test]
    fn drift_never_grows_beyond_a_few_milliseconds() {
        for rate in [48_004.8f64, 47_995.2] {
            let mut t = Timeline::new(0);
            let packet = [[0.5; 2]; 480];
            let mut worst = 0;
            for n in 0..120_000i64 {
                let at = (n as f64 * 480.0 / rate * 48_000.0).round() as i64 + n % 7 - 3;
                t.write(at, &packet);
                worst = worst.max((at + 480 - t.end()).abs());
                if n % 4 == 3 {
                    let keep = t.frames.len().saturating_sub(4800);
                    assert!(read(&mut t, keep).iter().all(|v| *v == 0.5 || n < 8));
                }
            }
            assert!(worst < 144, "off by {worst} samples at {rate} Hz");
        }
    }

    #[test]
    fn a_night_is_not_filled_with_silence() {
        let mut t = Timeline::new(0);
        t.write(0, &[[1.0; 2]; 480]);
        t.write(8 * 3600 * 48_000, &[[2.0; 2]; 480]);
        assert_eq!(t.frames.len(), 480);
    }

    #[test]
    fn a_pause_does_not_shift_later_sound() {
        let mut t = Timeline::new(0);
        t.write(0, &[[1.0; 2]; 480]);
        t.write(48_000, &[[2.0; 2]; 480]);
        let all = read(&mut t, 48_480);
        assert_eq!((all[479], all[480], all[47_999], all[48_000]), (1.0, 0.0, 0.0, 2.0));
    }
}
