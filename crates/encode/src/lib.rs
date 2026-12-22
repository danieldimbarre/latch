//! Hardware video encoders behind one interface.
//!
//! An encoder owns its input textures. The capture side renders straight into
//! them, so a frame is written once and never copied on its way to the encoder.
//!
//! Intel and NVIDIA are driven through the runtimes that ship with their
//! drivers, everything else through Media Foundation. A new backend only needs
//! another [`Encoder`] and a place in [`backends`].

mod mf;
mod nvenc;
mod nvenc_sys;
mod packager;
mod vpl;
mod vpl_sys;

use std::fmt;

use latch_core::media::{VideoCodec, VideoFormat};
use windows::Win32::Graphics::{
    Direct3D11::{
        D3D11_BIND_RENDER_TARGET, D3D11_BIND_VIDEO_ENCODER, D3D11_TEXTURE2D_DESC,
        D3D11_USAGE_DEFAULT, ID3D11Device, ID3D11Texture2D,
    },
    Dxgi::Common::{DXGI_FORMAT_NV12, DXGI_FORMAT_P010, DXGI_SAMPLE_DESC},
};

pub const VENDOR_INTEL: u32 = 0x8086;
pub const VENDOR_NVIDIA: u32 = 0x10de;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    pub codec: VideoCodec,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub ten_bit: bool,
    /// Constant quantiser in the scale of the codec.
    pub quantiser: u16,
}

#[derive(Debug)]
pub enum Error {
    /// The driver is installed without its encoder runtime.
    RuntimeMissing(String),
    /// The driver rejected these settings.
    Rejected {
        call: &'static str,
        status: i32,
        /// What the driver says about it, often nothing.
        detail: String,
    },
    /// The GPU was reset or removed. The device has to be created again.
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
    /// Input textures in NV12, or P010 for ten bit.
    fn surfaces(&self) -> &[ID3D11Texture2D];

    /// A surface that the encoder does not read any more. The one submitted
    /// last is never returned, so it can be submitted again as a repeat.
    fn free_surface(&self) -> Option<usize>;

    /// Submits a surface. Finished access units are passed to `sink`, usually
    /// those of earlier frames. Frames need not be evenly spaced: key frames
    /// come every two seconds all the same.
    fn encode(&mut self, surface: usize, pts: i64, sink: Sink<'_>) -> Result<(), Error>;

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
        // No GPU makes ten bit H.264 that players accept.
        let ten_bit = settings.ten_bit && settings.codec != VideoCodec::H264;
        let settings = &Settings { ten_bit, ..*settings };
        Ok(match self {
            Self::Vpl => Box::new(vpl::VplEncoder::new(device, settings)?),
            Self::Nvenc => Box::new(nvenc::NvencEncoder::new(device, settings)?),
            Self::MediaFoundation => Box::new(mf::MfEncoder::new(device, settings)?),
        })
    }
}

/// Backends to try on a GPU, best first.
pub fn backends(vendor: u32) -> &'static [Backend] {
    match vendor {
        VENDOR_INTEL => &[Backend::Vpl, Backend::MediaFoundation],
        VENDOR_NVIDIA => &[Backend::Nvenc, Backend::MediaFoundation],
        _ => &[Backend::MediaFoundation],
    }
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
    settings: &Settings,
    count: usize,
    video_encoder: bool,
) -> Result<Vec<ID3D11Texture2D>, Error> {
    let bind =
        D3D11_BIND_RENDER_TARGET.0 | if video_encoder { D3D11_BIND_VIDEO_ENCODER.0 } else { 0 };
    let desc = D3D11_TEXTURE2D_DESC {
        Width: settings.width,
        Height: settings.height,
        MipLevels: 1,
        ArraySize: 1,
        Format: if settings.ten_bit { DXGI_FORMAT_P010 } else { DXGI_FORMAT_NV12 },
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

/// Whether the GPU can encode `codec`.
pub fn supports(vendor: u32, device: &ID3D11Device, codec: VideoCodec) -> bool {
    // The smallest session that every driver accepts. Opening it is the only
    // answer that can be trusted.
    let settings =
        Settings { codec, width: 1280, height: 720, fps: 60, ten_bit: false, quantiser: 40 };
    open(vendor, device, &settings).is_ok()
}
