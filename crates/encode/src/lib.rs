//! Hardware video encoders behind one interface.
//!
//! An encoder owns its input textures. The capture side renders straight into
//! them, so a frame is never copied on its way to the encoder.
//!
//! Intel and NVIDIA GPUs use the runtimes of their drivers first. Media
//! Foundation is their fallback and serves all other GPUs. A new backend needs
//! an [`Encoder`], a variant of [`Backend`] and a place in [`backends`].

mod check;
mod direct;
mod intel;
mod mf;
mod nvenc;
mod nvenc_sys;
mod packager;
mod trial;
mod vpl;
mod vpl_sys;

use std::fmt;

pub use check::check;
pub use direct::Direct;
use latch_core::media::{VideoCodec, VideoFormat};
/// Version of [`Backend::Intel`]. What an older one could do says nothing.
pub use latch_intel::REVISION as INTEL_REVISION;
pub use packager::GOP_SECONDS;
pub use trial::{answer_check, check_apart};
use windows::{
    Win32::Graphics::{
        Direct3D11::*,
        Dxgi::Common::{
            DXGI_FORMAT, DXGI_FORMAT_AYUV, DXGI_FORMAT_NV12, DXGI_FORMAT_P010, DXGI_FORMAT_Y410,
            DXGI_RATIONAL, DXGI_SAMPLE_DESC,
        },
    },
    core::Interface,
};

pub const VENDOR_INTEL: u32 = 0x8086;
pub const VENDOR_NVIDIA: u32 = 0x10de;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    pub codec: VideoCodec,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// Ten bits for each value instead of eight.
    pub ten_bit: bool,
    /// The colour of every pixel instead of every fourth.
    pub full_colour: bool,
    /// Constant quantiser in the scale of the codec.
    pub quantiser: u16,
}

impl Settings {
    /// Size of the surfaces for Intel GPUs. In full colour their driver takes
    /// the height of the surface for that of the reference frames, which end at
    /// a multiple of eight. The upper rows got wrong colours in other heights.
    fn intel_surface(&self) -> (u32, u32) {
        (self.width, self.height.next_multiple_of(8))
    }

    /// What the input textures look like.
    pub fn input_format(&self) -> DXGI_FORMAT {
        match (self.ten_bit, self.full_colour) {
            (false, false) => DXGI_FORMAT_NV12,
            (true, false) => DXGI_FORMAT_P010,
            (false, true) => DXGI_FORMAT_AYUV,
            (true, true) => DXGI_FORMAT_Y410,
        }
    }
}

#[derive(Debug)]
pub enum Error {
    /// The encoder runtime is missing, is too old or lacks the codec.
    RuntimeMissing(String),
    /// A call to the driver failed, for example because of the settings.
    Rejected {
        call: &'static str,
        status: i32,
        /// An explanation, from the driver or from Latch. Often empty.
        detail: String,
    },
    /// The GPU hangs, or it was reset or removed. The device has to be created
    /// again.
    DeviceLost,
    Windows(windows::core::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RuntimeMissing(why) => write!(f, "encoder runtime not found: {why}"),
            Self::Rejected { call, status, detail } => {
                write!(f, "{call} failed with status {status}")?;
                if detail.is_empty() { Ok(()) } else { write!(f, ": {detail}") }
            }
            Self::DeviceLost => write!(f, "the GPU was reset"),
            Self::Windows(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<windows::core::Error> for Error {
    fn from(e: windows::core::Error) -> Self {
        Self::Windows(e)
    }
}

/// One access unit, ready to be stored as an MP4 sample.
pub struct Encoded<'a> {
    pub key: bool,
    /// Session ticks.
    pub dts: i64,
    pub composition_offset: i32,
    pub data: &'a [u8],
}

pub type Sink<'a> = &'a mut dyn FnMut(Encoded<'_>);

pub trait Encoder {
    /// Input textures.
    fn surfaces(&self) -> &[ID3D11Texture2D];

    /// The format of the input. It has fewer bits or less colour than the
    /// settings ask for if the GPU cannot do more. BGRA has the colour of every
    /// pixel.
    fn input_format(&self) -> DXGI_FORMAT {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: a plain query.
        unsafe { self.surfaces()[0].GetDesc(&mut desc) };
        desc.Format
    }

    /// A surface that the encoder does not read any more. The one submitted
    /// last is never returned, so it can be submitted again as a repeat.
    fn free_surface(&self) -> Option<usize>;

    /// Submits a surface. Finished access units are passed to `sink`, usually
    /// those of earlier frames. Frames may be unevenly spaced. Key frames still
    /// come every two seconds.
    fn encode(&mut self, surface: usize, pts: i64, sink: Sink<'_>) -> Result<(), Error>;

    /// Whether [`Encoder::encode_desktop`] works.
    fn reads_desktop(&self) -> bool {
        false
    }

    /// Encodes a BGRA picture of the right size that belongs to Windows, and
    /// waits until the GPU has read it. It needs no surface and no copy, but it
    /// cannot be repeated. The surface that was encoded last still can.
    fn encode_desktop(
        &mut self,
        _picture: &ID3D11Texture2D,
        _pts: i64,
        _sink: Sink<'_>,
    ) -> Result<(), Error> {
        unreachable!("this encoder does not read the desktop")
    }

    /// Finishes all pending frames.
    fn flush(&mut self, sink: Sink<'_>) -> Result<(), Error>;

    /// Known once the first key frame is out.
    fn format(&self) -> Option<&VideoFormat>;

    /// One line for logs and the settings window.
    fn describe(&self) -> String;
}

/// A way to reach the encoder of a GPU.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    /// The driver of Intel without its runtime. Never chosen by itself: see
    /// [`knows_driver`].
    Intel,
    /// Intel VPL.
    Vpl,
    /// NVIDIA NVENC.
    Nvenc,
    /// What the driver registers with Windows. Works on every vendor.
    MediaFoundation,
}

impl Backend {
    pub fn open(
        self,
        device: &ID3D11Device,
        settings: &Settings,
    ) -> Result<Box<dyn Encoder>, Error> {
        // Most GPUs and players do not support ten bit H.264.
        let ten_bit = settings.ten_bit && settings.codec != VideoCodec::H264;
        // Only HEVC has an encoder for full colour from both Intel and NVIDIA.
        // Media Foundation is a fallback, so it always takes the common format.
        let full_colour = settings.full_colour
            && settings.codec == VideoCodec::Hevc
            && self != Self::MediaFoundation;
        let open = |(ten_bit, full_colour)| -> Result<Box<dyn Encoder>, Error> {
            let settings = &Settings { ten_bit, full_colour, ..*settings };
            if (ten_bit || full_colour) && !converts(device, settings.input_format()) {
                let detail = "the GPU cannot turn the screen into this format".into();
                return Err(Error::Rejected { call: "Backend::open", status: 0, detail });
            }
            Ok(match self {
                Self::Intel => Box::new(intel::IntelEncoder::new(device, settings)?),
                Self::Vpl => Box::new(vpl::VplEncoder::new(device, settings)?),
                Self::Nvenc => Box::new(nvenc::NvencEncoder::new(device, settings)?),
                Self::MediaFoundation => Box::new(mf::MfEncoder::new(device, settings)?),
            })
        };
        match self {
            // oneVPL takes over from this one, and it may manage all that is wanted.
            Self::Intel => open((ten_bit, full_colour)),
            _ => most((ten_bit, full_colour), open),
        }
    }
}

/// Opens an encoder with ten bits and full colour, or with as much of what is
/// wanted as works. Full colour makes the greater difference, so the ten bits go
/// first.
fn most<T>(
    wanted: (bool, bool),
    open: impl Fn((bool, bool)) -> Result<T, Error>,
) -> Result<T, Error> {
    let mut result = open(wanted);
    for less in [(false, true), (true, false), (false, false)] {
        // Asking for less cannot help a GPU that is gone.
        if matches!(result, Ok(_) | Err(Error::DeviceLost)) {
            break;
        }
        if less != wanted && less.0 <= wanted.0 && less.1 <= wanted.1 {
            result = open(less);
        }
    }
    result
}

/// Whether the video engine can turn the picture of the screen into `format`.
fn converts(device: &ID3D11Device, format: DXGI_FORMAT) -> bool {
    let rate = DXGI_RATIONAL { Numerator: 60, Denominator: 1 };
    let desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
        InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
        InputFrameRate: rate,
        InputWidth: 1280,
        InputHeight: 720,
        OutputFrameRate: rate,
        OutputWidth: 1280,
        OutputHeight: 720,
        Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
    };
    // SAFETY: the description outlives the call, and the rest are queries.
    let support = device.cast::<ID3D11VideoDevice>().and_then(|device| unsafe {
        device.CreateVideoProcessorEnumerator(&desc)?.CheckVideoProcessorFormat(format)
    });
    support.is_ok_and(|s| s & D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_OUTPUT.0 as u32 != 0)
}

/// Backends to try on a GPU, best first.
pub fn backends(vendor: u32) -> &'static [Backend] {
    match vendor {
        VENDOR_INTEL => &[Backend::Vpl, Backend::MediaFoundation],
        VENDOR_NVIDIA => &[Backend::Nvenc, Backend::MediaFoundation],
        _ => &[Backend::MediaFoundation],
    }
}

/// Whether [`Backend::Intel`] was made for this GPU and this codec. Before it is
/// used, it has to pass [`check_apart`] with the driver of the PC.
pub fn knows_driver(vendor: u32, device: u32, codec: VideoCodec) -> bool {
    vendor == VENDOR_INTEL && codec == VideoCodec::Hevc && latch_intel::tested(device)
}

/// Opens the best encoder for the GPU that owns `device`.
pub fn open(
    vendor: u32,
    device: &ID3D11Device,
    settings: &Settings,
) -> Result<Box<dyn Encoder>, Error> {
    let mut first = None;
    for backend in backends(vendor) {
        match backend.open(device, settings) {
            Ok(encoder) => return Ok(encoder),
            // Another backend cannot help a GPU that is gone.
            Err(Error::DeviceLost) => return Err(Error::DeviceLost),
            // The preferred backend knows best what is wrong.
            Err(e) => first = first.or(Some(e)),
        }
    }
    Err(first.expect("every GPU has a backend"))
}

/// Textures that the capture side renders into and the encoder reads.
fn input_textures(
    device: &ID3D11Device,
    (width, height): (u32, u32),
    format: DXGI_FORMAT,
    count: usize,
    video_encoder: bool,
) -> Result<Vec<ID3D11Texture2D>, Error> {
    let bind =
        D3D11_BIND_RENDER_TARGET.0 | if video_encoder { D3D11_BIND_VIDEO_ENCODER.0 } else { 0 };
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: bind as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let mut textures = Vec::with_capacity(count);
    for _ in 0..count {
        let mut texture = None;
        // SAFETY: the description is complete and outlives the call.
        unsafe { device.CreateTexture2D(&desc, None, Some(&mut texture))? };
        textures.extend(texture);
    }
    Ok(textures)
}

/// Whether the GPU can encode `codec`, with the colour of every pixel if
/// `full_colour` is set.
///
/// On an Intel GPU without oneVPL this opens a second encoder of Windows next to
/// the one of the recording. Two that encode at once crashed in the tests, but
/// opening one did no harm.
pub fn supports(vendor: u32, device: &ID3D11Device, codec: VideoCodec, full_colour: bool) -> bool {
    // A small session that every driver accepts. Only opening it gives an
    // answer that can be trusted.
    let (width, height) = (1280, 720);
    let settings =
        Settings { codec, width, height, fps: 60, ten_bit: false, full_colour, quantiser: 40 };
    // Through Windows there is no full colour, so nothing needs to be opened.
    let mut able =
        backends(vendor).iter().filter(|b| !full_colour || **b != Backend::MediaFoundation);
    able.any(|backend| {
        let encoder = backend.open(device, &settings);
        encoder.is_ok_and(|encoder| encoder.input_format() == settings.input_format())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gpu_gets_as_much_as_it_can_do() {
        let opened = |wanted, works: &[(bool, bool)]| {
            let missing = || Error::RuntimeMissing("format".into());
            most(wanted, |c| works.contains(&c).then_some(c).ok_or_else(missing)).ok()
        };
        let (plain, ten, full, both) = ((false, false), (true, false), (false, true), (true, true));
        assert_eq!(opened(both, &[plain, ten, full, both]), Some(both));
        assert_eq!(opened(both, &[plain, ten, full]), Some(full));
        assert_eq!(opened(both, &[plain, ten]), Some(ten));
        assert_eq!(opened(both, &[plain]), Some(plain));
        // Nobody gets more than they want.
        assert_eq!(opened(ten, &[plain, full, both]), Some(plain));
        assert_eq!(opened(full, &[plain, ten, both]), Some(plain));
        assert_eq!(opened(plain, &[ten, full, both]), None);
        // Without another try, because the device is gone.
        let lost = most(both, |c| if c == both { Err(Error::DeviceLost) } else { Ok(()) });
        assert!(matches!(lost, Err(Error::DeviceLost)));
    }
}
