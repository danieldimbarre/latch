//! Every way to reach every encoder, one after the other.

use std::time::{Duration, Instant};

use latch_capture::Target;
use latch_core::{
    config::{Codec, Config, EncoderPath},
    media::TICKS_PER_SECOND,
};
use latch_encode::{Backend, Encoder, Settings, backends};
use windows::Win32::Graphics::{
    Direct3D11::{
        D3D11_BIND_SHADER_RESOURCE, D3D11_SUBRESOURCE_DATA, D3D11_TEXTURE2D_DESC,
        D3D11_USAGE_DEFAULT, ID3D11Texture2D,
    },
    Dxgi::Common::{DXGI_FORMAT_NV12, DXGI_SAMPLE_DESC},
};

use crate::{
    Speed, Trial,
    cycles::{Clock, hurry},
    game::Game,
    picture::{FRAMES, Picture, order},
};

/// As fast as possible, so many times this long. The best one counts: a GPU
/// takes a moment to raise its clock, and other programs only make it slower.
const SPRINT: Duration = Duration::from_millis(150);
const SPRINTS: usize = 6;
/// At the speed of the recording for this long.
const WALK: Duration = Duration::from_millis(600);
/// Next to a game, so many times this long, with as much time without it.
const VISIT: Duration = Duration::from_millis(130);
const VISITS: usize = 8;

type Error = latch_encode::Error;

pub fn run(
    config: &Config,
    tell: &mut dyn FnMut(f32, Codec, EncoderPath),
) -> Result<(Target, Vec<Trial>), String> {
    hurry();
    let target = Target::open(&config.capture.monitor).map_err(|e| e.to_string())?;
    let size = config.video.clip_size((target.monitor.width, target.monitor.height));
    let film = Film::new(&target, size).map_err(|e| e.to_string())?;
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
            ten_bit: false,
            full_colour: false,
            quantiser: config.video.quality.quantiser(*codec),
        };
        let result = attempt(*backend, &target, &settings, &film, &clock);
        if matches!(result, Err(Error::DeviceLost)) {
            return Err("a GPU reiniciou durante o teste".into());
        }
        trials.push(Trial { codec: *codec, path, result: result.map_err(|e| e.to_string()) });
    }
    Ok((target, trials))
}

/// Frames in video memory, ready to be copied to an encoder.
struct Film(Vec<ID3D11Texture2D>);

impl Film {
    fn new(target: &Target, (width, height): (u32, u32)) -> windows::core::Result<Self> {
        let picture = Picture::new(width, height);
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            ..Default::default()
        };
        let mut textures = Vec::new();
        for index in 0..FRAMES {
            let frame = picture.frame(index);
            let content = D3D11_SUBRESOURCE_DATA {
                pSysMem: frame.as_ptr().cast(),
                SysMemPitch: width,
                SysMemSlicePitch: 0,
            };
            let mut texture = None;
            // SAFETY: the picture has the size that the description gives.
            unsafe { target.device.CreateTexture2D(&desc, Some(&content), Some(&mut texture))? };
            textures.extend(texture);
        }
        Ok(Self(textures))
    }
}

struct Recording<'a> {
    encoder: Box<dyn Encoder>,
    target: &'a Target,
    film: &'a Film,
    fps: u32,
    frames: usize,
    /// The surface with the last picture.
    surface: usize,
    /// Frames that showed the last picture again.
    repeated: usize,
}

impl Recording<'_> {
    fn frame(&mut self) -> Result<(), Error> {
        // Without a free surface the encoder is behind and gets the last picture
        // again, like in the recorder.
        if let Some(surface) = self.encoder.free_surface() {
            let source = &self.film.0[order(self.frames)];
            // SAFETY: both textures have the same size and format.
            unsafe {
                self.target.context.CopyResource(&self.encoder.surfaces()[surface], source);
                self.target.context.Flush();
            }
            self.surface = surface;
        } else {
            self.repeated += 1;
        }
        let pts = self.frames as i64 * TICKS_PER_SECOND / self.fps as i64;
        self.frames += 1;
        self.encoder.encode(self.surface, pts, &mut |_| {})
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
    film: &Film,
    clock: &Clock,
) -> Result<Speed, Error> {
    let encoder = backend.open(&target.device, settings)?;
    let mut recording =
        Recording { encoder, target, film, fps: settings.fps, frames: 0, surface: 0, repeated: 0 };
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

    let first = recording.frames;
    let mut walked = Ok(());
    let spent = clock.time(|| walked = recording.walk(WALK));
    walked?;
    let cpu_us = spent / (recording.frames - first) as f64;

    // Taking turns, and turns in going first, cancels out what changes slowly.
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
    lost.sort_by(f64::total_cmp);
    let typical = &lost[lost.len() / 4..lost.len() - lost.len() / 4];
    let mean = || (typical.iter().sum::<f64>() / typical.len() as f64).max(0.0) as f32;
    let game = (!typical.is_empty()).then(mean);
    Ok(Speed {
        fps: fps as f32,
        cpu_us: cpu_us as f32,
        kept: (shown as f64 / due).min(1.0) as f32,
        game,
    })
}
