//! Screen capture straight into encoder surfaces.
//!
//! A frame takes one step on the GPU: the video processor converts the desktop
//! image to the format of the encoder, scales it if necessary and writes into a
//! texture that the encoder reads. This does not touch the 3D queue, which a
//! game keeps busy, and no frame passes through system memory. Only a visible
//! cursor is drawn by the 3D queue, and that is a matter of a few pixels.
//!
//! An encoder that reads the format of the screen can do without this step, as
//! long as the picture has the right size and shows no cursor.

mod cursor;
mod duplication;
mod overlay;
mod processor;

use std::fmt;

use windows::{
    Win32::{
        Foundation::{HMODULE, LUID},
        Graphics::{
            Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1},
            Direct3D11::{
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                D3D11_CREATE_DEVICE_PREVENT_INTERNAL_THREADING_OPTIMIZATIONS,
                D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice,
                ID3D11Device, ID3D11DeviceContext,
            },
            Dxgi::{
                Common::{DXGI_MODE_ROTATION_IDENTITY, DXGI_MODE_ROTATION_UNSPECIFIED},
                CreateDXGIFactory1, IDXGIAdapter1, IDXGIDevice, IDXGIFactory1, IDXGIOutput,
            },
            Gdi::{
                DEVMODEW, DISPLAY_DEVICEW, ENUM_CURRENT_SETTINGS, EnumDisplayDevicesW,
                EnumDisplaySettingsW,
            },
        },
        UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext},
    },
    core::{Interface, PCWSTR},
};

pub use duplication::{Duplication, Picture};
pub use processor::Processor;

#[derive(Debug)]
pub enum Error {
    /// The chosen monitor is gone and there is no other.
    NoMonitor,
    /// The desktop cannot be captured right now: a mode change, the lock
    /// screen or a UAC prompt. Opening the capture again later will work.
    Interrupted,
    /// The GPU was reset or removed, or the monitor is not connected to it any
    /// more. The device has to be created again.
    DeviceLost,
    /// A laptop with two GPUs runs this program on the one that the monitor is
    /// not connected to. Only the settings of Windows can change that.
    OtherGpu,
    Windows(windows::core::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoMonitor => write!(f, "no monitor is connected"),
            Self::Interrupted => write!(f, "the desktop is not available"),
            Self::DeviceLost => write!(f, "the GPU was reset"),
            Self::OtherGpu => write!(f, "Windows runs this program on another GPU"),
            Self::Windows(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<windows::core::Error> for Error {
    fn from(e: windows::core::Error) -> Self {
        use windows::Win32::{
            Foundation::{E_ACCESSDENIED, E_INVALIDARG},
            Graphics::Dxgi::*,
        };
        match e.code() {
            DXGI_ERROR_DEVICE_REMOVED | DXGI_ERROR_DEVICE_RESET | DXGI_ERROR_DEVICE_HUNG => {
                Self::DeviceLost
            }
            DXGI_ERROR_UNSUPPORTED => Self::OtherGpu,
            DXGI_ERROR_ACCESS_LOST
            | DXGI_ERROR_ACCESS_DENIED
            | DXGI_ERROR_SESSION_DISCONNECTED
            | DXGI_ERROR_MODE_CHANGE_IN_PROGRESS
            | DXGI_ERROR_NOT_CURRENTLY_AVAILABLE
            | DXGI_ERROR_INVALID_CALL
            | E_ACCESSDENIED
            | E_INVALIDARG => Self::Interrupted,
            _ => Self::Windows(e),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Monitor {
    /// Display device name such as `\\.\DISPLAY1`.
    pub id: String,
    /// Name of the monitor in Windows, often just "Generic PnP Monitor".
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub refresh: u32,
    pub primary: bool,
    /// Name of the GPU the monitor is connected to.
    pub gpu: String,
    /// PCI vendor and device of that GPU.
    pub vendor: u32,
    pub device: u32,
}

fn text(utf16: &[u16]) -> String {
    let end = utf16.iter().position(|c| *c == 0).unwrap_or(utf16.len());
    String::from_utf16_lossy(&utf16[..end])
}

struct Found {
    monitor: Monitor,
    adapter: IDXGIAdapter1,
    output: IDXGIOutput,
    luid: LUID,
}

fn find() -> Result<Vec<Found>, Error> {
    // SAFETY: plain queries with correctly sized structures.
    unsafe {
        // Without this Windows reports scaled sizes on high DPI monitors.
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
        let mut found = Vec::new();
        for adapter in (0..).map_while(|i| factory.EnumAdapters1(i).ok()) {
            let gpu = adapter.GetDesc1()?;
            for output in (0..).map_while(|i| adapter.EnumOutputs(i).ok()) {
                let desc = output.GetDesc()?;
                let device = PCWSTR(desc.DeviceName.as_ptr());
                let mut mode =
                    DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
                let _ = EnumDisplaySettingsW(device, ENUM_CURRENT_SETTINGS, &mut mode);
                let mut model = DISPLAY_DEVICEW {
                    cb: size_of::<DISPLAY_DEVICEW>() as u32,
                    ..Default::default()
                };
                let _ = EnumDisplayDevicesW(device, 0, &mut model, 0);
                let area = desc.DesktopCoordinates;
                found.push(Found {
                    monitor: Monitor {
                        id: text(&desc.DeviceName),
                        name: text(&model.DeviceString),
                        width: (area.right - area.left) as u32,
                        height: (area.bottom - area.top) as u32,
                        refresh: mode.dmDisplayFrequency,
                        primary: area.left == 0 && area.top == 0,
                        gpu: text(&gpu.Description),
                        vendor: gpu.VendorId,
                        device: gpu.DeviceId,
                    },
                    adapter: adapter.clone(),
                    output,
                    luid: gpu.AdapterLuid,
                });
            }
        }
        Ok(found)
    }
}

pub fn monitors() -> Result<Vec<Monitor>, Error> {
    Ok(find()?.into_iter().map(|f| f.monitor).collect())
}

/// A monitor and a device on the GPU that drives it. Capturing and encoding
/// on the same GPU avoids copies over PCI Express.
pub struct Target {
    pub monitor: Monitor,
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    output: IDXGIOutput,
    luid: LUID,
}

/// The monitor called `id`, or the primary one if it is missing.
fn choose(id: &str) -> Result<Found, Error> {
    let mut found = find()?;
    let index = found
        .iter()
        .position(|f| f.monitor.id == id)
        .or_else(|| found.iter().position(|f| f.monitor.primary))
        .unwrap_or(0);
    if found.is_empty() { Err(Error::NoMonitor) } else { Ok(found.swap_remove(index)) }
}

impl Target {
    /// The monitor that [`Target::open`] would open right now.
    pub fn choose(id: &str) -> Result<Monitor, Error> {
        choose(id).map(|f| f.monitor)
    }

    /// Whether this is the monitor that `id` asks for and not a substitute. An
    /// empty `id` asks for the primary monitor.
    pub fn is(&self, id: &str) -> bool {
        if id.is_empty() { self.monitor.primary } else { self.monitor.id == id }
    }

    /// Opens the monitor called `id`, or the primary one if it is missing.
    pub fn open(id: &str) -> Result<Self, Error> {
        let Found { monitor, adapter, output, luid } = choose(id)?;
        let (mut device, mut context) = (None, None);
        // SAFETY: the out pointers live until the call returns.
        unsafe {
            D3D11CreateDevice(
                &adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_VIDEO_SUPPORT
                    | D3D11_CREATE_DEVICE_BGRA_SUPPORT
                    // The driver's helper threads help with thousands of draw
                    // calls. For one blit per frame they only add wake-ups.
                    | D3D11_CREATE_DEVICE_PREVENT_INTERNAL_THREADING_OPTIMIZATIONS,
                Some(&[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
        }
        let (Some(device), Some(context)) = (device, context) else {
            return Err(Error::NoMonitor);
        };
        Ok(Self { monitor, device, context, output, luid })
    }

    /// Version of the graphics driver, as Windows shows it.
    pub fn driver(&self) -> Option<String> {
        // SAFETY: plain queries.
        let version = unsafe {
            let adapter = self.device.cast::<IDXGIDevice>().ok()?.GetAdapter().ok()?;
            adapter.CheckInterfaceSupport(&IDXGIDevice::IID).ok()?
        };
        let [a, b, c, d] = [48, 32, 16, 0].map(|shift| (version >> shift) as u16);
        Some(format!("{a}.{b}.{c}.{d}"))
    }

    /// Whether Windows shows the desktop the way the panel scans it.
    pub fn is_upright(&self) -> bool {
        // SAFETY: a plain query.
        let turned = unsafe { self.output.GetDesc() }.map(|desc| desc.Rotation);
        matches!(turned, Ok(DXGI_MODE_ROTATION_IDENTITY | DXGI_MODE_ROTATION_UNSPECIFIED))
    }

    /// Whether the GPU was reset or removed since [`Target::open`].
    pub fn is_lost(&self) -> bool {
        // SAFETY: a plain query.
        unsafe { self.device.GetDeviceRemovedReason() }.is_err()
    }

    /// Looks the monitor up again after a mode change, keeping the device. The
    /// encoder can then continue without a gap in the replay.
    pub fn refresh(&mut self) -> Result<(), Error> {
        let same = |f: &Found| {
            f.luid.LowPart == self.luid.LowPart
                && f.luid.HighPart == self.luid.HighPart
                && f.monitor.id == self.monitor.id
        };
        let found = find()?.into_iter().find(same).ok_or(Error::DeviceLost)?;
        (self.monitor, self.output) = (found.monitor, found.output);
        Ok(())
    }
}
