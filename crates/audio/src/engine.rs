//! The audio thread.

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use latch_core::{
    config::{self, Source},
    media::{AudioFormat, Epoch, TICKS_PER_AUDIO_SAMPLE},
};
use windows::{
    Win32::{
        Foundation::CloseHandle,
        System::{
            Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize},
            Threading::*,
        },
    },
    core::w,
};

use crate::{
    BLOCK, Error, SAMPLE_RATE, aac,
    apps::{Process, Watch},
    counter,
    microphone::Microphone,
    timeline::{Frame, SLEPT, Timeline},
    wasapi::{self, Stream},
};

/// Interval between two reads. With a longer one Windows can drop samples.
const PERIOD_MS: i32 = 20;
/// How far encoding stays behind the present, in samples. Sound that arrives
/// later than this is lost. Saving a clip waits for this time.
const MARGIN: i64 = SAMPLE_RATE as i64 / 10;
/// How often to look for new processes and changed default devices.
const SCAN: Duration = Duration::from_secs(2);
/// Silent blocks after which the encoder holds no more sound.
const SETTLED: u32 = 3;

/// Receives the track number (0 is the first audio track), the decode time in
/// session ticks and an AAC packet.
pub type Sink = Box<dyn FnMut(usize, i64, &[u8]) + Send>;

pub struct Engine {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    live: Arc<[Live]>,
    /// Which configured tracks are recorded.
    enabled: Vec<bool>,
    formats: Vec<AudioFormat>,
}

/// What the owner and the audio thread share about a recorded track.
struct Live {
    /// Loudest sample since the owner last asked.
    peak: AtomicU32,
    gain: AtomicU32,
}

impl Engine {
    /// Starts recording the enabled tracks of `tracks`. What has to be known
    /// about the microphones the next time is kept in `folder`.
    pub fn start(
        tracks: &[config::Track],
        bitrate_kbps: u32,
        epoch: Epoch,
        folder: &Path,
        sink: Sink,
    ) -> Result<Self, Error> {
        let enabled = tracks.iter().map(|t| t.enabled).collect();
        let tracks: Vec<_> = tracks.iter().filter(|t| t.enabled).cloned().collect();
        let live: Arc<[Live]> = tracks
            .iter()
            .map(|t| Live { peak: AtomicU32::new(0), gain: AtomicU32::new(t.gain.to_bits()) })
            .collect();
        let stop = Arc::new(AtomicBool::new(false));
        let (ready, started) = std::sync::mpsc::channel();
        let (flag, shared, folder) = (stop.clone(), live.clone(), folder.to_owned());
        let thread = std::thread::Builder::new()
            .name("audio".into())
            .stack_size(256 << 10)
            .spawn(move || {
                // SAFETY: initialised and released on the same thread, after
                // every COM object of the worker is gone.
                unsafe {
                    let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                    match Worker::new(&tracks, bitrate_kbps, epoch, folder, sink) {
                        Ok(mut worker) => {
                            let formats = worker.formats();
                            let _ = ready.send(Ok(formats));
                            worker.run(&flag, &shared);
                        }
                        Err(e) => {
                            let _ = ready.send(Err(e));
                        }
                    }
                    CoUninitialize();
                }
            })
            .map_err(|e| Error(windows::core::Error::from(e)))?;
        let formats = started.recv().map_err(|_| Error(windows::core::Error::empty()))??;
        Ok(Self { stop, thread: Some(thread), live, enabled, formats })
    }

    /// Formats of the tracks, in the order of their numbers.
    pub fn formats(&self) -> &[AudioFormat] {
        &self.formats
    }

    /// Takes over new names and volumes while recording. The enabled tracks and
    /// their sources have to be the same as at the start.
    pub fn adjust(&mut self, tracks: &[config::Track]) {
        self.enabled = tracks.iter().map(|t| t.enabled).collect();
        let recorded = tracks.iter().filter(|t| t.enabled);
        for ((track, live), format) in recorded.zip(self.live.iter()).zip(&mut self.formats) {
            live.gain.store(track.gain.to_bits(), Relaxed);
            format.name.clone_from(&track.name);
        }
    }

    /// Loudest sample of every configured track since the last call, 0..=1.
    /// Tracks that are switched off stay at zero.
    pub fn levels(&self) -> Vec<f32> {
        let mut live = self.live.iter();
        let mut peak = || live.next().map_or(0.0, |l| f32::from_bits(l.peak.swap(0, Relaxed)));
        self.enabled.iter().map(|on| if *on { peak() } else { 0.0 }).collect()
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Track {
    config: config::Track,
    stream: Option<Stream>,
    /// Process that the open stream includes or excludes.
    process: Option<Process>,
    /// Used instead of the stream.
    microphone: Option<Microphone>,
    timeline: Timeline,
    block: Vec<Frame>,
    encoder: aac::Encoder,
    silent: u32,
}

struct Worker {
    tracks: Vec<Track>,
    epoch: Epoch,
    /// Samples by which the encoder delays sound.
    delay: i64,
    /// Number of the next block since the epoch.
    next: i64,
    watch: Watch,
    folder: PathBuf,
    sink: Sink,
    mix: Vec<Frame>,
    packet: Vec<u8>,
}

impl Worker {
    fn new(
        tracks: &[config::Track],
        kbps: u32,
        epoch: Epoch,
        folder: PathBuf,
        sink: Sink,
    ) -> Result<Self, Error> {
        let next = epoch.sample(counter()).div_euclid(BLOCK as i64);
        let tracks = tracks
            .iter()
            .map(|config| {
                Ok(Track {
                    config: config.clone(),
                    stream: None,
                    process: None,
                    microphone: None,
                    timeline: Timeline::new(next * BLOCK as i64),
                    block: vec![[0.0; 2]; BLOCK],
                    encoder: aac::Encoder::new(kbps)?,
                    silent: 0,
                })
            })
            .collect::<Result<_, Error>>()?;
        Ok(Self {
            tracks,
            epoch,
            delay: aac::delay(kbps)?,
            next,
            watch: Watch::default(),
            folder,
            sink,
            mix: vec![[0.0; 2]; BLOCK],
            packet: Vec::new(),
        })
    }

    fn formats(&self) -> Vec<AudioFormat> {
        let format = |t: &Track| AudioFormat {
            name: t.config.name.clone(),
            sample_rate: SAMPLE_RATE,
            channels: 2,
            bitrate: t.encoder.bitrate,
            specific_config: t.encoder.specific_config.clone(),
        };
        self.tracks.iter().map(format).collect()
    }

    unsafe fn run(&mut self, stop: &AtomicBool, live: &[Live]) {
        // Tells the scheduler that this is audio work. Optional.
        let mut task = 0;
        let class = AvSetMmThreadCharacteristicsW(w!("Audio"), &mut task);
        // A normal sleep can end much later than asked, because it waits for
        // the next step of the system timer.
        let timer = CreateWaitableTimerExW(
            None,
            None,
            CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
            TIMER_ALL_ACCESS.0,
        )
        .unwrap_or_default();
        let first = -(PERIOD_MS as i64) * 10_000;
        let armed = SetWaitableTimer(timer, &first, PERIOD_MS, None, None, false).is_ok();
        let mut scanned: Option<Instant> = None;
        while !stop.load(Relaxed) {
            let now = self.wake();
            self.read();
            self.encode(live, now);
            // Looking for a program takes several milliseconds. Here they come out
            // of the time until the next read.
            if scanned.is_none_or(|t| t.elapsed() >= SCAN) {
                self.scan();
                scanned = Some(Instant::now());
            }
            if armed {
                WaitForSingleObject(timer, INFINITE);
            } else {
                std::thread::sleep(Duration::from_millis(PERIOD_MS as u64));
            }
        }
        if !timer.is_invalid() {
            let _ = CloseHandle(timer);
        }
        if let Ok(class) = class {
            let _ = AvRevertMmThreadCharacteristics(class);
        }
    }

    /// Starts again in the present if the computer slept. Usually the recording has
    /// stopped before. Returns the time.
    fn wake(&mut self) -> i64 {
        let now = self.epoch.sample(counter());
        if now - self.next * BLOCK as i64 > SLEPT {
            self.next = now.div_euclid(BLOCK as i64);
            for track in &mut self.tracks {
                track.timeline = Timeline::new(self.next * BLOCK as i64);
            }
        }
        now
    }

    /// Opens missing streams and follows applications and default devices.
    fn scan(&mut self) {
        let processes = self.watch.changed();
        for track in &mut self.tracks {
            if track.process.as_ref().is_some_and(|p| !p.is_running()) {
                (track.process, track.stream) = (None, None);
            }
            let missing = track.stream.is_none();
            // Failures are retried with the next scan. Until then the track
            // is silent.
            match &track.config.source {
                Source::Mix => {}
                Source::Microphone { device } => {
                    // Another one may be the default one now, or none.
                    let id = wasapi::microphone_id(device).ok();
                    if track.microphone.as_ref().map(Microphone::id) != id.as_deref() {
                        let open = |id| Microphone::new(id, &self.folder).ok();
                        track.microphone = id.and_then(open);
                    }
                }
                Source::App { app } => {
                    if track.process.is_none() && processes {
                        track.process = Process::find(app);
                    }
                    if missing {
                        track.stream =
                            track.process.as_ref().and_then(|p| Stream::process(p.pid, false).ok());
                    }
                }
                Source::Desktop { except } => {
                    if track.process.is_none() && !except.is_empty() && processes {
                        track.process = Process::find(except);
                        if track.process.is_some() {
                            track.stream = None;
                        }
                    }
                    if track.stream.is_none() {
                        // If there is nothing else to exclude, exclude Latch.
                        // That records every sound except its own.
                        let pid = track.process.as_ref().map_or(std::process::id(), |p| p.pid);
                        track.stream = Stream::process(pid, true).ok();
                    }
                }
            }
        }
    }

    fn read(&mut self) {
        let epoch = self.epoch;
        for track in &mut self.tracks {
            let write = |at, frames: &[Frame]| track.timeline.write(epoch.sample(at), frames);
            if track.stream.as_mut().is_some_and(|s| s.read(write).is_err()) {
                track.stream = None;
            }
        }
        // Behind the programs, because a microphone that changes its mode takes some
        // milliseconds, and Windows keeps its sound much longer.
        for track in &mut self.tracks {
            let write = |at, frames: &[Frame]| track.timeline.write(epoch.sample(at), frames);
            if track.microphone.as_mut().is_some_and(|m| m.read(write).is_err()) {
                track.microphone = None;
            }
        }
    }

    /// Encodes what is complete at the time `now` of `wake`. The clock is not read
    /// again, because the computer can also sleep between the two.
    fn encode(&mut self, live: &[Live], now: i64) {
        for (track, live) in self.tracks.iter_mut().zip(live) {
            track.config.gain = f32::from_bits(live.gain.load(Relaxed));
        }
        let ready = now - MARGIN;
        while (self.next + 1) * BLOCK as i64 <= ready {
            // The sum has to be complete before the mix track is encoded.
            self.mix.fill([0.0; 2]);
            for track in &mut self.tracks {
                if track.config.source == Source::Mix || !track.timeline.read(&mut track.block) {
                    track.block.fill([0.0; 2]);
                    continue;
                }
                let gain = track.config.gain;
                for (sum, frame) in self.mix.iter_mut().zip(&mut track.block) {
                    *frame = frame.map(|v| v * gain);
                    *sum = [sum[0] + frame[0], sum[1] + frame[1]];
                }
            }
            let at = (self.next * BLOCK as i64 - self.delay) * TICKS_PER_AUDIO_SAMPLE;
            for (i, track) in self.tracks.iter_mut().enumerate() {
                let mixed = track.config.source == Source::Mix;
                let frames = if mixed { &self.mix } else { &track.block };
                let gain = if mixed { track.config.gain } else { 1.0 };
                let mut peak = 0f32;
                let mut pcm = [0i16; BLOCK * 2];
                for (to, from) in pcm.iter_mut().zip(frames.as_flattened()) {
                    let value = from * gain;
                    peak = peak.max(value.abs());
                    *to = (value * 32767.0) as i16;
                }
                live[i].peak.fetch_max(peak.min(1.0).to_bits(), Relaxed);
                // Sound below one step of 16 bits is silence too.
                track.silent = if pcm == [0; BLOCK * 2] { track.silent + 1 } else { 0 };
                if track.silent > SETTLED {
                    (self.sink)(i, at, &aac::SILENCE);
                } else if track.encoder.encode(&pcm, &mut self.packet).is_ok()
                    && !self.packet.is_empty()
                {
                    (self.sink)(i, at, &self.packet);
                }
            }
            self.next += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        process::{Child, Command, Stdio},
        sync::{Arc, Mutex},
    };
    use windows::Win32::{
        Media::Audio::*,
        System::Com::{CLSCTX_ALL, CoCreateInstance},
    };

    const TONE: &str = "LATCH_TEST_TONE";

    /// Not a test by itself: `play` runs copies of this executable with it.
    #[test]
    #[ignore = "helper of the separation test"]
    fn tone_player() {
        let Ok(hz) = std::env::var(TONE) else { return };
        let hz: f64 = hz.parse().unwrap();
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).unwrap();
            let devices: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).unwrap();
            let device = devices.GetDefaultAudioEndpoint(eRender, eConsole).unwrap();
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None).unwrap();
            let format = WAVEFORMATEX {
                wFormatTag: 3,
                nChannels: 2,
                nSamplesPerSec: 48_000,
                nAvgBytesPerSec: 384_000,
                nBlockAlign: 8,
                wBitsPerSample: 32,
                cbSize: 0,
            };
            let flags =
                AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            client
                .Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 1_000_000, 0, &format, None)
                .unwrap();
            let render: IAudioRenderClient = client.GetService().unwrap();
            let size = client.GetBufferSize().unwrap();
            client.Start().unwrap();
            let mut n = 0u64;
            // The parent ends this process. The limit is for a crashed parent.
            while n < 48_000 * 20 {
                let free = size - client.GetCurrentPadding().unwrap();
                let to = render.GetBuffer(free).unwrap().cast::<Frame>();
                for i in 0..free as usize {
                    let phase = n as f64 * hz * std::f64::consts::TAU / 48_000.0;
                    *to.add(i) = [phase.sin() as f32 * 0.01; 2];
                    n += 1;
                }
                render.ReleaseBuffer(free, 0).unwrap();
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }

    /// Plays a tone from a process called `name`.
    fn play(name: &str, hz: u32) -> Child {
        let exe = std::env::temp_dir().join(name);
        std::fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
        Command::new(exe)
            .args(["--ignored", "--exact", "engine::tests::tone_player"])
            .env(TONE, hz.to_string())
            .stdout(Stdio::null())
            .spawn()
            .unwrap()
    }

    /// Level of a tone in decibels relative to full scale.
    fn level(samples: &[i16], hz: f64) -> f64 {
        let (mut re, mut im) = (0.0, 0.0);
        for (i, s) in samples.iter().enumerate() {
            let phase = i as f64 * hz * std::f64::consts::TAU / 48_000.0;
            re += *s as f64 * phase.cos();
            im += *s as f64 * phase.sin();
        }
        20.0 * (2.0 * re.hypot(im) / samples.len() as f64 / 32_768.0).max(1e-9).log10()
    }

    /// The recording runs on if the computer falls asleep while the menu of the
    /// tray icon is open.
    #[test]
    fn a_night_leaves_no_sound_behind() {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).unwrap() };
        let track =
            config::Track { name: "mix".into(), source: Source::Mix, enabled: true, gain: 1.0 };
        let times = Arc::new(Mutex::new(Vec::new()));
        let store = times.clone();
        let sink: Sink = Box::new(move |_, at, _| store.lock().unwrap().push(at));
        let epoch = Epoch(counter());
        let mut worker = Worker::new(&[track], 160, epoch, std::env::temp_dir(), sink).unwrap();
        let live = [Live { peak: AtomicU32::new(0), gain: AtomicU32::new(1f32.to_bits()) }];
        // Units of 100 ns.
        let night = 8 * 3600 * 10_000_000;
        worker.epoch.0 -= night;
        worker.wake();
        std::thread::sleep(Duration::from_millis(200));
        let now = worker.wake();
        // The next one begins while the sound is read.
        worker.epoch.0 -= night;
        worker.encode(&live, now);
        let times = times.lock().unwrap();
        assert!((1..20).contains(&times.len()), "{} packets", times.len());
        let hours = times[0] / latch_core::media::TICKS_PER_SECOND / 3600;
        assert!((7..=8).contains(&hours), "the first one after {hours} h");
    }

    #[test]
    #[ignore = "plays two quiet tones"]
    fn applications_end_up_in_their_own_track() {
        let track = |name: &str, source| config::Track {
            name: name.into(),
            source,
            enabled: true,
            gain: 1.0,
        };
        let app = "latch-tone-a.exe".to_string();
        let tracks = [
            track("mix", Source::Mix),
            track("app", Source::App { app: app.clone() }),
            track("rest", Source::Desktop { except: app.clone() }),
        ];
        let packets = Arc::new(Mutex::new(vec![Vec::new(); 3]));
        let store = packets.clone();
        let sink: Sink = Box::new(move |track, at, packet| {
            store.lock().unwrap()[track].push((at, packet.to_vec()));
        });
        // The application starts after the recording, like a user would do it.
        let folder = std::env::temp_dir();
        let engine = Engine::start(&tracks, 160, Epoch(counter()), &folder, sink).unwrap();
        let mut rest = play("latch-tone-b.exe", 2500);
        std::thread::sleep(Duration::from_millis(500));
        let mut target = play(&app, 1000);
        std::thread::sleep(Duration::from_secs(6));
        let levels = engine.levels();
        let config = engine.formats()[0].specific_config.clone();
        drop(engine);
        for child in [&mut rest, &mut target] {
            child.kill().unwrap();
            child.wait().unwrap();
        }

        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).unwrap() };
        println!("peaks {levels:?}");
        let mut heard = Vec::new();
        for track in packets.lock().unwrap().iter() {
            let step = BLOCK as i64 * TICKS_PER_AUDIO_SAMPLE;
            assert!(track.windows(2).all(|p| p[1].0 - p[0].0 == step), "a gap in the packets");
            let mut decoder = aac::Decoder::new(&config).unwrap();
            let mut pcm = Vec::new();
            track.iter().for_each(|(_, p)| decoder.decode(p, &mut pcm).unwrap());
            let end = &pcm[pcm.len() - 72_000..pcm.len() - 24_000];
            heard.push((level(end, 1000.0), level(end, 2500.0)));
        }
        println!("levels at 1000 Hz (app) and 2500 Hz (rest): {heard:.1?}");
        let (on, off) = (-46.0, -75.0);
        assert!(heard[0].0 > on && heard[0].1 > on, "the mix misses a source");
        assert!(heard[1].0 > on && heard[1].1 < off, "the app track is not clean");
        assert!(heard[2].0 < off && heard[2].1 > on, "the desktop track is not clean");
    }
}
