//! Processor time from the cycle counter. The times that Windows keeps move in
//! steps of 15 ms, too coarse for an encoder that needs 50 µs per frame.

use std::time::{Duration, Instant};

use windows::Win32::System::{
    Threading::{GetCurrentProcess, GetCurrentThread},
    WindowsProgramming::{QueryProcessCycleTime, QueryThreadCycleTime},
};

/// Cycles per microsecond.
pub struct Clock(f64);

impl Clock {
    pub fn new() -> Self {
        let (start, before) = (Instant::now(), thread());
        while start.elapsed() < Duration::from_millis(20) {
            std::hint::spin_loop();
        }
        // An interrupted loop counts too few cycles, but 20 ms average it out.
        Self((thread() - before) as f64 / start.elapsed().as_secs_f64() / 1e6)
    }

    /// Microseconds of processor time that this process spent in `work`.
    pub fn time(&self, work: impl FnOnce()) -> f64 {
        let before = process();
        work();
        (process() - before) as f64 / self.0
    }
}

fn thread() -> u64 {
    let mut cycles = 0;
    // SAFETY: the out pointer is valid.
    let _ = unsafe { QueryThreadCycleTime(GetCurrentThread(), &mut cycles) };
    cycles
}

fn process() -> u64 {
    let mut cycles = 0;
    // SAFETY: the out pointer is valid.
    let _ = unsafe { QueryProcessCycleTime(GetCurrentProcess(), &mut cycles) };
    cycles
}
