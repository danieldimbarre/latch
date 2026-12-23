//! Lets long clips take turns on the disk.
//!
//! A clip of twenty minutes is a copy of gigabytes. Eight of them at once took
//! more than two minutes each, because they shared the speed of one drive. Now
//! the first one is written alone. Whoever presses the key again meanwhile gets
//! one more clip that ends at the last press, not one for every press.
//!
//! Until the first one has made it, the oldest waiting clip stays. It is what
//! still shows the first press if writing fails.

use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{Mutex, PoisonError},
    time::Instant,
};

use latch_core::ring::Snapshot;

/// What to save and where.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipRequest {
    /// The whole buffer if missing.
    pub seconds: Option<u32>,
    pub folder: PathBuf,
    /// Game or program the clip is named after.
    pub name: String,
}

pub type Saved = Result<PathBuf, String>;
pub type Done = Box<dyn FnOnce(Saved) + Send>;

/// What a clip shows, and for whom.
#[derive(Clone, Debug)]
pub struct Span {
    pub request: ClipRequest,
    /// Session ticks of the first and the last picture.
    pub start: i64,
    pub end: i64,
}

impl Span {
    /// Whether `later` can take the place of this waiting clip. Nothing may get
    /// lost, so `earlier` has to show what only this one would have shown.
    fn gives_way_to(&self, later: &Span, earlier: &Span) -> bool {
        earlier.request == self.request
            && self.request == later.request
            && earlier.start <= self.start
            && self.end <= later.end
            && later.start <= earlier.end
    }
}

/// A clip that is ready to be written.
pub struct Clip {
    pub span: Span,
    /// File name without the ending.
    pub stem: String,
    pub header: Vec<u8>,
    pub snapshot: Snapshot,
    /// When the key was pressed.
    pub pressed: Instant,
    /// Everybody who asked for it.
    pub done: Vec<Done>,
}

#[derive(Default)]
struct State {
    running: bool,
    /// Sorted by their end.
    waiting: VecDeque<Clip>,
}

impl State {
    fn wait(&mut self, clip: Clip) {
        // Presses in quick succession can arrive here in any order.
        let at = self.waiting.partition_point(|other| other.span.end <= clip.span.end);
        self.waiting.insert(at, clip);
        let mut at = 1;
        while at + 1 < self.waiting.len() {
            let [earlier, this, later] = [at - 1, at, at + 1].map(|i| &self.waiting[i].span);
            if this.gives_way_to(later, earlier) {
                self.join(at);
            } else {
                at += 1;
            }
        }
    }

    /// Hands the callbacks of a waiting clip to the one behind it.
    fn join(&mut self, at: usize) {
        if let Some(clip) = self.waiting.remove(at) {
            self.waiting[at].done.extend(clip.done);
        }
    }

    /// The clip to write next, after `written` has been saved.
    fn next(&mut self, written: Option<&Span>) -> Option<Clip> {
        while let (Some(written), Some(first), Some(second)) =
            (written, self.waiting.front(), self.waiting.get(1))
            && first.span.gives_way_to(&second.span, written)
        {
            self.join(0);
        }
        let next = self.waiting.pop_front();
        self.running = next.is_some();
        next
    }
}

#[derive(Default)]
pub struct Saves(Mutex<State>);

impl Saves {
    /// Writes the clip and those that arrive meanwhile. If another thread is
    /// already doing that, this leaves the clip to it and returns.
    pub fn add(&self, clip: Clip, write: impl Fn(&Clip) -> Saved) {
        let mut next = {
            let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            if state.running {
                return state.wait(clip);
            }
            state.running = true;
            Some(clip)
        };
        while let Some(clip) = next {
            let result = write(&clip);
            for done in clip.done {
                done(result.clone());
            }
            let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            next = state.next(result.is_ok().then_some(&clip.span));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use latch_core::{
        media::{Packet, TICKS_PER_SECOND},
        ring::{Limits, Ring},
    };
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering::Relaxed},
        mpsc,
    };

    fn request() -> ClipRequest {
        ClipRequest { seconds: None, folder: "clips".into(), name: "Game".into() }
    }

    fn span(start: i64, end: i64) -> Span {
        Span { request: request(), start, end }
    }

    fn clip(start: i64, end: i64, done: impl FnOnce(Saved) + Send + 'static) -> Clip {
        let mut ring = Ring::new(Limits { seconds: 60, max_bytes: u64::MAX }, 0, false);
        let dts = TICKS_PER_SECOND;
        ring.push(Packet { track: 0, key: true, dts, composition_offset: 0, data: &[1; 64] });
        Clip {
            span: span(start, end),
            stem: format!("{start}-{end}"),
            header: Vec::new(),
            snapshot: ring.snapshot(dts, 60).unwrap(),
            pressed: Instant::now(),
            done: vec![Box::new(done)],
        }
    }

    #[test]
    fn a_later_clip_replaces_a_waiting_one_only_if_nothing_is_lost() {
        let running = span(0, 1200);
        assert!(span(20, 1220).gives_way_to(&span(60, 1260), &running));
        assert!(span(1200, 2400).gives_way_to(&span(1200, 2400), &running));
        // The later one starts after the running one ends, so the time between
        // the two would be missing.
        assert!(!span(1190, 2390).gives_way_to(&span(1201, 2401), &running));
        // The waiting one reaches further back than the running one.
        assert!(!span(0, 1220).gives_way_to(&span(60, 1260), &span(10, 1210)));
        // It is not later.
        assert!(!span(60, 1260).gives_way_to(&span(20, 1220), &running));
        // Other length, game or folder.
        for change in [
            |r: &mut ClipRequest| r.seconds = Some(300),
            |r: &mut ClipRequest| r.name = "Other".into(),
            |r: &mut ClipRequest| r.folder = "other".into(),
        ] {
            let (old, new) = (span(20, 1220), span(60, 1260));
            for which in 0..3 {
                let mut all = [old.clone(), new.clone(), running.clone()];
                change(&mut all[which].request);
                assert!(!all[0].gives_way_to(&all[1], &all[2]));
            }
        }
    }

    /// Presses `keys` while the first clip is being written. The first `failures`
    /// clips fail. Returns what was tried and what everybody was told.
    fn press(keys: &[(i64, i64)], failures: usize) -> (Vec<String>, Vec<(i64, Saved)>) {
        let saves = Arc::new(Saves::default());
        let (told, answers) = mpsc::channel();
        let (written, files) = mpsc::channel();
        let make = |&(start, end): &(i64, i64)| {
            let told = told.clone();
            clip(start, end, move |result| told.send((end, result)).unwrap())
        };
        let waiting = Mutex::new(keys[1..].iter().map(make).collect::<Vec<_>>());
        let left = AtomicUsize::new(failures);
        saves.add(make(&keys[0]), |clip| {
            for later in waiting.lock().unwrap().drain(..) {
                saves.add(later, |_| panic!("two clips are written at once"));
            }
            written.send(clip.stem.clone()).unwrap();
            match left.try_update(Relaxed, Relaxed, |left| left.checked_sub(1)) {
                Ok(_) => Err("full".into()),
                Err(_) => Ok(clip.stem.clone().into()),
            }
        });
        drop((told, written));
        assert!(!saves.0.lock().unwrap().running);
        (files.try_iter().collect(), answers.try_iter().collect())
    }

    #[test]
    fn presses_during_a_save_become_one_clip() {
        // The third and fourth press overtook each other.
        let keys = [(0, 1200), (5, 1205), (15, 1215), (10, 1210), (100, 1300)];
        let (files, mut answers) = press(&keys, 0);
        assert_eq!(files, ["0-1200", "100-1300"]);
        answers.sort_by_key(|(end, _)| *end);
        let expected = [1200, 1205, 1210, 1215, 1300]
            .map(|end| (end, Ok(PathBuf::from(if end == 1200 { "0-1200" } else { "100-1300" }))));
        assert_eq!(answers, expected);
    }

    #[test]
    fn everybody_hears_of_a_failure() {
        let (files, answers) = press(&[(0, 1200), (5, 1205), (15, 1215)], usize::MAX);
        assert_eq!(files.len(), 3);
        assert_eq!(answers.len(), 3);
        assert!(answers.iter().all(|(_, result)| result == &Err("full".into())));
    }

    #[test]
    fn a_failure_does_not_cost_what_the_waiting_clips_show() {
        // Without 5-1205 the seconds from 5 to 100 would be gone.
        let keys = [(0, 1200), (5, 1205), (15, 1215), (100, 1300)];
        let (files, answers) = press(&keys, 1);
        assert_eq!(files, ["0-1200", "5-1205", "100-1300"]);
        assert_eq!(answers.len(), 4);
        assert_eq!(answers.iter().filter(|(_, result)| result.is_err()).count(), 1);
    }

    #[test]
    fn clips_that_do_not_overlap_are_all_written() {
        // The recording was paused in between.
        let (files, answers) = press(&[(0, 1200), (5, 1205), (3000, 4200)], 0);
        assert_eq!(files, ["0-1200", "5-1205", "3000-4200"]);
        assert_eq!(answers.len(), 3);
    }
}
