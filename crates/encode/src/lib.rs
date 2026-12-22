//! Hardware video encoders behind one interface.
//!
//! An encoder owns its input textures. The capture side renders straight into
//! them, so a frame is written once and never copied on its way to the encoder.
//!
//! Intel is implemented through the VPL runtime that ships with the driver.
//! NVENC, AMF or D3D12 only need another [`Encoder`] and an arm in [`open`].

mod packager;
mod vpl;
mod vpl_sys;

use std::fmt;

use latch_core::media::{VideoCodec, VideoFormat};
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};

pub const VENDOR_INTEL: u32 = 0x8086;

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
    /// No backend exists for this GPU vendor.
    UnsupportedGpu(u32),
    /// The driver is installed without its encoder runtime.
    RuntimeMissing(String),
    /// The driver rejected these settings.
    Rejected {
        call: &'static str,
        status: i32,
    },
    /// The GPU was reset or removed. The device has to be created again.
    DeviceLost,
    Windows(windows::core::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedGpu(vendor) => {
                write!(f, "no encoder backend for GPU vendor {vendor:#06x}")
            }
            Self::RuntimeMissing(why) => write!(f, "encoder runtime not found: {why}"),
            Self::Rejected { call, status } => write!(f, "{call} failed with status {status}"),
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

/// Opens the best encoder for the GPU that owns `device`.
pub fn open(
    vendor: u32,
    device: &ID3D11Device,
    settings: &Settings,
) -> Result<Box<dyn Encoder>, Error> {
    match vendor {
        VENDOR_INTEL => Ok(Box::new(vpl::VplEncoder::new(device, settings)?)),
        other => Err(Error::UnsupportedGpu(other)),
    }
}

/// Whether the GPU can encode `codec`.
pub fn supports(vendor: u32, device: &ID3D11Device, codec: VideoCodec) -> bool {
    // The smallest session that every driver accepts. Opening it is the only
    // answer that can be trusted.
    let settings =
        Settings { codec, width: 1280, height: 720, fps: 60, ten_bit: false, quantiser: 40 };
    open(vendor, device, &settings).is_ok()
}
