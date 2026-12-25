//! Every way to reach every encoder, one after the other.

use std::{
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

use latch_capture::{Processor, Target};
use latch_core::{
    config::{Codec, Config, EncoderPath},
    media::TICKS_PER_SECOND,
};
use latch_encode::{
    Backend, Direct, Encoded, Encoder, GOP_SECONDS, Settings, backends, check_apart, knows_driver,
};
use windows::Win32::Graphics::{
    Direct3D11::{
        D3D11_BIND_RENDER_TARGET, D3D11_SUBRESOURCE_DATA, D3D11_TEXTURE2D_DESC,
        D3D11_USAGE_DEFAULT, ID3D11Texture2D,
    },
    Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC},
};

use crate::{
    Speed, Trial,
    cycles::{Clock, hurry},
    game::Game,
    picture::{FRAMES, Picture, order},
};

/// Length of a run at full speed. The best one counts, because a GPU takes a
/// moment to raise its clock and other programs only make it slower.
const SPRINT: Duration = Duration::from_millis(150);
const SPRINTS: usize = 6;
/// Length of the run at the speed of the recording.
const WALK: Duration = Duration::from_millis(600);
/// Length of a run next to a game. The game also runs alone, as often and for
/// the same time.
const VISIT: Duration = Duration::from_millis(130);
const VISITS: usize = 8;

type Error = latch_encode::Error;

pub fn run(
    config: &Config,
    tell: &mut dyn FnMut(f32, Codec, EncoderPath),
) -> Result<(Target, Vec<Trial>), String> {
    hurry();
    let target = Target::open(&config.capture.monitor).map_err(|e| e.to_string())?;
    let screen = (target.monitor.width, target.monitor.height);
    let size = config.video.clip_size(screen);
    let film = film(&target, &Picture::new(screen.0, screen.1)).map_err(|e| e.to_string())?;
    let clock = Clock::new();
    let candidates: Vec<_> = [Codec::Av1, Codec::Hevc, Codec::H264]
        .into_iter()
        .flat_map(|codec| backends(target.monitor.vendor).iter().map(move |b| (codec, *b)))
        .collect();
    let mut trials = Vec::new();
    for (index, (codec, backend)) in candidates.iter().enumerate() {
        let path = match backend {
            // On a GPU without a backend of its own both paths are the same.
            Backend::MediaFoundation if backends(target.monitor.vendor).len() > 1 => {
                EncoderPath::Windows
            }
            _ => EncoderPath::Auto,
        };
        tell(index as f32 / candidates.len() as f32, *codec, path);
        let settings = Settings {
            codec: (*codec).into(),
            width: size.0,
            height: size.1,
            fps: config.capture.fps,
            ten_bit: config.video.ten_bit,
            full_colour: config.video.full_colour,
            quantiser: config.video.quality.quantiser(*codec),
        };
        // The recording does without oneVPL too if this works, unless too much went
        // wrong with it before.
        let monitor = &target.monitor;
        let own = *backend == Backend::Vpl
            && knows_driver(monitor.vendor, monitor.device, settings.codec)
            && check_apart(&monitor.id, &settings, &AtomicBool::new(false)).is_ok();
        let attempt = |backend| {
            let result = attempt(backend, &target, &settings, config, &film, &clock);
            // Any call can be the first one that fails after a reset.
            if result.is_err() && (matches!(result, Err(Error::DeviceLost)) || target.is_lost()) {
                return Err("a GPU reiniciou durante o teste".to_string());
            }
            Ok(result)
        };
        let mut result = attempt(if own { Backend::Intel } else { *backend })?;
        if own && result.is_err() {
            result = attempt(*backend)?;
        }
        trials.push(Trial { codec: *codec, path, result: result.map_err(|e| e.to_string()) });
    }
    Ok((target, trials))
}

/// What the screen shows, in video memory like the pictures of Windows.
fn film(target: &Target, picture: &Picture) -> windows::core::Result<Vec<ID3D11Texture2D>> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: picture.width as u32,
        Height: picture.height as u32,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
        ..Default::default()
    };
    let mut frames = Vec::new();
    for index in 0..FRAMES {
        let frame = picture.frame(index);
        let content = D3D11_SUBRESOURCE_DATA {
            pSysMem: frame.as_ptr().cast(),
            SysMemPitch: desc.Width * 4,
            SysMemSlicePitch: 0,
        };
        let mut texture = None;
        // SAFETY: the frame has the size that the description gives.
        unsafe { target.device.CreateTexture2D(&desc, Some(&content), Some(&mut texture))? };
        frames.extend(texture);
    }
    Ok(frames)
}

/// A recording that takes the way of the real one, from the picture of the
/// screen on.
struct Recording<'a> {
    encoder: Box<dyn Encoder>,
    processor: Processor,
    film: &'a [ID3D11Texture2D],
    direct: Direct,
    /// Whether the encoder reads the pictures itself that `direct` allows.
    reads_film: bool,
    fps: u32,
    frames: usize,
    /// The surface with the last picture.
    surface: usize,
    /// Frames that showed the last picture again.
    repeated: usize,
    /// Number and size of the frames that have come out, first the usual ones,
    /// then the key frames.
    written: [(usize, usize); 2],
}

impl Recording<'_> {
    fn frame(&mut self) -> Result<(), Error> {
        let picture = &self.film[order(self.frames)];
        let pts = self.frames as i64 * TICKS_PER_SECOND / self.fps as i64;
        self.frames += 1;
        let written = &mut self.written;
        let sink = &mut |unit: Encoded<'_>| {
            let (count, bytes) = &mut written[unit.key as usize];
            *count += 1;
            *bytes += unit.data.len();
        };
        if self.direct.next(TICKS_PER_SECOND / self.fps as i64) && self.reads_film {
            let start = Instant::now();
            self.encoder.encode_desktop(picture, pts, sink)?;
            self.direct.held(start.elapsed(), Duration::from_secs(1) / self.fps);
            return Ok(());
        }
        // Without a free surface the encoder is behind. It gets the last
        // picture again.
        if let Some(surface) = self.encoder.free_surface() {
            self.processor.convert(self.processor.input(picture)?, None, surface)?;
            self.surface = surface;
        } else {
            self.repeated += 1;
        }
        self.encoder.encode(self.surface, pts, sink)
    }

    /// Records at normal speed.
    fn walk(&mut self, time: Duration) -> Result<(), Error> {
        let (start, first) = (Instant::now(), self.frames);
        while start.elapsed() < time {
            self.frame()?;
            let due = Duration::from_secs_f64((self.frames - first) as f64 / self.fps as f64);
            std::thread::sleep(due.saturating_sub(start.elapsed()));
        }
        Ok(())
    }
}

fn attempt(
    backend: Backend,
    target: &Target,
    settings: &Settings,
    config: &Config,
    film: &[ID3D11Texture2D],
    clock: &Clock,
) -> Result<Speed, Error> {
    let encoder = backend.open(&target.device, settings)?;
    let screen = (target.monitor.width, target.monitor.height);
    // A recording that repeats every picture needs all of them converted.
    let reads_film = encoder.reads_desktop()
        && screen == (settings.width, settings.height)
        && target.is_upright()
        && config.capture.skip_static;
    let processor = Processor::new(
        &target.device,
        &target.context,
        screen,
        0,
        (settings.width, settings.height),
        config.video.stretch,
        encoder.surfaces(),
    )?;
    let mut recording = Recording {
        encoder,
        processor,
        film,
        direct: Direct::default(),
        // Not at full speed, because it has to wait for every picture.
        reads_film: false,
        fps: settings.fps,
        frames: 0,
        surface: 0,
        repeated: 0,
        written: Default::default(),
    };
    // The first frames wake the GPU up and are not counted.
    recording.walk(Duration::from_millis(100))?;

    let mut fps = 0f64;
    for sprint in 0..SPRINTS {
        let (start, first) = (Instant::now(), recording.frames);
        while start.elapsed() < SPRINT {
            recording.frame()?;
        }
        // The first one also fills the queue of the encoder.
        if sprint > 0 {
            fps = fps.max((recording.frames - first) as f64 / start.elapsed().as_secs_f64());
        }
    }

    recording.reads_film = reads_film;
    // If the GPU is too slow for that, a recording finds it out with the first 30
    // pictures. What it does from then on is measured.
    let settled = recording.frames + 36;
    while reads_film && recording.frames < settled {
        recording.walk(Duration::from_millis(50))?;
    }

    let (first, (count, bytes)) = (recording.frames, recording.written[0]);
    let mut walked = Ok(());
    let spent = clock.time(|| walked = recording.walk(WALK));
    walked?;
    let cpu_us = spent / (recording.frames - first) as f64;
    // This was too short to have its share of the key frames, which are much
    // larger, so all of them count that came until now.
    let mean = |count: usize, bytes: usize| bytes as f64 / count.max(1) as f64;
    let [usual, keys] = recording.written;
    let often = 1.0 / GOP_SECONDS as f64;
    let mbps = 8.0 / 1e6
        * (mean(usual.0 - count, usual.1 - bytes) * (settings.fps as f64 - often)
            + mean(keys.0, keys.1) * often);

    // The game is measured alone and next to the recording. The order
    // alternates, so that slow changes cancel out.
    let game = Game::start(&target.device)?;
    let mut lost = Vec::new();
    let (first, repeated) = (recording.frames, recording.repeated);
    for visit in 0..VISITS {
        let mut visited = Ok(());
        let alone = || game.pace(|| std::thread::sleep(VISIT));
        let mut together = || game.pace(|| visited = recording.walk(VISIT));
        let (alone, together) = if visit % 2 == 0 {
            (alone(), together())
        } else {
            let together = together();
            (alone(), together)
        };
        visited?;
        if let (Some(alone), Some(together)) = (alone, together) {
            lost.push(1.0 - alone.as_secs_f64() / together.as_secs_f64());
        }
    }
    drop(game);
    let shown = (recording.frames - first) as i64 - (recording.repeated - repeated) as i64;
    let due = VISIT.as_secs_f64() * VISITS as f64 * settings.fps as f64;
    recording.encoder.flush(&mut |_| {})?;
    // The highest and the lowest quarter do not count. Other programs cause
    // them.
    lost.sort_by(f64::total_cmp);
    let typical = &lost[lost.len() / 4..lost.len() - lost.len() / 4];
    let mean = || (typical.iter().sum::<f64>() / typical.len() as f64).max(0.0) as f32;
    let game = (!typical.is_empty()).then(mean);
    let format = recording.encoder.format();
    Ok(Speed {
        fps: fps as f32,
        cpu_us: cpu_us as f32,
        mbps: mbps as f32,
        kept: (shown as f64 / due).min(1.0) as f32,
        game,
        ten_bit: format.is_some_and(|f| f.ten_bit),
        full_colour: format.is_some_and(|f| f.full_colour),
    })
}
