//! Lets long clips take turns on the disk.
//!
//! A clip of twenty minutes is a copy of gigabytes. Eight of them at once took
//! more than two minutes each, because they shared the speed of one drive. Now
//! the first one is written alone. Whoever presses the key again meanwhile gets
//! one more clip that ends at the last press, not one for every press.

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
    /// lost, so `running` has to show what only this one would have shown.
    fn gives_way_to(&self, later: &Span, running: &Span) -> bool {
        running.request == self.request
            && self.request == later.request
            && running.start <= self.start
            && self.end <= later.end
            && later.start <= running.end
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
    running: Option<Span>,
    waiting: VecDeque<Clip>,
}

impl State {
    fn wait(&mut self, mut clip: Clip) {
        if let (Some(running), Some(last)) = (&self.running, self.waiting.back_mut()) {
            // Presses in quick succession can arrive here in any order.
            if clip.span.end < last.span.end {
                std::mem::swap(last, &mut clip);
            }
            if last.span.gives_way_to(&clip.span, running) {
                clip.done.append(&mut last.done);
                *last = clip;
                return;
            }
        }
        self.waiting.push_back(clip);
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
            if state.running.is_some() {
                return state.wait(clip);
            }
            state.running = Some(clip.span.clone());
            Some(clip)
        };
        while let Some(clip) = next {
            let result = write(&clip);
            for done in clip.done {
                done(result.clone());
            }
            let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            next = state.waiting.pop_front();
            state.running = next.as_ref().map(|clip| clip.span.clone());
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
    use std::sync::{Arc, mpsc};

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

    /// Presses `keys` while the first clip is being written. Returns what was
    /// written and what everybody was told.
    fn press(keys: &[(i64, i64)], fail: bool) -> (Vec<String>, Vec<(i64, Saved)>) {
        let saves = Arc::new(Saves::default());
        let (told, answers) = mpsc::channel();
        let (written, files) = mpsc::channel();
        let make = |&(start, end): &(i64, i64)| {
            let told = told.clone();
            clip(start, end, move |result| told.send((end, result)).unwrap())
        };
        let waiting = Mutex::new(keys[1..].iter().map(make).collect::<Vec<_>>());
        saves.add(make(&keys[0]), |clip| {
            for later in waiting.lock().unwrap().drain(..) {
                saves.add(later, |_| panic!("two clips are written at once"));
            }
            written.send(clip.stem.clone()).unwrap();
            if fail { Err("full".into()) } else { Ok(clip.stem.clone().into()) }
        });
        drop((told, written));
        assert!(saves.0.lock().unwrap().running.is_none());
        (files.try_iter().collect(), answers.try_iter().collect())
    }

    #[test]
    fn presses_during_a_save_become_one_clip() {
        // The third and fourth press overtook each other.
        let keys = [(0, 1200), (5, 1205), (15, 1215), (10, 1210), (100, 1300)];
        let (files, mut answers) = press(&keys, false);
        assert_eq!(files, ["0-1200", "100-1300"]);
        answers.sort_by_key(|(end, _)| *end);
        let expected = [1200, 1205, 1210, 1215, 1300]
            .map(|end| (end, Ok(PathBuf::from(if end == 1200 { "0-1200" } else { "100-1300" }))));
        assert_eq!(answers, expected);
    }

    #[test]
    fn everybody_hears_of_a_failure() {
        let (files, answers) = press(&[(0, 1200), (5, 1205), (15, 1215)], true);
        assert_eq!(files.len(), 2);
        assert_eq!(answers.len(), 3);
        assert!(answers.iter().all(|(_, result)| result == &Err("full".into())));
    }

    #[test]
    fn clips_that_do_not_overlap_are_all_written() {
        // The recording was paused in between.
        let (files, answers) = press(&[(0, 1200), (5, 1205), (3000, 4200)], false);
        assert_eq!(files, ["0-1200", "5-1205", "3000-4200"]);
        assert_eq!(answers.len(), 3);
    }
}
