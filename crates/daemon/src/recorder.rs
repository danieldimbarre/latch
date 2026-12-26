//! Runs capture, encoder, audio and buffer, and saves clips from them.

use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicI64, AtomicU32, Ordering::Relaxed},
        mpsc,
    },
    thread::JoinHandle,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use latch_audio::{BLOCK, Engine, counter, units};
use latch_capture::{Duplication, Monitor, Target};
use latch_core::{
    config::{BufferMode, Config, EncoderPath},
    media::{AudioFormat, Epoch, Packet, TICKS_PER_AUDIO_SAMPLE, TICKS_PER_SECOND, VideoFormat},
    ring::{BlockStore, Frozen, Limits, Ring, Snapshot, SpillJob},
};
use latch_encode::{Backend, Direct, Encoded, Encoder, Settings, Sink};
use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE},
        System::{
            ProcessStatus::K32EmptyWorkingSet,
            SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
            Threading::*,
        },
    },
    core::w,
};

use crate::{
    clip, log,
    saves::{Clip, ClipRequest, Saved, Saves, Span},
    store::DiskStore,
    trust::Trust,
};

const MB: u64 = 1 << 20;
/// A static picture is still encoded this often, so that a clip never ends
/// long before the moment it was saved.
const HEARTBEAT: i64 = TICKS_PER_SECOND / 2;
/// Longest wait for a change on the screen. Saving a clip and stopping are
/// noticed only after it.
const PATIENCE: Duration = Duration::from_millis(100);
/// While the screen cannot be captured, a frame that is not there any more may
/// stand for this long. Much longer, and the replay would start again.
const AWAY: i64 = 2 * TICKS_PER_SECOND;
/// Time between two looks for a monitor that is missing. A picture that stays
/// away for longer than this is reported as an error.
const SEARCH: Duration = Duration::from_secs(5);
/// Seconds after which the start is over and its memory can be given back.
const SETTLED: i64 = 10;
/// A crash counts against the encoder without oneVPL for this long after it does
/// something for the first time.
const PROBATION: Duration = Duration::from_secs(60);
const LOST: &str = "a GPU reiniciou";
/// What helps when a laptop starts Latch on the wrong GPU.
const OTHER_GPU: &str = "o Windows abriu o Latch na outra placa de vídeo. Em Configurações, \
    Tela, Elementos gráficos, escolha economia de energia para o Latch";
/// Clips up to this size are quick to write and do not wait for longer ones.
const SHORT: u64 = 256 * MB;
/// Blocks of one megabyte that may wait for the disk.
const BACKLOG: usize = 8;

/// State shared by the threads of one recorder.
struct Shared {
    ring: Mutex<Ring>,
    jobs: mpsc::Sender<SpillJob>,
    store: Option<Arc<DiskStore>>,
    epoch: Epoch,
    video: Mutex<Video>,
    /// Why the buffer cannot be written to disk.
    disk: Mutex<Option<String>>,
    audio: Mutex<Vec<AudioFormat>>,
    /// Decode time of the newest sound that is there for every track. The
    /// largest value if there is no sound to wait for.
    sound: AtomicI64,
    /// Number of saves that wait for the recording to reach the key press.
    waiting: AtomicU32,
    /// The queues of clips to write. Short clips do not wait for long ones.
    short: Saves,
    long: Saves,
}

#[derive(Default)]
struct Video {
    format: Option<VideoFormat>,
    encoder: String,
    error: Option<String>,
}

impl Shared {
    fn push(&self, packet: Packet<'_>) {
        let jobs = {
            let mut ring = self.ring.lock().unwrap();
            ring.push(packet);
            ring.take_jobs()
        };
        self.queue(jobs);
    }

    /// Takes sound for one of `tracks` tracks. They come in turn, so with the
    /// last one a moment is complete.
    fn hear(&self, track: usize, tracks: usize, dts: i64, data: &[u8]) {
        let id = track as u8 + 1;
        self.push(Packet { track: id, key: true, dts, composition_offset: 0, data });
        if track + 1 == tracks {
            self.sound.store(dts, Relaxed);
        }
    }

    /// Whether the sound up to `end` is there, or none will come. The packet with
    /// the sound of that moment starts before it.
    fn heard(&self, end: i64) -> bool {
        self.sound.load(Relaxed) > end - BLOCK as i64 * TICKS_PER_AUDIO_SAMPLE
    }

    /// Takes the headers of a new encoder. If they differ, for example after a
    /// change of GPU, this clears the buffer, because a clip only has room for
    /// one version.
    fn adopt(&self, format: &VideoFormat) {
        let mut video = self.video.lock().unwrap();
        if video.format.as_ref() == Some(format) {
            return;
        }
        if video.format.replace(format.clone()).is_some() {
            log!("another encoder took over, so the replay starts again");
            self.ring.lock().unwrap().clear();
        }
    }

    fn queue(&self, jobs: Vec<SpillJob>) {
        for job in jobs {
            let _ = self.jobs.send(job);
        }
    }

    fn fail(&self, error: Option<String>) {
        let mut video = self.video.lock().unwrap();
        if video.error != error {
            if let Some(error) = &error {
                log!("recording: {error}");
            }
            video.error = error;
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Status {
    pub error: Option<String>,
    pub encoder: String,
    pub ten_bit: Option<bool>,
    pub full_colour: Option<bool>,
    pub seconds: u32,
    pub ram_mb: u32,
    pub disk_mb: u32,
    pub written_mb: u32,
    pub bitrate_kbps: u32,
    pub levels: Vec<f32>,
}

pub struct Recorder {
    shared: Arc<Shared>,
    config: Config,
    /// Where Latch keeps what it knows about this PC.
    folder: PathBuf,
    stop: Arc<AtomicBool>,
    video: Option<JoinHandle<()>>,
    audio: Option<Engine>,
    io: Option<JoinHandle<()>>,
}

impl Recorder {
    pub fn new(config: &Config, buffer_folder: &Path, folder: &Path) -> Self {
        let store = match config.buffer.mode {
            BufferMode::Ram => None,
            _ => match DiskStore::create(buffer_folder) {
                Ok(store) => Some(Arc::new(store)),
                Err(e) => {
                    log!("no disk buffer in {}: {e}", buffer_folder.display());
                    None
                }
            },
        };
        let mut limits = config.limits();
        if store.is_none() && config.buffer.mode != BufferMode::Ram {
            // The user wanted to spare memory, so do not put gigabytes there.
            limits.max_bytes = limits.max_bytes.min(config.buffer.ram_mb as u64 * MB);
        }
        // What fits into memory if the disk fails later.
        let small =
            Limits { max_bytes: limits.max_bytes.min(config.buffer.ram_mb as u64 * MB), ..limits };
        let ring = Ring::new(limits, ram_budget(config, 0), store.is_some());
        let (jobs, queue) = mpsc::channel();
        let shared = Arc::new(Shared {
            ring: Mutex::new(ring),
            jobs,
            store,
            epoch: Epoch(counter()),
            video: Default::default(),
            disk: Default::default(),
            audio: Default::default(),
            sound: AtomicI64::new(i64::MAX),
            waiting: AtomicU32::new(0),
            short: Default::default(),
            long: Default::default(),
        });
        let io = shared.store.clone().map(|store| {
            let owner = Arc::downgrade(&shared);
            spawn("buffer", move || write_blocks(&*store, &queue, &owner, [limits, small]))
        });
        Self {
            shared,
            config: config.clone(),
            folder: folder.into(),
            stop: Default::default(),
            video: None,
            audio: None,
            io,
        }
    }

    pub fn is_running(&self) -> bool {
        self.video.is_some()
    }

    /// Starts or continues recording. The buffer starts over, because a clip
    /// must not jump over the time that was not recorded.
    pub fn start(&mut self) {
        if self.is_running() {
            return;
        }
        self.shared.ring.lock().unwrap().clear();
        // The monitor may have another size than last time.
        self.shared.video.lock().unwrap().format = None;
        self.stop = Default::default();
        self.shared.sound.store(i64::MAX, Relaxed);
        let audio = &self.config.audio;
        let tracks = audio.tracks.iter().filter(|t| t.enabled).count();
        let sink = {
            let shared = self.shared.clone();
            Box::new(move |track: usize, dts: i64, data: &[u8]| {
                shared.hear(track, tracks, dts, data);
            })
        };
        let (kbps, epoch) = (audio.bitrate_kbps, self.shared.epoch);
        match Engine::start(&audio.tracks, kbps, epoch, &self.folder, sink) {
            Ok(engine) => {
                *self.shared.audio.lock().unwrap() = engine.formats().to_vec();
                self.audio = Some(engine);
            }
            Err(e) => log!("recording without sound: {e}"),
        }
        let (shared, config, stop) = (self.shared.clone(), self.config.clone(), self.stop.clone());
        let folder = self.folder.clone();
        self.video =
            Some(spawn("video", move || VideoThread::run(&shared, &config, &folder, &stop)));
    }

    /// Takes over settings that do not need a new recording.
    pub fn adjust(&mut self, config: &Config) {
        self.config = config.clone();
        if let Some(engine) = &mut self.audio {
            engine.adjust(&config.audio.tracks);
            *self.shared.audio.lock().unwrap() = engine.formats().to_vec();
        }
    }

    /// Stops recording and frees the GPU. What was recorded can still be saved.
    pub fn stop(&mut self) {
        self.stop.store(true, Relaxed);
        if let Some(thread) = self.video.take() {
            let _ = thread.join();
            // The sound of the last frames arrives later than they do.
            let (started, end) =
                (Instant::now(), self.shared.ring.lock().unwrap().last_video_dts());
            while !self.shared.heard(end) && started.elapsed() < Duration::from_millis(300) {
                std::thread::sleep(Duration::from_millis(15));
            }
        }
        self.audio = None;
        // No clip has to wait for more sound.
        self.shared.sound.store(i64::MAX, Relaxed);
        self.shared.fail(None);
    }

    pub fn status(&self) -> Status {
        let usage = self.shared.ring.lock().unwrap().usage();
        let video = self.shared.video.lock().unwrap();
        let held = usage.held as f64 / TICKS_PER_SECOND as f64;
        Status {
            error: video.error.clone().or_else(|| self.shared.disk.lock().unwrap().clone()),
            encoder: video.encoder.clone(),
            ten_bit: video.format.as_ref().map(|f| f.ten_bit),
            full_colour: video.format.as_ref().map(|f| f.full_colour),
            seconds: (usage.ticks / TICKS_PER_SECOND) as u32,
            ram_mb: (usage.ram_bytes / MB) as u32,
            disk_mb: (usage.disk_bytes / MB) as u32,
            written_mb: (usage.spilled_bytes / MB) as u32,
            bitrate_kbps: if held > 1.0 { (usage.bytes as f64 / 125.0 / held) as u32 } else { 0 },
            levels: self.audio.as_ref().map(Engine::levels).unwrap_or_default(),
        }
    }

    /// Saves in the background and calls `done` with the path or an error.
    pub fn save(
        &self,
        request: ClipRequest,
        done: impl FnOnce(Result<PathBuf, String>) + Send + 'static,
    ) {
        // The clip ends at the key press, and its name shows that moment. The
        // time is read here, because the thread below starts later.
        let now = self.shared.epoch.ticks(counter());
        let pressed = Instant::now();
        let stem = clip::stem(&request.name);
        let end = self.is_running().then_some(now);
        let shared = self.shared.clone();
        let frame_ticks = TICKS_PER_SECOND / self.config.capture.fps as i64;
        spawn("save", move || {
            let (span, header, snapshot) = match freeze(&shared, request, end, frame_ticks) {
                Ok(frozen) => frozen,
                Err(e) => return done(Err(e)),
            };
            let saves = if snapshot.len() <= SHORT { &shared.short } else { &shared.long };
            let clip = Clip { span, stem, header, snapshot, pressed, done: vec![Box::new(done)] };
            saves.add(clip, |clip| write_clip(&shared, clip));
        });
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.stop();
        // The writer ends once the last sender is gone. A running save keeps
        // `shared` until it is done, so do not wait for the writer here.
        self.io.take();
    }
}

fn spawn(name: &str, f: impl FnOnce() + Send + 'static) -> JoinHandle<()> {
    std::thread::Builder::new()
        .name(name.into())
        .stack_size(512 << 10)
        .spawn(f)
        .expect("Windows refused to start a thread")
}

/// Freezes the replay once picture and sound have reached `end`, or right away
/// without one. A recording that got stuck does not hold the clip up for more
/// than 0.7 s. Returns the headers of the video and where the clip ends.
fn hold(
    shared: &Shared,
    seconds: Option<u32>,
    end: Option<i64>,
) -> (Option<VideoFormat>, Option<Frozen>, i64) {
    let freeze = || {
        // Both at once, because another encoder may take over at any time.
        let video = shared.video.lock().unwrap();
        let ring = shared.ring.lock().unwrap();
        let end = end.unwrap_or(i64::MAX).min(ring.last_video_dts());
        let frozen = ring.freeze(end, seconds.unwrap_or(ring.limits().seconds));
        ((video.format.clone(), frozen, end), ring.clears())
    };
    let (before, clears) = freeze();
    let Some(end) = end else { return before };
    let started = Instant::now();
    let complete = || shared.ring.lock().unwrap().last_video_dts() >= end && shared.heard(end);
    shared.waiting.fetch_add(1, Relaxed);
    while !complete() && started.elapsed() < Duration::from_millis(700) {
        std::thread::sleep(Duration::from_millis(15));
    }
    shared.waiting.fetch_sub(1, Relaxed);
    // Another encoder and the first picture after a standstill clear the replay. If
    // that happens during the wait, the clip is what there was before.
    let (clip, now) = freeze();
    if now != clears && before.1.is_some() { before } else { clip }
}

/// Takes a snapshot of what belongs to the clip. After that the recording can
/// go on or end while the clip waits to be written.
fn freeze(
    shared: &Shared,
    request: ClipRequest,
    end: Option<i64>,
    frame_ticks: i64,
) -> Result<(Span, Vec<u8>, Snapshot), String> {
    let (video, frozen, end) = hold(shared, request.seconds, end);
    let snapshot = frozen.and_then(Frozen::index).ok_or("ainda não há nada gravado")?;
    let video = video.ok_or("o encoder não iniciou")?;
    let audio = shared.audio.lock().unwrap().clone();
    let movie = latch_mux::Movie {
        video: &video,
        audio: &audio,
        frame_ticks,
        created: SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()),
        title: &request.name,
    };
    let header = latch_mux::header(&movie, &snapshot).ok_or("cabeçalho de vídeo inválido")?;
    Ok((Span { request, start: snapshot.start, end }, header, snapshot))
}

/// Megabytes that have to be freed before `needed` bytes fit into `free` bytes
/// and leave a little space.
fn missing_mb(needed: u64, free: u64) -> Option<u64> {
    let missing = (needed + 64 * MB).saturating_sub(free).div_ceil(MB);
    (missing > 0).then_some(missing)
}

fn write_clip(shared: &Shared, clip: &Clip) -> Saved {
    let (waited, started) = (clip.pressed.elapsed(), Instant::now());
    let folder = &clip.span.request.folder;
    std::fs::create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let needed = clip.header.len() as u64 + clip.snapshot.len();
    let free = crate::store::free_space(folder);
    if let Some(missing) = free.and_then(|free| missing_mb(needed, free)) {
        return Err(format!("falta espaço no disco dos clipes, libere mais {missing} MB"));
    }
    let store = shared.store.as_deref().map(|s| s as &dyn BlockStore);
    let path = clip::write(folder, &clip.stem, &clip.header, &clip.snapshot, store)
        .map_err(|e| e.to_string())?;
    log!(
        "saved {} ({} MB) in {:.1?}, {:.1?} after the key, for {} request(s)",
        path.display(),
        needed / MB,
        started.elapsed(),
        waited,
        clip.done.len()
    );
    Ok(path)
}

/// Moves blocks to disk until the recorder is gone. While that fails, they
/// stay in memory and the replay gets as short as the second limit asks.
///
/// Writes give way to other programs. On a disk that is busy all the time, like
/// on a loading screen, too few get through. So they stop giving way when too
/// many blocks wait in memory.
fn write_blocks(
    store: &dyn BlockStore,
    queue: &mpsc::Receiver<SpillJob>,
    owner: &std::sync::Weak<Shared>,
    [limits, small]: [Limits; 2],
) {
    let (mut failed, mut hurried) = (false, false);
    let mut waiting = VecDeque::new();
    while let Some(job) = waiting.pop_front().or_else(|| queue.recv().ok()) {
        waiting.extend(queue.try_iter());
        let late = waiting.len() > if hurried { 0 } else { BACKLOG };
        if late != hurried {
            hurried = late;
            store.hurry(late);
        }
        let result = job.run(store);
        // An expired block must not be kept alive by a waiting thread.
        drop(job);
        if result.is_err() != failed
            && let Some(shared) = owner.upgrade()
        {
            failed = !failed;
            let error = result.err().map(|e| format!("o disco do buffer falhou: {e}"));
            log!("{}", error.as_deref().unwrap_or("o disco do buffer voltou"));
            shared.ring.lock().unwrap().set_limits(if failed { small } else { limits });
            *shared.disk.lock().unwrap() = error;
        }
    }
}

/// Starting the graphics driver takes a lot of memory that is not used again.
/// This gives it back to Windows. Pages that are still needed return by
/// themselves.
fn release_startup_memory() {
    // SAFETY: only affects which pages are resident.
    let _ = unsafe { K32EmptyWorkingSet(GetCurrentProcess()) };
}

/// Memory the buffer may use, given what it uses now.
fn ram_budget(config: &Config, used: u64) -> u64 {
    match config.buffer.mode {
        BufferMode::Ram => u64::MAX,
        BufferMode::Disk => 0,
        BufferMode::Hybrid => {
            let mut memory = MEMORYSTATUSEX {
                dwLength: size_of::<MEMORYSTATUSEX>() as u32,
                ..Default::default()
            };
            // SAFETY: the structure has its size set.
            if unsafe { GlobalMemoryStatusEx(&mut memory) }.is_err() {
                return 0;
            }
            let keep = config.buffer.keep_free_mb as u64 * MB;
            (memory.ullAvailPhys + used).saturating_sub(keep).min(config.buffer.ram_mb as u64 * MB)
        }
    }
}

/// Wakes up once per frame. Frames that were missed are skipped, so one delay
/// does not make later frames late.
struct Ticker {
    timer: HANDLE,
    epoch: Epoch,
    fps: i64,
    next: i64,
    /// How long after the start of a frame the picture is taken.
    offset: i64,
}

impl Ticker {
    fn new(epoch: Epoch, fps: u32) -> Self {
        // SAFETY: closed on drop. A null handle makes `wait` fall back to sleep.
        let timer = unsafe {
            CreateWaitableTimerExW(
                None,
                None,
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                TIMER_ALL_ACCESS.0,
            )
            .unwrap_or_default()
        };
        Self { timer, epoch, fps: fps as i64, next: 0, offset: 0 }
    }

    fn ticks(&self, frame: i64) -> i64 {
        frame * TICKS_PER_SECOND / self.fps
    }

    fn frames(&self, ticks: i64) -> i64 {
        (ticks * self.fps + TICKS_PER_SECOND / 2) / TICKS_PER_SECOND
    }

    /// Waits for the next frame and returns its time in session ticks.
    fn wait(&mut self) -> i64 {
        let now = self.epoch.ticks(counter()) - self.offset;
        let current = now * self.fps / TICKS_PER_SECOND;
        self.next = (self.next + 1).max(current);
        let due = self.ticks(self.next);
        if due > now {
            // Relative times are negative and in units of 100 ns.
            let relative = -(due - now) * 125 / 9;
            // SAFETY: the timer is valid or the call fails.
            unsafe {
                if SetWaitableTimer(self.timer, &relative, 0, None, None, false).is_ok() {
                    WaitForSingleObject(self.timer, 1000);
                } else {
                    std::thread::sleep(Duration::from_nanos(-relative as u64 * 100));
                }
            }
        }
        due
    }

    /// The frame that is due at a value of `counter`.
    fn at(&self, counter: i64) -> i64 {
        (self.epoch.ticks(counter) - self.offset) * self.fps / TICKS_PER_SECOND
    }

    /// The frame that is due right now, after waiting for something else.
    fn catch_up(&mut self) -> i64 {
        self.next = self.next.max(self.at(counter()));
        self.ticks(self.next)
    }

    /// The frame in which something came that was found right now, after a wait
    /// since `due`.
    fn came(&self, counter: i64, due: i64) -> i64 {
        self.ticks(self.at(counter)).clamp(due, self.ticks(self.next))
    }
}

impl Drop for Ticker {
    fn drop(&mut self) {
        if !self.timer.is_invalid() {
            // SAFETY: closed exactly once.
            let _ = unsafe { CloseHandle(self.timer) };
        }
    }
}

/// Finds the best moment of a frame to ask Windows for a picture.
///
/// While a game uses the whole GPU, Windows may keep pictures back for several
/// refreshes of the monitor. How often depends on the moment of each frame at
/// which they are asked for. The best moment differs from one recording to the
/// next, and what decides it is not known. So when pictures get lost, every
/// moment is tried and the best one stays.
#[derive(Default)]
struct Moments {
    frames: u32,
    lost: u32,
    /// The moment in use, or the first one of this round.
    base: usize,
    /// Pictures lost at each moment that was tried in this round, from `base` on.
    tried: Vec<u32>,
    /// Frames until the next round may start.
    rest: u32,
}

impl Moments {
    /// How many moments of a frame are tried.
    const COUNT: usize = 8;
    /// Frames that a moment is judged by.
    const WINDOW: u32 = 60;
    /// Losing this many of them starts a round.
    const TOO_MANY: u32 = 4;
    /// Frames between two rounds, half a minute at 60 fps.
    const REST: u32 = 1800;

    /// Counts a picture and those that were lost before it. Returns the moment to
    /// use from now on if it changes.
    fn judge(&mut self, lost: u32) -> Option<usize> {
        self.frames += 1;
        self.lost += lost;
        self.rest = self.rest.saturating_sub(1);
        if self.frames < Self::WINDOW {
            return None;
        }
        let lost = std::mem::take(&mut self.lost);
        self.frames = 0;
        if self.tried.is_empty() && (lost < Self::TOO_MANY || self.rest > 0) {
            return None;
        }
        self.tried.push(lost);
        if self.tried.len() < Self::COUNT {
            return Some((self.base + self.tried.len()) % Self::COUNT);
        }
        // The neighbours count too: the middle of a good range is safer than
        // its edge.
        let tried = std::mem::take(&mut self.tried);
        self.rest = Self::REST;
        let around = |i: usize| {
            let at = |by| tried[(i + by) % Self::COUNT];
            2 * at(0) + at(1) + at(Self::COUNT - 1)
        };
        let best = (0..Self::COUNT).min_by_key(|&i| around(i))?;
        self.base = (self.base + best) % Self::COUNT;
        Some(self.base)
    }
}

/// What to do while no new picture comes.
#[derive(Debug, PartialEq, Eq)]
enum Still {
    Wait,
    /// Encode the last picture again.
    Repeat,
    /// Capture it again, because only the encoder has seen it.
    Fetch,
}

/// Decides this for a time `since` the last encoded picture. If that is `gone`,
/// there is only an older one to repeat. A capture that is not `ready` has yet to
/// deliver its first picture, which will be the newest one.
fn still(since: i64, gone: bool, ready: bool, may_skip: bool) -> Still {
    let due = match (gone, may_skip) {
        (true, _) if !ready => AWAY,
        (_, true) => HEARTBEAT,
        (true, false) => HEARTBEAT / 10,
        (false, false) => 0,
    };
    match gone && ready {
        _ if since < due => Still::Wait,
        true => Still::Fetch,
        false => Still::Repeat,
    }
}

/// What the encoder gets told. The video has the size of the screen or what the
/// configuration makes of it, or the `size` of the recording so far.
pub fn settings(config: &Config, monitor: &Monitor, size: Option<(u32, u32)>) -> Settings {
    let video = &config.video;
    let (width, height) = size.unwrap_or_else(|| video.clip_size((monitor.width, monitor.height)));
    Settings {
        codec: video.codec.into(),
        width,
        height,
        fps: config.capture.fps,
        ten_bit: video.ten_bit,
        full_colour: video.full_colour,
        quantiser: video.quality.quantiser(video.codec),
    }
}

struct VideoThread<'a> {
    shared: &'a Shared,
    config: &'a Config,
    folder: &'a Path,
    stop: &'a AtomicBool,
    ticker: Ticker,
    moments: Moments,
    direct: Direct,
    /// Set while the encoder without oneVPL is in use.
    trust: Option<Trust>,
    /// Fixed for the whole recording. A game that changes the resolution is
    /// scaled, because one clip can only have one size.
    size: Option<(u32, u32)>,
    /// Whether the headers of the current encoder are known.
    settled: bool,
}

impl<'a> VideoThread<'a> {
    fn run(shared: &'a Shared, config: &'a Config, folder: &'a Path, stop: &'a AtomicBool) {
        let mut task = 0;
        // SAFETY: reverted on the same thread. Without this class a game that
        // uses every core delays frames.
        let class = unsafe { AvSetMmThreadCharacteristicsW(w!("Capture"), &mut task) };
        let mut this = Self {
            shared,
            config,
            folder,
            stop,
            ticker: Ticker::new(shared.epoch, config.capture.fps),
            moments: Moments::default(),
            direct: Direct::default(),
            trust: None,
            size: None,
            settled: false,
        };
        while !stop.load(Relaxed) {
            if let Err(e) = this.record() {
                shared.fail(Some(e));
                this.pause(Duration::from_secs(2));
            }
        }
        if let Ok(class) = class {
            let _ = unsafe { AvRevertMmThreadCharacteristics(class) };
        }
    }

    fn pause(&self, time: Duration) {
        let end = Instant::now() + time;
        while Instant::now() < end && !self.stop.load(Relaxed) {
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Records one monitor with one GPU device until the recording stops, the
    /// device is lost or another monitor has to be recorded.
    fn record(&mut self) -> Result<(), String> {
        let mut target =
            Target::open(&self.config.capture.monitor).map_err(|e| format!("captura: {e}"))?;
        let settings = settings(self.config, &target.monitor, self.size);
        let size = *self.size.insert((settings.width, settings.height));
        let mut encoder = match self.config.video.encoder {
            EncoderPath::Auto => match self.own(&target, &settings) {
                Some(encoder) => Ok(encoder),
                None => latch_encode::open(target.monitor.vendor, &target.device, &settings),
            },
            EncoderPath::Windows => Backend::MediaFoundation.open(&target.device, &settings),
        }
        .map_err(|e| format!("encoder: {e}"))?;
        log!("{} on {}", encoder.describe(), target.monitor.gpu);
        self.shared.video.lock().unwrap().encoder = encoder.describe();
        self.settled = false;
        self.direct = Direct::default();
        let result = self.film(&mut target, size, &mut *encoder);
        // A crash while it closes counts too.
        self.doubt();
        drop(encoder);
        if let Some(mut trust) = self.trust.take() {
            let (all, direct) = self.direct.pictures;
            log!("{direct} of {all} pictures were read straight from Windows");
            match &result {
                Err(e) if *e != LOST => trust.strike(true),
                Err(_) if target.is_lost() => trust.strike(false),
                // A monitor that was turned off says nothing about the encoder.
                _ => trust.keep(),
            }
        }
        result
    }

    /// The encoder without oneVPL, if it may be used.
    fn own(&mut self, target: &Target, settings: &Settings) -> Option<Box<dyn Encoder>> {
        let trust = Trust::earned(self.folder, target, settings, self.stop)?;
        match Backend::Intel.open(&target.device, settings) {
            Ok(encoder) => {
                self.trust = Some(trust);
                Some(encoder)
            }
            Err(e) => {
                log!("the encoder without oneVPL does not open: {e}");
                trust.strike(true);
                None
            }
        }
    }

    /// The encoder is about to do something for the first time. If it is the one
    /// without oneVPL, a crash counts against it until the returned moment.
    fn doubt(&mut self) -> Option<Instant> {
        self.trust.as_mut()?.open();
        Some(Instant::now() + PROBATION)
    }

    fn film(
        &mut self,
        target: &mut Target,
        size: (u32, u32),
        encoder: &mut dyn Encoder,
    ) -> Result<(), String> {
        let mut capture = None;
        let mut retry = Instant::now();
        // When the picture was lost, and when to look for the chosen monitor.
        let mut lost = Instant::now();
        let mut search = Instant::now() + SEARCH;
        // The surface with the last picture. If that is `gone`, there was a newer
        // one that only the encoder has seen.
        let (mut last, mut gone) = (None, false);
        let mut sent = i64::MIN;
        // The time of the last new picture.
        let mut seen = None;
        let mut seconds = 0;
        let mut trim = Some(self.shared.epoch.ticks(counter()) / TICKS_PER_SECOND + SETTLED);
        let mut proven = self.doubt();
        while !self.stop.load(Relaxed) {
            let mut now = self.ticker.wait();
            if now / TICKS_PER_SECOND != seconds {
                seconds = now / TICKS_PER_SECOND;
                if trim.is_some_and(|at| seconds >= at) {
                    trim = None;
                    release_startup_memory();
                }
                if proven.is_some_and(|at| Instant::now() >= at) {
                    proven = None;
                    if let Some(trust) = &mut self.trust {
                        trust.keep();
                        // What got lost behind a slow disk says nothing about the
                        // moment at which pictures are taken.
                        seen = None;
                    }
                }
                self.balance();
            }
            // There is no picture, or this monitor only replaces the chosen
            // one. Start again if another monitor should be recorded.
            let absent = capture.is_none() || !target.is(&self.config.capture.monitor);
            if absent && Instant::now() >= search {
                search = Instant::now() + SEARCH;
                if Target::choose(&self.config.capture.monitor)
                    .is_ok_and(|chosen| chosen.id != target.monitor.id)
                {
                    break;
                }
            }
            if capture.is_none() && Instant::now() >= retry {
                let cursor = self.config.capture.cursor;
                let stretch = self.config.video.stretch;
                match target.refresh().and_then(|()| {
                    Duplication::new(target, size, stretch, encoder.surfaces(), cursor)
                }) {
                    Ok(new) => {
                        if let Some(missing) = new.missing() {
                            log!("the driver cannot {missing}");
                        }
                        capture = Some(new);
                        self.shared.fail(None);
                    }
                    Err(latch_capture::Error::DeviceLost) => return Err(LOST.into()),
                    // A mode change, a UAC prompt or the lock screen. The last
                    // picture is repeated until the desktop is back.
                    Err(e) => {
                        retry = Instant::now() + Duration::from_millis(200);
                        if lost.elapsed() > SEARCH {
                            self.shared.fail(Some(match e {
                                latch_capture::Error::OtherGpu => OTHER_GPU.into(),
                                e => format!("captura: {e}"),
                            }));
                        }
                    }
                }
            }
            let may_skip =
                self.config.capture.skip_static && self.shared.waiting.load(Relaxed) == 0;
            let patience = if may_skip { PATIENCE } else { Duration::ZERO };
            // Without a free surface the GPU is far behind. No new picture is
            // taken then, so that it can catch up.
            if let (Some(source), Some(surface)) = (&mut capture, encoder.free_surface()) {
                let picture = source.next(patience, self.frame());
                let due = now;
                now = self.ticker.catch_up();
                let taken = match picture {
                    Ok(Some(picture)) => {
                        let gap = seen.replace(now).map_or(i64::MAX, |at| now - at);
                        now = self.ticker.came(units(picture.time), due);
                        self.count(gap, picture.count);
                        let direct = self.direct.next(gap) && may_skip && encoder.reads_desktop();
                        if let Some(desktop) = picture.plain().filter(|_| direct) {
                            let started = Instant::now();
                            if self.direct.pictures.1 == 0 {
                                proven = self.doubt();
                            }
                            self.encode(encoder, |e, sink| e.encode_desktop(desktop, now, sink))?;
                            drop(picture);
                            self.held(started.elapsed());
                            (sent, gone) = (now, true);
                            continue;
                        }
                        picture.convert(surface).map(|()| Some(surface))
                    }
                    Ok(None) => Ok(None),
                    Err(e) => Err(e),
                };
                match taken {
                    Ok(Some(surface)) => {
                        self.encode(encoder, |e, sink| e.encode(surface, now, sink))?;
                        (last, sent, gone) = (Some(surface), now, false);
                        continue;
                    }
                    Ok(None) => {}
                    Err(latch_capture::Error::DeviceLost) => return Err(LOST.into()),
                    Err(_) => (capture, lost) = (None, Instant::now()),
                }
            }
            // Nothing new. The last picture is encoded again now and then.
            let Some(surface) = last else { continue };
            let ready = capture.as_ref().is_some_and(Duplication::started);
            match still(now - sent, gone, ready, may_skip) {
                Still::Wait => {}
                Still::Fetch => {
                    capture = capture.take().and_then(|old| old.again(target).ok());
                    (retry, lost) = (Instant::now(), Instant::now());
                    self.direct.interrupt();
                }
                Still::Repeat => {
                    (sent, gone) = (now, false);
                    self.encode(encoder, |e, sink| e.encode(surface, now, sink))?;
                }
            }
        }
        self.encode(encoder, |e, sink| e.flush(sink))
    }

    /// Counts a picture that came `gap` after the one before, while the screen
    /// showed `pictures`. Changes the moment at which they are taken if too many
    /// got lost.
    fn count(&mut self, gap: i64, pictures: u32) {
        // What got lost while the encoder held a picture says nothing about the
        // moment.
        let late = self.direct.was_late();
        let missed = if late || gap == i64::MAX { 0 } else { self.ticker.frames(gap) - 1 };
        let lost = missed.clamp(0, pictures.saturating_sub(1) as i64);
        if let Some(moment) = self.moments.judge(lost as u32) {
            let offset = self.ticker.ticks(1) * moment as i64 / Moments::COUNT as i64;
            self.ticker.offset = offset;
            if self.moments.tried.is_empty() {
                let ms = offset * 1000 / TICKS_PER_SECOND;
                log!("Windows kept pictures back; they are now taken {ms} ms into each frame");
            }
        }
    }

    /// The length of a frame.
    fn frame(&self) -> Duration {
        Duration::from_secs(1) / self.config.capture.fps
    }

    /// Notes how long Windows had to wait for a picture.
    fn held(&mut self, time: Duration) {
        if self.direct.held(time, self.frame()) {
            log!("the GPU is slow, so pictures are copied before they are encoded");
        }
    }

    /// Lets the encoder work and stores what comes out of it.
    fn encode(
        &mut self,
        encoder: &mut dyn Encoder,
        work: impl FnOnce(&mut dyn Encoder, Sink<'_>) -> Result<(), latch_encode::Error>,
    ) -> Result<(), String> {
        let push = |key, dts, composition_offset, data: &[u8]| {
            self.shared.push(Packet { track: 0, key, dts, composition_offset, data });
        };
        // The headers come with the first packets, and those have to wait until
        // the headers were compared.
        let mut first = Vec::new();
        let mut sink = |e: Encoded<'_>| {
            if self.settled {
                push(e.key, e.dts, e.composition_offset, e.data);
            } else {
                first.push((e.key, e.dts, e.composition_offset, e.data.to_vec()));
            }
        };
        work(encoder, &mut sink).map_err(|e| match e {
            latch_encode::Error::DeviceLost => LOST.into(),
            e => format!("encoder: {e}"),
        })?;
        if !self.settled
            && let Some(format) = encoder.format()
        {
            self.shared.adopt(format);
            for (key, dts, offset, data) in first {
                push(key, dts, offset, &data);
            }
            self.settled = true;
        }
        Ok(())
    }

    /// Adapts the memory budget to what games leave over.
    fn balance(&self) {
        if self.config.buffer.mode != BufferMode::Hybrid || self.shared.store.is_none() {
            return;
        }
        let jobs = {
            let mut ring = self.shared.ring.lock().unwrap();
            let used = ring.usage().ram_bytes;
            ring.set_ram_budget(ram_budget(self.config, used));
            ring.take_jobs()
        };
        self.shared.queue(jobs);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use latch_core::config::Codec;
    use std::io;

    #[test]
    fn a_full_disk_says_how_much_is_missing() {
        let needed = 900 * MB;
        assert_eq!(missing_mb(needed, 964 * MB), None);
        assert_eq!(missing_mb(needed, 964 * MB - 1), Some(1));
        assert_eq!(missing_mb(needed, 700 * MB), Some(264));
        assert_eq!(missing_mb(needed, 0), Some(964));
    }

    /// A disk that can be unplugged.
    struct Disk(AtomicBool);

    impl BlockStore for Disk {
        fn write(&self, _: u32, _: &[u8]) -> io::Result<()> {
            if self.0.load(Relaxed) { Ok(()) } else { Err(io::Error::other("unplugged")) }
        }

        fn read(&self, _: u32, _: &mut [u8]) -> io::Result<()> {
            Ok(())
        }
    }

    fn shared(jobs: mpsc::Sender<SpillJob>, limits: Limits) -> Arc<Shared> {
        Arc::new(Shared {
            ring: Mutex::new(Ring::new(limits, 0, true)),
            jobs,
            store: None,
            epoch: Epoch(0),
            video: Default::default(),
            disk: Default::default(),
            audio: Default::default(),
            sound: AtomicI64::new(i64::MAX),
            waiting: AtomicU32::new(0),
            short: Default::default(),
            long: Default::default(),
        })
    }

    /// Shows more if something moves on the screen meanwhile.
    #[test]
    #[ignore = "needs a desktop and an Intel Arc of the B series"]
    fn the_desktop_ends_up_in_a_clip() {
        let folder = std::env::temp_dir().join(format!("latch-desktop-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let mut config = Config::default();
        (config.video.codec, config.video.full_colour) = (Codec::Hevc, true);
        (config.capture.cursor, config.buffer.mode) = (false, BufferMode::Ram);
        config.audio.tracks.clear();
        crate::trust::tests::vouch(&folder, &config);
        let mut recorder = Recorder::new(&config, &folder, &folder);
        recorder.start();
        let keep = std::env::var_os("LATCH_KEEP").map(PathBuf::from);
        std::thread::sleep(Duration::from_secs(4));
        let (send, saved) = mpsc::channel();
        let folder_of_clip = keep.as_ref().unwrap_or(&folder).clone();
        let request = ClipRequest { seconds: None, folder: folder_of_clip, name: "Test".into() };
        recorder.save(request, move |clip| send.send(clip).unwrap());
        let clip = saved.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
        let status = recorder.status();
        recorder.stop();
        println!("{status:?}\n{} bytes", std::fs::metadata(clip).unwrap().len());
        assert!(status.encoder.starts_with("Intel driver"), "{}", status.encoder);
        assert_eq!((status.error, status.full_colour), (None, Some(true)));
        std::fs::remove_dir_all(&folder).unwrap();
    }

    /// While the mouse moves, pictures are found a little after they came.
    #[test]
    fn a_picture_gets_the_frame_in_which_it_came() {
        let frame = TICKS_PER_SECOND / 60;
        let mut ticker = Ticker::new(Epoch(0), 60);
        // The thread waited since frame 100. Now it is frame 103.
        ticker.next = 103;
        let came = |ticker: &Ticker, ms: i64| ticker.came(ms * 10_000, 100 * frame) / frame;
        assert_eq!([1699, 1701, 1716, 1717].map(|ms| came(&ticker, ms)), [101, 102, 102, 103]);
        // Not before the last picture, and not in the future.
        assert_eq!([0, 1600, 1800].map(|ms| came(&ticker, ms)), [100, 100, 103]);
        // Frames that begin eight milliseconds later.
        ticker.offset = frame / 2;
        assert_eq!([1708, 1709].map(|ms| came(&ticker, ms)), [101, 102]);
    }

    /// Judges one window at a moment and returns the next moment, if any.
    fn window(moments: &mut Moments, lost: u32) -> Option<usize> {
        let mut next = None;
        for frame in 0..Moments::WINDOW {
            next = next.or(moments.judge(u32::from(frame < lost)));
        }
        next
    }

    #[test]
    fn a_picture_that_only_the_encoder_has_seen_comes_back() {
        let ms = |ms: i64| ms * TICKS_PER_SECOND / 1000;
        // The first moment at which something happens, and what.
        let next = |gone, ready, may_skip| {
            let at = (0..).find(|&at| still(ms(at), gone, ready, may_skip) != Still::Wait);
            (at.unwrap(), still(ms(at.unwrap()), gone, ready, may_skip))
        };
        assert_eq!(next(false, true, true), (500, Still::Repeat));
        assert_eq!(next(true, true, true), (500, Still::Fetch));
        // Until the new capture delivers, the older picture must not come back. But
        // the replay would start again if nothing came for much longer.
        assert_eq!(next(true, false, true), (2000, Still::Repeat));
        // Somebody saves a clip and waits for the last picture.
        assert_eq!(next(false, true, false), (0, Still::Repeat));
        assert_eq!(next(true, true, false), (50, Still::Fetch));
        assert_eq!(next(true, false, false), (2000, Still::Repeat));
    }

    #[test]
    fn pictures_are_taken_at_the_best_moment() {
        let mut moments = Moments::default();
        assert_eq!(window(&mut moments, Moments::TOO_MANY - 1), None);
        // The seventh moment is good by itself, but only by luck: its neighbours
        // are bad. The fourth lies in the middle of a good range.
        let lost = [25, 9, 2, 1, 3, 20, 0, 30];
        for (i, lost) in lost.into_iter().enumerate() {
            let next = window(&mut moments, lost);
            assert_eq!(next, Some(if i < 7 { i + 1 } else { 3 }));
        }
        // It stays for a while, however bad it gets.
        let rest = Moments::REST / Moments::WINDOW;
        assert!((1..rest).all(|_| window(&mut moments, 30).is_none()));
        // The next round starts from the moment in use and tries all the others.
        let lost = [30, 30, 30, 30, 2, 1, 2, 30];
        for (i, lost) in lost.into_iter().enumerate() {
            let next = window(&mut moments, lost);
            assert_eq!(next, Some((3 + if i < 7 { i + 1 } else { 5 }) % Moments::COUNT));
        }
    }

    fn format(headers: &[u8]) -> VideoFormat {
        VideoFormat {
            codec: latch_core::media::VideoCodec::Hevc,
            width: 1920,
            height: 1080,
            ten_bit: false,
            full_colour: false,
            headers: headers.to_vec(),
        }
    }

    #[test]
    fn a_replay_never_mixes_the_headers_of_two_encoders() {
        let shared = shared(mpsc::channel().0, Limits { seconds: 60, max_bytes: 64 * MB });
        let push = |second: i64| {
            let dts = second * TICKS_PER_SECOND;
            let packet = Packet { track: 0, key: true, dts, composition_offset: 0, data: &[0; 64] };
            shared.push(packet);
        };
        let held = || shared.ring.lock().unwrap().usage().bytes;
        shared.adopt(&format(b"first"));
        push(1);
        push(2);
        // The same GPU after a reset.
        shared.adopt(&format(b"first"));
        assert!(held() > 0);
        shared.adopt(&format(b"second"));
        assert_eq!(held(), 0);
        assert_eq!(shared.video.lock().unwrap().format, Some(format(b"second")));
        push(3);
        assert!(held() > 0);
    }

    /// Sound arrives later than the picture of the same moment.
    #[test]
    fn a_clip_has_sound_until_its_end() {
        clip_with_late_sound(|shared, end| hold(shared, None, Some(end)));
    }

    #[test]
    fn a_clip_has_sound_until_the_recording_stopped() {
        clip_with_late_sound(|shared, _| {
            Recorder {
                shared: shared.clone(),
                config: Config::default(),
                folder: PathBuf::new(),
                stop: Default::default(),
                video: Some(spawn("video", || ())),
                audio: None,
                io: None,
            }
            .stop();
            hold(shared, None, None)
        });
    }

    fn clip_with_late_sound(
        freeze: impl Fn(&Arc<Shared>, i64) -> (Option<VideoFormat>, Option<Frozen>, i64),
    ) {
        let shared = shared(mpsc::channel().0, Limits { seconds: 60, max_bytes: 64 * MB });
        let block = BLOCK as i64 * TICKS_PER_AUDIO_SAMPLE;
        for n in 0..120 {
            let dts = n * TICKS_PER_SECOND / 60;
            let data = &[0; 64];
            shared.push(Packet { track: 0, key: n == 0, dts, composition_offset: 0, data });
        }
        let end = shared.ring.lock().unwrap().last_video_dts();
        let hear = move |shared: &Shared, range: std::ops::Range<i64>| {
            for (n, track) in range.flat_map(|n| [(n, 0), (n, 1)]) {
                shared.hear(track, 2, n * block, &[0; 8]);
            }
        };
        hear(&shared, 0..end / block - 4);
        let late = shared.clone();
        let late = spawn("sound", move || {
            std::thread::sleep(Duration::from_millis(40));
            hear(&late, end / block - 4..end / block + 2);
        });
        let (_, frozen, at) = freeze(&shared, end);
        late.join().unwrap();
        assert_eq!(at, end);
        let clip = frozen.unwrap().index().unwrap();
        for track in 1..=2 {
            let last = clip.samples.iter().rfind(|s| s.track == track).unwrap().dts;
            assert!(last <= end && last + block > end, "track {track} ends too early");
        }
        // Without sound only the picture counts.
        shared.sound.store(i64::MAX, Relaxed);
        let start = Instant::now();
        assert!(hold(&shared, None, Some(end)).1.is_some());
        assert!(start.elapsed() < Duration::from_millis(500));
    }

    /// Something clears the replay while a clip waits for its end.
    #[test]
    fn a_clip_has_what_there_was_before_the_replay_was_cleared() {
        const FRAME: i64 = TICKS_PER_SECOND / 60;
        const LAST: i64 = 119 * FRAME;
        const SECOND: i64 = TICKS_PER_SECOND;

        fn picture(shared: &Shared, key: bool, dts: i64) {
            shared.push(Packet { track: 0, key, dts, composition_offset: 0, data: &[0; 64] });
        }

        /// The headers, start, end and size of a clip after some pictures. The key
        /// is pressed at `end`, and `then` happens shortly after it.
        fn save(
            pictures: i64,
            end: i64,
            then: impl FnOnce(&Shared) + Send + 'static,
        ) -> (Vec<u8>, i64, i64, usize) {
            let shared = shared(mpsc::channel().0, Limits { seconds: 60, max_bytes: 64 * MB });
            shared.sound.store(i64::MAX, Relaxed);
            shared.adopt(&format(b"first"));
            (0..pictures).for_each(|n| picture(&shared, n == 0, n * FRAME));
            let late = shared.clone();
            let late = spawn("video", move || {
                std::thread::sleep(Duration::from_millis(40));
                then(&late);
            });
            let (video, frozen, at) = hold(&shared, None, Some(end));
            late.join().unwrap();
            let clip = frozen.unwrap().index().unwrap();
            assert_eq!(clip.samples.last().unwrap().dts, at);
            (video.unwrap().headers, clip.start, at, clip.samples.len())
        }

        let old = (b"first".to_vec(), 0, LAST, 120);
        let standstill = |s: &Shared| picture(s, true, LAST + 6 * SECOND);
        assert_eq!(save(120, LAST + 6 * SECOND - 1, standstill), old);
        // The first new picture was taken just before the key press.
        assert_eq!(save(120, LAST + 6 * SECOND, standstill), old);
        let other_encoder = |s: &Shared| {
            s.adopt(&format(b"second"));
            picture(s, true, LAST + SECOND);
        };
        assert_eq!(save(120, LAST + SECOND, other_encoder), old);
        // An encoder that holds the pictures of a still screen back clears nothing.
        let end = LAST + 4 * SECOND;
        let held_back = move |s: &Shared| {
            picture(s, true, end - 2 * SECOND);
            picture(s, true, end);
        };
        assert_eq!(save(120, end, held_back), (b"first".to_vec(), 0, end, 122));
        // The recording has just begun, so there is nothing from before.
        let start = 10 * SECOND;
        let first = move |s: &Shared| picture(s, true, start);
        assert_eq!(save(0, start, first), (b"first".to_vec(), start, start, 1));
    }

    /// A busy disk, on which writes are slow unless they are in a hurry.
    #[derive(Default)]
    struct BusyDisk {
        hurry: AtomicBool,
        /// Whether each write was made in a hurry.
        writes: Mutex<Vec<bool>>,
    }

    impl BlockStore for BusyDisk {
        fn write(&self, _: u32, _: &[u8]) -> io::Result<()> {
            let hurry = self.hurry.load(Relaxed);
            std::thread::sleep(Duration::from_millis(if hurry { 1 } else { 50 }));
            self.writes.lock().unwrap().push(hurry);
            Ok(())
        }

        fn read(&self, _: u32, _: &mut [u8]) -> io::Result<()> {
            Ok(())
        }

        fn hurry(&self, now: bool) {
            self.hurry.store(now, Relaxed);
        }
    }

    #[test]
    fn a_busy_disk_does_not_fill_the_memory() {
        let limits = Limits { seconds: 600, max_bytes: 512 * MB };
        let (jobs, queue) = mpsc::channel();
        let shared = shared(jobs, limits);
        let disk = Arc::new(BusyDisk::default());
        let (owner, store) = (Arc::downgrade(&shared), disk.clone());
        let writer =
            spawn("buffer", move || write_blocks(&*store, &queue, &owner, [limits, limits]));
        let data = vec![1; MB as usize];
        let used = || shared.ring.lock().unwrap().usage().ram_bytes;
        // Returns the most memory that was in use.
        let push = |range: std::ops::Range<i64>| {
            let mut most = 0;
            for n in range {
                let dts = n * TICKS_PER_SECOND;
                let packet =
                    Packet { track: 0, key: true, dts, composition_offset: 0, data: &data };
                shared.push(packet);
                most = most.max(used());
                std::thread::sleep(Duration::from_millis(5));
            }
            // Once it has caught up it gives way again.
            let start = Instant::now();
            while used() > 2 * MB || disk.writes.lock().unwrap().last() != Some(&false) {
                assert!(start.elapsed() < Duration::from_secs(10), "it never catches up");
                std::thread::sleep(Duration::from_millis(5));
            }
            most
        };
        push(0..4);
        assert!(disk.writes.lock().unwrap().iter().all(|hurry| !hurry), "nothing was late");
        let most = push(4..100);
        // What arrives during one slow write comes on top.
        assert!(most < (BACKLOG as u64 + 40) * MB, "{} MB", most / MB);
        assert!(disk.writes.lock().unwrap().contains(&true));
        drop(shared);
        writer.join().unwrap();
    }

    #[test]
    fn a_failing_disk_shortens_the_replay_until_it_is_back() {
        let limits = Limits { seconds: 600, max_bytes: 512 * MB };
        let small = Limits { max_bytes: 32 * MB, ..limits };
        let (jobs, queue) = mpsc::channel();
        let shared = shared(jobs, limits);
        let disk = Arc::new(Disk(AtomicBool::new(false)));
        let (owner, store) = (Arc::downgrade(&shared), disk.clone());
        let writer =
            spawn("buffer", move || write_blocks(&*store, &queue, &owner, [limits, small]));

        let data = vec![1; MB as usize];
        let push = |range: std::ops::Range<i64>| {
            for n in range {
                let dts = n * TICKS_PER_SECOND;
                shared.push(Packet {
                    track: 0,
                    key: true,
                    dts,
                    composition_offset: 0,
                    data: &data,
                });
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        let settled = |failed: bool| {
            let start = Instant::now();
            while shared.disk.lock().unwrap().is_some() != failed {
                assert!(start.elapsed() < Duration::from_secs(5));
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        push(0..20);
        settled(true);
        push(20..120);
        assert!(shared.ring.lock().unwrap().usage().ram_bytes < 48 * MB);
        disk.0.store(true, Relaxed);
        push(120..140);
        settled(false);
        assert_eq!(shared.ring.lock().unwrap().limits(), limits);
        drop(shared);
        writer.join().unwrap();
    }
}
