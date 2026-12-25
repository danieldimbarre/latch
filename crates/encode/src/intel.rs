//! Encoder for HEVC on Intel GPUs without oneVPL. See the crate `latch-intel`.

use std::collections::VecDeque;

use latch_core::media::{VideoCodec, VideoFormat};
use latch_intel::{Config, Session};
use windows::Win32::Graphics::{
    Direct3D11::{ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D},
    Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
};

use crate::{Encoder, Error, Settings, Sink, input_textures, packager::Packager};

/// Two that are being encoded, the last one, and one that is being filled.
const SURFACES: usize = Session::RUNNING + 2;
/// oneVPL uses the quantiser of the settings for a few frames and coarser ones
/// for the rest. With this much less every frame looks better, except for the
/// worst ones of a very fast scene.
const FINER: u16 = 3;
/// From this quantiser on, speed counts more than the size of the file.
const QUICK: u16 = 28;

pub struct IntelEncoder {
    session: Session,
    context: ID3D11DeviceContext,
    textures: Vec<ID3D11Texture2D>,
    /// The last picture and its time, if the GPU does not encode it yet.
    waiting: Option<(usize, i64)>,
    running: VecDeque<Running>,
    last: Option<usize>,
    /// Whether the picture before belonged to Windows.
    direct: bool,
    packager: Packager,
    summary: String,
    reads_desktop: bool,
}

struct Running {
    /// `None` for a picture that belongs to Windows.
    surface: Option<usize>,
    key: bool,
    pts: i64,
}

impl From<latch_intel::Error> for Error {
    fn from(e: latch_intel::Error) -> Self {
        match e {
            latch_intel::Error::DeviceLost => Self::DeviceLost,
            latch_intel::Error::Windows(e) => Self::Windows(e),
            latch_intel::Error::Refused { call, status } => {
                Self::Rejected { call, status, detail: String::new() }
            }
            e => Self::Rejected { call: "latch-intel", status: 0, detail: e.to_string() },
        }
    }
}

/// The same for a session, or `None` if only oneVPL can do it.
fn config(settings: &Settings) -> Option<Config> {
    (settings.codec == VideoCodec::Hevc).then(|| Config {
        width: settings.width,
        height: settings.height,
        fps: settings.fps,
        ten_bit: settings.ten_bit,
        full_colour: settings.full_colour,
        quantiser: settings.quantiser.saturating_sub(FINER).min(51) as u8,
        speed: if settings.quantiser < QUICK { 4 } else { 6 },
    })
}

impl IntelEncoder {
    pub fn new(device: &ID3D11Device, settings: &Settings) -> Result<Self, Error> {
        let Some(config) = config(settings) else {
            return Err(Error::RuntimeMissing("only HEVC works without oneVPL".into()));
        };
        let session = Session::new(device, &config)?;
        let format = config.input_format();
        let size = settings.intel_surface();
        // The conversion of BGRA wants plain textures.
        let video_encoder = format != DXGI_FORMAT_B8G8R8A8_UNORM;
        Ok(Self {
            session,
            // SAFETY: a plain query.
            context: unsafe { device.GetImmediateContext()? },
            textures: input_textures(device, size, format, SURFACES, video_encoder)?,
            waiting: None,
            running: VecDeque::new(),
            last: None,
            direct: false,
            packager: Packager::new(settings).in_order(),
            summary: format!(
                "Intel driver, {:?}{}{} {}x{} at {} fps, quantiser {}, 0 B-frames",
                settings.codec,
                if settings.ten_bit { " 10 bit" } else { "" },
                if settings.full_colour { " 4:4:4" } else { "" },
                settings.width,
                settings.height,
                settings.fps,
                config.quantiser,
            ),
            // The desktop is no taller than the picture.
            reads_desktop: settings.full_colour
                && !settings.ten_bit
                && size == (settings.width, settings.height),
        })
    }

    /// Passes finished frames on, and waits until at most `left` are running.
    fn collect(&mut self, left: usize, sink: Sink<'_>) -> Result<(), Error> {
        while let Some(&Running { key, pts, .. }) = self.running.front() {
            let wait = self.running.len() > left;
            let packager = &mut self.packager;
            if !self.session.collect(wait, |unit| packager.deliver(unit, key, pts, sink))? {
                break;
            }
            self.running.pop_front();
        }
        Ok(())
    }

    /// Lets the GPU encode a picture, which is in a surface or belongs to Windows.
    fn submit(
        &mut self,
        picture: &ID3D11Texture2D,
        surface: Option<usize>,
        pts: i64,
        sink: Sink<'_>,
    ) -> Result<(), Error> {
        self.collect(Session::RUNNING - 1, sink)?;
        let key = self.packager.submit(pts);
        self.session.submit(picture, key)?;
        self.running.push_back(Running { surface, key, pts });
        Ok(())
    }

    /// The same for the picture that waits. Returns whether there was one.
    fn start(&mut self, sink: Sink<'_>) -> Result<bool, Error> {
        let Some((surface, pts)) = self.waiting.take() else { return Ok(false) };
        let picture = self.textures[surface].clone();
        self.submit(&picture, Some(surface), pts, sink)?;
        Ok(true)
    }
}

impl Encoder for IntelEncoder {
    fn surfaces(&self) -> &[ID3D11Texture2D] {
        &self.textures
    }

    fn free_surface(&self) -> Option<usize> {
        (0..self.textures.len())
            .find(|i| Some(*i) != self.last && !self.running.iter().any(|r| r.surface == Some(*i)))
    }

    fn encode(&mut self, surface: usize, pts: i64, sink: Sink<'_>) -> Result<(), Error> {
        // The GPU is about to convert this picture. Meanwhile it can encode the
        // one before. That lets it rest earlier than one after the other.
        let mut started = self.start(sink)?;
        (self.waiting, self.last) = (Some((surface, pts)), Some(surface));
        // The next picture may belong to Windows, which should not wait for two.
        if std::mem::take(&mut self.direct) {
            started = self.start(sink)?;
        }
        if !started {
            // The conversion does not begin by itself.
            // SAFETY: a plain call.
            unsafe { self.context.Flush() };
        }
        Ok(())
    }

    fn reads_desktop(&self) -> bool {
        self.reads_desktop
    }

    fn encode_desktop(
        &mut self,
        picture: &ID3D11Texture2D,
        pts: i64,
        sink: Sink<'_>,
    ) -> Result<(), Error> {
        self.start(sink)?;
        self.submit(picture, None, pts, sink)?;
        self.direct = true;
        // Windows gets the picture back afterwards.
        self.collect(0, sink)
    }

    fn flush(&mut self, sink: Sink<'_>) -> Result<(), Error> {
        self.start(sink)?;
        self.collect(0, sink)?;
        Ok(self.session.finish()?)
    }

    fn format(&self) -> Option<&VideoFormat> {
        self.packager.format()
    }

    fn describe(&self) -> String {
        self.summary.clone()
    }
}
