//! A microphone that costs little while it is silent.
//!
//! As long as somebody records a microphone, Windows runs noise suppression and
//! other effects for it in audiodg.exe. That takes about half of what the rest
//! of the recording takes, also while a wireless headset is off and delivers
//! nothing but zeros. In raw mode there are no effects. So a microphone is
//! recorded in that mode while all of its samples are zero, where the effects
//! change nothing.
//!
//! Opening one takes up to 50 ms. Windows keeps the sound of programs for 30 ms
//! only, so the audio thread leaves that to another one.

use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, TryRecvError, sync_channel},
    time::Duration,
};

use windows::{
    Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize},
    core::{Error, Result},
};

use crate::{SAMPLE_RATE, timeline::Frame, wasapi::Stream};

/// Zeros in a row, in frames, after which the raw mode is worth a change. Going
/// there and back costs as much as the normal mode for two seconds.
const PATIENCE: usize = 5 * SAMPLE_RATE as usize;

/// What another thread does for the audio thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Task {
    /// Opens the microphone normally.
    Normal,
    /// Opens it in raw mode if it is silent there too.
    Raw,
    /// Finds out whether the raw mode delivers sound at all.
    Proof,
}

struct Done(Result<Option<Stream>>);

// SAFETY: COM objects of the multithreaded apartment can be used by all of its
// threads, and both threads belong to it.
unsafe impl Send for Done {}

pub struct Microphone {
    id: String,
    /// The microphones whose raw mode delivered sound once, one in each line.
    list: PathBuf,
    /// `None` until it is open.
    stream: Option<Stream>,
    work: Option<(Task, Receiver<Done>)>,
    plan: Plan,
    seam: Seam,
}

impl Microphone {
    /// `id` comes from `microphone_id`. The file with the list of microphones is
    /// kept in `folder`.
    pub fn new(id: String, folder: &Path) -> Result<Self> {
        let list = folder.join("microphones.txt");
        let proven = fs::read_to_string(&list).is_ok_and(|all| all.lines().any(|l| l == id));
        let plan = Plan { proven, ..Plan::default() };
        let mut this = Self { id, list, stream: None, work: None, plan, seam: Seam::default() };
        this.start(Task::Normal)?;
        Ok(this)
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    fn start(&mut self, task: Task) -> Result<()> {
        let id = self.id.clone();
        let (give, take) = sync_channel(1);
        let work = move || {
            // SAFETY: released on the same thread. By then the stream belongs to
            // the audio thread, or it is gone if that one has ended.
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                let _ = give.send(Done(work(task, &id)));
                CoUninitialize();
            }
        };
        let thread = std::thread::Builder::new().name("microphone".into()).stack_size(256 << 10);
        thread.spawn(work)?;
        self.work = Some((task, take));
        Ok(())
    }

    /// What the other thread has done, if it is ready.
    fn done(&mut self) -> Option<(Task, Result<Option<Stream>>)> {
        let (task, result) = self.work.as_ref()?;
        let done = match result.try_recv() {
            Ok(done) => (*task, done.0),
            Err(TryRecvError::Disconnected) => (*task, Err(Error::empty())),
            Err(TryRecvError::Empty) => return None,
        };
        self.work = None;
        Some(done)
    }

    /// Like [`Stream::read`]. An error means that the device is gone.
    pub fn read(&mut self, mut sink: impl FnMut(i64, &[Frame])) -> Result<()> {
        // Asked before the old stream is read. So that one reaches at least as
        // far as the start of the new one.
        let done = self.done();
        if let Some(stream) = &mut self.stream {
            stream.read(|at, frames| {
                self.plan.hear(frames);
                let (at, frames) = self.seam.pass(at, frames);
                if !frames.is_empty() {
                    sink(at, frames);
                }
            })?;
        }
        if let Some((task, result)) = done {
            match result {
                Err(e) if task == Task::Normal => return Err(e),
                Err(_) => self.plan.fail(),
                Ok(Some(stream)) => {
                    self.stream = Some(stream);
                    self.plan.raw = task == Task::Raw;
                    self.seam.open = true;
                }
                Ok(None) => {
                    self.plan.proven = true;
                    self.remember();
                }
            }
        }
        if self.work.is_none()
            && let Some(task) = self.plan.next()
        {
            self.start(task)?;
        }
        Ok(())
    }

    fn remember(&self) {
        let file = fs::OpenOptions::new().create(true).append(true).open(&self.list);
        // Without the file there is a new proof the next time.
        let _ = file.and_then(|mut file| writeln!(file, "{}", self.id));
    }
}

fn work(task: Task, id: &str) -> Result<Option<Stream>> {
    let mut stream = Stream::microphone(id, task != Task::Normal)?;
    if task == Task::Normal {
        // The old stream goes on until this one has its first packet.
        for _ in 0..20 {
            if stream.ready()? {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        return Ok(Some(stream));
    }
    // Silence takes 0.2 seconds to believe. Sound may take a second to come.
    let (mut heard, mut sound) = (0, false);
    for _ in 0..if task == Task::Raw { 10 } else { 50 } {
        std::thread::sleep(Duration::from_millis(20));
        stream.read(|_, frames| {
            heard += frames.len();
            sound |= frames.iter().any(|f| *f != [0.0; 2]);
        })?;
        if sound {
            break;
        }
    }
    match task {
        Task::Raw if !sound && heard >= SAMPLE_RATE as usize / 10 => Ok(Some(stream)),
        Task::Proof if sound => Ok(None),
        _ => Err(Error::empty()),
    }
}

/// Decides when the mode has to change.
#[derive(Default)]
struct Plan {
    raw: bool,
    /// The raw mode delivered sound once. A driver might have one that never
    /// does, and then nobody would notice that the microphone is on again.
    proven: bool,
    /// Whether there was sound since the last decision.
    sound: bool,
    /// Zeros in a row, in frames.
    zeros: usize,
    fails: u32,
    /// Frames until the next attempt after a failed one.
    pause: usize,
}

impl Plan {
    fn hear(&mut self, frames: &[Frame]) {
        let zeros = frames.iter().rev().take_while(|f| **f == [0.0; 2]).count();
        if zeros < frames.len() {
            (self.sound, self.zeros) = (true, zeros);
        } else {
            self.zeros += zeros;
        }
        self.pause = self.pause.saturating_sub(frames.len());
    }

    fn next(&mut self) -> Option<Task> {
        let sound = std::mem::take(&mut self.sound);
        if self.raw {
            return sound.then_some(Task::Normal);
        }
        if self.pause > 0 {
            return None;
        }
        if self.proven {
            (self.zeros >= PATIENCE).then_some(Task::Raw)
        } else {
            sound.then_some(Task::Proof)
        }
    }

    /// Waits twice as long as the last time, up to an hour and a half.
    fn fail(&mut self) {
        self.pause = PATIENCE << self.fails;
        self.fails = (self.fails + 1).min(10);
    }
}

/// Joins two streams of the same microphone. Both have the same time stamps.
#[derive(Default)]
struct Seam {
    /// Time behind the last frame, in units of 100 ns.
    end: i64,
    /// A new stream has begun. Its first frames may be known already.
    open: bool,
}

impl Seam {
    /// The part that is new.
    fn pass<'a>(&mut self, at: i64, frames: &'a [Frame]) -> (i64, &'a [Frame]) {
        const RATE: i64 = SAMPLE_RATE as i64;
        let mut known = 0;
        if self.open {
            // The first stream of all follows a gap as long as Windows is running.
            let since = (self.end - at).saturating_mul(RATE) / 10_000_000;
            known = since.clamp(0, frames.len() as i64) as usize;
            self.open = known == frames.len();
        }
        let at = at + known as i64 * 10_000_000 / RATE;
        let frames = &frames[known..];
        if !frames.is_empty() {
            self.end = at + frames.len() as i64 * 10_000_000 / RATE;
        }
        (at, frames)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{counter, wasapi::microphones};

    const SOUND: [Frame; 480] = [[0.1; 2]; 480];
    const ZEROS: [Frame; 480] = [[0.0; 2]; 480];

    #[test]
    fn only_a_silent_microphone_is_recorded_raw() {
        let mut plan = Plan { proven: true, ..Plan::default() };
        for n in 1..PATIENCE / 480 {
            plan.hear(&ZEROS);
            assert_eq!(plan.next(), None, "after {n} packets");
        }
        plan.hear(&SOUND);
        assert_eq!(plan.next(), None);
        // One sample of sound at any place counts.
        let mut packet = ZEROS;
        packet[3][1] = -1e-9;
        for _ in 0..PATIENCE / 480 {
            plan.hear(&packet);
            packet = ZEROS;
            assert_eq!(plan.next(), None);
        }
        plan.hear(&ZEROS);
        assert_eq!(plan.next(), Some(Task::Raw));
        plan.raw = true;
        plan.hear(&ZEROS);
        assert_eq!(plan.next(), None);
        plan.hear(&[[0.0; 2], [1e-9, 0.0], [0.0; 2]]);
        assert_eq!(plan.next(), Some(Task::Normal));
    }

    #[test]
    fn the_raw_mode_has_to_prove_itself_and_failures_wait_longer() {
        let mut plan = Plan::default();
        for _ in 0..2 * PATIENCE / 480 {
            plan.hear(&ZEROS);
            assert_eq!(plan.next(), None);
        }
        for wait in [0, 1, 2, 4] {
            for _ in 0..wait * PATIENCE / 480 {
                assert_eq!(plan.next(), None);
                plan.hear(&SOUND);
            }
            plan.hear(&SOUND);
            assert_eq!(plan.next(), Some(Task::Proof));
            plan.fail();
        }
    }

    #[test]
    fn a_new_stream_goes_on_where_the_last_one_ended() {
        let packets: Vec<_> = (0..8).map(|n| [[n as f32; 2]; 480]).collect();
        let mut seam = Seam::default();
        let mut all = Vec::new();
        let mut write = |seam: &mut Seam, n: usize, shift: i64| {
            let (at, frames) = seam.pass(5_000_000 + n as i64 * 100_000 + shift, &packets[n]);
            all.extend(frames.iter().map(|f| (at, f[0])));
        };
        for n in 0..4 {
            write(&mut seam, n, 0);
        }
        // The new one starts two packets and a bit before that.
        seam.open = true;
        for n in 1..6 {
            write(&mut seam, n, 50_000);
        }
        assert_eq!(all.len(), 480 * 6 + 240);
        assert!(all.is_sorted_by_key(|f| f.0));
        // Later packets pass as they are, even if their time stamps jitter.
        let (at, frames) = seam.pass(5_000_000, &packets[7]);
        assert_eq!((at, frames.len()), (5_000_000, 480));
        // Nothing is known at the start, even if Windows runs for a year.
        let year = 365 * 86_400 * 10_000_000;
        let mut seam = Seam { open: true, ..Seam::default() };
        assert_eq!(seam.pass(year, &packets[0]).1.len(), 480);
    }

    /// Prints times and levels only. Nothing is kept.
    #[test]
    #[ignore = "records every microphone for some seconds"]
    fn changes_of_the_mode_leave_no_hole() {
        // SAFETY: the test ends with the thread.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).unwrap() };
        let folder = std::env::temp_dir().join("latch-microphone-test");
        fs::create_dir_all(&folder).unwrap();
        // A new one, one that was silent for a while, and one in raw mode.
        for (device, start) in microphones().unwrap().iter().flat_map(|d| [(d, 0), (d, 1), (d, 2)])
        {
            let mut microphone = Microphone::new(device.id.clone(), &folder).unwrap();
            microphone.plan.proven = start > 0;
            microphone.plan.zeros = if start == 1 { PATIENCE } else { 0 };
            if start == 2 {
                microphone.stream = Some(Stream::microphone(&device.id, true).unwrap());
                microphone.plan.raw = true;
                microphone.work = None;
            }
            let (mut end, mut hole, mut frames, mut peak, mut slowest) = (0, 0i64, 0, 0f32, 0);
            let (begin, mut raw, mut changes) = (counter(), start == 2, Vec::new());
            while counter() - begin < 30_000_000 {
                std::thread::sleep(Duration::from_millis(20));
                let before = counter();
                let mut sink = |at: i64, packet: &[Frame]| {
                    if end != 0 {
                        hole = hole.max((at - end).abs());
                    }
                    end = at + packet.len() as i64 * 10_000_000 / SAMPLE_RATE as i64;
                    frames += packet.len();
                    peak = packet.iter().flatten().fold(peak, |p, v| p.max(v.abs()));
                };
                microphone.read(&mut sink).unwrap();
                slowest = slowest.max(counter() - before);
                if microphone.plan.raw != raw {
                    raw = !raw;
                    changes.push(((before - begin) / 10_000, raw));
                }
            }
            println!(
                "{} {start}: peak {peak:.1e}, {:.2} s, largest hole {:.2} ms, slowest call {:.1} \
                 ms, proven {}, changes to raw {changes:?}",
                device.name,
                frames as f64 / SAMPLE_RATE as f64,
                hole as f64 / 1e4,
                slowest as f64 / 1e4,
                microphone.plan.proven,
            );
            assert!(hole < 20_000, "a hole of {hole}");
            let silent = peak == 0.0;
            assert_eq!(raw, silent && start > 0);
            assert_eq!(microphone.plan.proven, !silent || start > 0);
            let _ = fs::remove_file(&microphone.list);
        }
        let _ = fs::remove_dir(&folder);
    }
}
