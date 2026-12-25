//! HEVC on Intel GPUs without oneVPL.
//!
//! oneVPL hands each frame to threads of its own, which then make two calls to
//! the video driver. Here the thread that has the frame makes the same calls.
//! That takes half the processor time. And a picture can be read where it is, so
//! that of a game needs no copy.
//!
//! Intel does not document these calls, and a new driver may change them. So
//! [`tested`] names the GPUs that they were tried on, and [`Session::new`]
//! compares the structures with those that the driver expects. Whoever uses this
//! has to check the pictures too, once for every version of the driver.

mod bits;
mod driver;
mod headers;
mod order;

use std::{collections::VecDeque, ffi::c_void, fmt};

use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0},
        Graphics::{Direct3D11::*, Dxgi::Common::*},
        System::Threading::{CreateEventW, WaitForSingleObject},
    },
    core::Interface,
};

use driver::Driver;
use headers::Stream;
use order::{Order, TEXTURES};

/// Changes with everything that changes the calls or the stream.
pub const REVISION: u32 = 1;

/// A frame that takes longer will never be finished.
const PATIENCE_MS: u32 = 5000;
/// Time between two looks whether the GPU is still there.
const LOOK_MS: u32 = 250;
/// The driver keeps the sizes of finished frames until somebody asks for them.
/// That happens after this many frames.
const SIZES: usize = 256;

/// Whether the calls were tried on this GPU. Only the Arc B series was.
pub fn tested(device_id: u32) -> bool {
    device_id >> 8 == 0xe2
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// Ten bits for each value instead of eight.
    pub ten_bit: bool,
    /// The colour of every pixel instead of every fourth.
    pub full_colour: bool,
    /// Quantiser of the key frames. The others are 1 to 5 above it.
    pub quantiser: u8,
    /// From 1, which looks for the best way to encode a block, to 7.
    pub speed: u8,
}

impl Config {
    /// What the pictures look like. The GPU converts BGRA itself, and with the
    /// colour of every pixel that loses nothing.
    pub fn input_format(&self) -> DXGI_FORMAT {
        match (self.full_colour, self.ten_bit) {
            (false, false) => DXGI_FORMAT_NV12,
            (false, true) => DXGI_FORMAT_P010,
            (true, false) => DXGI_FORMAT_B8G8R8A8_UNORM,
            (true, true) => DXGI_FORMAT_Y410,
        }
    }

    /// Format, size and flags of the textures for rebuilt pictures. These are
    /// the ones that oneVPL creates. Those with full colour hold three planes in
    /// a format of the same size.
    fn rebuilt(&self) -> (DXGI_FORMAT, u32, u32, i32) {
        let decoder = D3D11_BIND_DECODER.0;
        let (w, h) = self.coded();
        match (self.full_colour, self.ten_bit) {
            (false, false) => (DXGI_FORMAT_NV12, w, h, decoder | D3D11_BIND_VIDEO_ENCODER.0),
            (false, true) => (DXGI_FORMAT_P016, w, h, decoder),
            (true, false) => {
                let h = (h * 3 / 4).next_multiple_of(8);
                (DXGI_FORMAT_AYUV, w.next_multiple_of(128), h, decoder)
            }
            (true, true) => {
                let h = (h * 3 / 2).next_multiple_of(8);
                (DXGI_FORMAT_Y410, w.next_multiple_of(64), h, decoder)
            }
        }
    }

    /// The size of an output buffer, about the one that oneVPL takes. Noise in
    /// the best quality fills 60 % of it.
    fn output_bytes(&self) -> usize {
        let (w, h) = self.coded();
        let half_bytes = match (self.full_colour, self.ten_bit) {
            (false, false) => 4,
            (false, true) => 6,
            (true, false) => 7,
            (true, true) => 12,
        };
        (w as usize * h as usize * half_bytes / 2 + 4096).next_multiple_of(4096)
    }
}

#[derive(Debug)]
pub enum Error {
    /// The driver refused a call.
    Refused {
        call: &'static str,
        status: i32,
    },
    /// The driver, or the size and speed, are not what this library knows.
    Unknown(String),
    /// A frame did not come out, or came out empty.
    Failed(&'static str),
    /// The GPU was reset or removed.
    DeviceLost,
    Windows(windows::core::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused { call, status } => write!(f, "the driver refused {call}: {status:#x}"),
            Self::Unknown(what) => write!(f, "unknown driver: {what}"),
            Self::Failed(what) => write!(f, "{what}"),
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

struct Output {
    buffer: ID3D11Buffer,
    /// Set by the driver when the frame in this buffer is finished. A wait that
    /// succeeds resets it.
    done: HANDLE,
}

/// A stream that is being encoded. All calls have to come from one thread.
pub struct Session {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    driver: Driver,
    stream: Stream,
    order: Order,
    rebuilt: Vec<ID3D11Texture2D>,
    outputs: Vec<Output>,
    output_bytes: usize,
    /// Output buffers in use, the oldest frame first, and the others.
    running: VecDeque<usize>,
    free: Vec<usize>,
    /// Frames so far, which is also the number of the last one.
    count: u32,
    /// The sizes of those that were collected since the driver was asked last.
    sizes: Vec<u32>,
}

impl Session {
    /// Frames that can be on their way at once. A second one bridges the moments
    /// in which the GPU is busy.
    pub const RUNNING: usize = 2;

    pub fn new(device: &ID3D11Device, config: &Config) -> Result<Self, Error> {
        let stream = Stream::new(config)
            .ok_or_else(|| Error::Unknown("no level allows this size and speed".into()))?;
        // SAFETY: all descriptions outlive their calls.
        unsafe {
            let context = device.GetImmediateContext()?;
            let driver = Driver::new(device, &context, config)?;
            let (format, width, height, bind) = config.rebuilt();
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
            let mut rebuilt = Vec::new();
            for _ in 0..TEXTURES {
                let mut texture = None;
                device.CreateTexture2D(&desc, None, Some(&mut texture))?;
                rebuilt.extend(texture);
            }
            let mut this = Self {
                device: device.clone(),
                context,
                driver,
                stream,
                order: Order::default(),
                rebuilt,
                outputs: Vec::new(),
                output_bytes: config.output_bytes(),
                running: VecDeque::new(),
                free: (0..Self::RUNNING).collect(),
                count: 0,
                sizes: Vec::with_capacity(SIZES),
            };
            for _ in 0..Self::RUNNING {
                this.outputs.push(this.output()?);
            }
            Ok(this)
        }
    }

    unsafe fn output(&self) -> Result<Output, Error> {
        let desc = D3D11_BUFFER_DESC {
            ByteWidth: self.output_bytes as u32,
            Usage: D3D11_USAGE_STAGING,
            BindFlags: (D3D11_BIND_DECODER.0 | D3D11_BIND_VIDEO_ENCODER.0) as u32,
            CPUAccessFlags: (D3D11_CPU_ACCESS_READ.0 | D3D11_CPU_ACCESS_WRITE.0) as u32,
            ..Default::default()
        };
        let mut buffer = None;
        self.device.CreateBuffer(&desc, None, Some(&mut buffer))?;
        let buffer = buffer.unwrap();
        // The end of a frame is found by the zeros behind it, and nobody
        // promises that a new buffer holds zeros.
        self.map(&buffer, |all| all.fill(0))?;
        Ok(Output { buffer, done: CreateEventW(None, false, false, None)? })
    }

    unsafe fn map<T>(
        &self,
        buffer: &ID3D11Buffer,
        with: impl FnOnce(&mut [u8]) -> T,
    ) -> Result<T, Error> {
        let mut view = D3D11_MAPPED_SUBRESOURCE::default();
        self.context.Map(buffer, 0, D3D11_MAP_READ_WRITE, 0, Some(&mut view))?;
        let result = with(std::slice::from_raw_parts_mut(view.pData.cast(), self.output_bytes));
        self.context.Unmap(buffer, 0);
        Ok(result)
    }

    /// Starts the next frame. At most [`Session::RUNNING`] can wait to be
    /// collected. `picture` must not change until this one was.
    pub fn submit(&mut self, picture: &ID3D11Texture2D, key: bool) -> Result<(), Error> {
        let output = self.free.pop().expect("a frame has to be collected first");
        let place = self.order.next(key || self.count == 0);
        self.count = self.count.wrapping_add(1);
        let frame = self.stream.frame(&place, self.count);
        let Output { buffer, done } = &self.outputs[output];
        let mut resources = [std::ptr::null_mut::<c_void>(); 2 + TEXTURES];
        resources[0] = buffer.as_raw();
        resources[1] = picture.as_raw();
        for (at, texture) in resources[2..].iter_mut().zip(&self.rebuilt) {
            *at = texture.as_raw();
        }
        // SAFETY: the driver copies the parameters during the call and holds the
        // resources until the frame is finished. `drop` waits for the event.
        let started =
            unsafe { self.driver.encode(&self.stream, &frame, place.texture, &resources, *done) };
        match started {
            Ok(()) => self.running.push_back(output),
            // The buffer is as empty as before.
            Err(_) => self.free.push(output),
        }
        started.map_err(|e| self.reason(e))
    }

    /// Passes the oldest frame on if it is finished, or waits for it. Returns
    /// whether there was one.
    pub fn collect(&mut self, wait: bool, take: impl FnOnce(&[u8])) -> Result<bool, Error> {
        let Some(&output) = self.running.front() else { return Ok(false) };
        let (done, time) = (self.outputs[output].done, if wait { LOOK_MS } else { 0 });
        let mut looks = PATIENCE_MS / LOOK_MS;
        // SAFETY: the event lives as long as the output.
        while unsafe { WaitForSingleObject(done, time) } != WAIT_OBJECT_0 {
            if !wait {
                return Ok(false);
            }
            looks -= 1;
            // After a reset of the GPU nobody finishes the frame.
            let error = self.reason(Error::Failed("the GPU does not finish a frame"));
            if looks == 0 || matches!(error, Error::DeviceLost) {
                self.running.clear();
                return Err(error);
            }
        }
        // SAFETY: the GPU does not use the buffer any more.
        let taken = unsafe {
            self.map(&self.outputs[output].buffer, |all| {
                let end = end_of(all);
                if end > 0 {
                    take(&all[..end]);
                    all[..end].fill(0);
                }
                end
            })
        };
        self.running.pop_front();
        self.free.push(output);
        let size = taken.map_err(|e| self.reason(e))?;
        if size == 0 {
            return Err(self.reason(Error::Failed("the GPU returned an empty frame")));
        }
        self.sizes.push(size as u32);
        if self.sizes.len() == SIZES {
            self.compare_sizes()?;
        }
        Ok(true)
    }

    /// Compares the sizes of the last frames too. This ends a stream after all of
    /// them were collected.
    pub fn finish(&mut self) -> Result<(), Error> {
        if self.sizes.is_empty() { Ok(()) } else { self.compare_sizes() }
    }

    /// Asks the driver for the sizes of the finished frames and compares them
    /// with those that were found.
    fn compare_sizes(&mut self) -> Result<(), Error> {
        // SAFETY: a question that does not change the stream.
        let told = unsafe { self.driver.finished(SIZES + Self::RUNNING) };
        let told = told.map_err(|e| self.reason(e))?;
        let first = self.count + 1 - (self.running.len() + self.sizes.len()) as u32;
        let mut same = 0;
        for (number, size) in told {
            // One of them may still wait to be collected.
            match self.sizes.get(number.wrapping_sub(first) as usize) {
                Some(found) if *found != size => {
                    let detail = format!("frame {number} has {found} bytes and not {size}");
                    return Err(Error::Unknown(detail));
                }
                Some(_) => same += 1,
                None => {}
            }
        }
        // One may have been told the last time, before it was collected.
        if same + 1 < self.sizes.len() {
            let detail = format!("it told the sizes of {same} of {} frames", self.sizes.len());
            return Err(Error::Unknown(detail));
        }
        self.sizes.clear();
        Ok(())
    }

    /// Whether an error only means that the GPU is gone.
    fn reason(&self, error: Error) -> Error {
        // SAFETY: a plain query.
        match unsafe { self.device.GetDeviceRemovedReason() } {
            Ok(()) => error,
            Err(_) => Error::DeviceLost,
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // The driver still sets the events of running frames.
        while !self.running.is_empty() {
            let _ = self.collect(true, |_| ());
        }
        for output in &self.outputs {
            // SAFETY: nobody uses it any more, unless the GPU hangs.
            let _ = unsafe { CloseHandle(output.done) };
        }
    }
}

/// Where the data end in a buffer that held only zeros before. Frames never have
/// 16 zeros in a row and never end with one, see docs/proofs/Scan.lean.
fn end_of(buffer: &[u8]) -> usize {
    let blocks = buffer.as_chunks::<16>().0;
    let empty = blocks.iter().position(|block| u128::from_ne_bytes(*block) == 0);
    let mut end = empty.unwrap_or(blocks.len()) * 16;
    while end > 0 && buffer[end - 1] == 0 {
        end -= 1;
    }
    end
}

/// What the proven models come to, see docs/proofs/Expected.lean. Every line is
/// one case, and the first word tells its kind.
#[cfg(test)]
fn expected(kind: &str) -> impl Iterator<Item = &'static str> {
    let lines = include_str!("../../../docs/proofs/expected.txt").lines();
    lines.filter_map(move |line| line.strip_prefix(kind)?.strip_prefix(' '))
}

#[cfg(test)]
fn bytes(hex: &str) -> Vec<u8> {
    let pairs = hex.as_bytes().as_chunks::<2>().0;
    pairs.iter().map(|p| u8::from_str_radix(str::from_utf8(p).unwrap(), 16).unwrap()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::{
        Foundation::HMODULE,
        Graphics::{Direct3D::*, Dxgi::*},
    };

    fn device() -> ID3D11Device {
        let mut device = None;
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1().unwrap();
            let adapter = factory.EnumAdapters1(0).unwrap();
            assert!(tested(adapter.GetDesc1().unwrap().DeviceId));
            D3D11CreateDevice(
                &adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                None,
            )
            .unwrap();
        }
        device.unwrap()
    }

    /// A grey picture in which some pixels have a random colour: none of them
    /// for 0 and all for 256.
    fn noise(device: &ID3D11Device, config: &Config, amount: u32) -> ID3D11Texture2D {
        let mut state = 1u32;
        let content: Vec<_> = (0..config.width * config.height)
            .map(|_| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                if state >> 24 < amount { state >> 8 | 0xff00_0000 } else { 0xff20_2020 }
            })
            .collect();
        let desc = D3D11_TEXTURE2D_DESC {
            Width: config.width,
            Height: config.height,
            MipLevels: 1,
            ArraySize: 1,
            Format: config.input_format(),
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            ..Default::default()
        };
        let content = D3D11_SUBRESOURCE_DATA {
            pSysMem: content.as_ptr().cast(),
            SysMemPitch: config.width * 4,
            SysMemSlicePitch: 0,
        };
        let mut texture = None;
        unsafe { device.CreateTexture2D(&desc, Some(&content), Some(&mut texture)).unwrap() };
        texture.unwrap()
    }

    /// Frames from a few bytes to very large ones, with key frames at odd places.
    #[test]
    #[ignore = "needs an Intel Arc of the B series"]
    fn the_driver_agrees_with_every_size() {
        const FRAMES: usize = 500;
        let config = Config {
            width: 640,
            height: 360,
            fps: 60,
            ten_bit: false,
            full_colour: true,
            quantiser: 18,
            speed: 4,
        };
        let device = device();
        let pictures = [0, 1, 60, 0, 256].map(|amount| noise(&device, &config, amount));
        let mut session = Session::new(&device, &config).unwrap();
        let (mut least, mut most) = (usize::MAX, 0);
        let mut take = |unit: &[u8]| (least, most) = (least.min(unit.len()), most.max(unit.len()));
        for n in 0..FRAMES {
            // This compares the first ones on the way.
            if session.running.len() == Session::RUNNING {
                session.collect(true, &mut take).unwrap();
            }
            let key = matches!(n, 77 | 78 | 300);
            session.submit(&pictures[n / 5 % pictures.len()], key).unwrap();
        }
        while session.collect(true, &mut take).unwrap() {}
        assert_eq!(session.sizes.len(), FRAMES - SIZES);
        session.finish().unwrap();
        println!("the sizes agree, from {least} to {most} bytes");
        assert!(least < 200 && most > 100_000);
        // Nothing is left to be told, so frames that nobody collected are missed.
        session.sizes = vec![1; 3];
        assert!(matches!(session.finish(), Err(Error::Unknown(_))));
    }

    #[test]
    fn the_end_of_a_frame_is_where_the_zeros_begin() {
        for len in 0..200 {
            let mut buffer = vec![0; 256];
            // Up to three zeros in a row, as in front of a start code.
            for (i, byte) in buffer[..len].iter_mut().enumerate() {
                *byte = if i % 5 < 3 && i + 1 < len { 0 } else { 7 };
            }
            assert_eq!(end_of(&buffer), len);
        }
        assert_eq!(end_of(&[1; 64]), 64);
    }

    #[test]
    fn ends_are_those_of_the_proof() {
        let mut cases = 0;
        for line in expected("end") {
            let (end, buffer) = line.split_once(' ').unwrap();
            assert_eq!(end_of(&bytes(buffer)).to_string(), end, "{buffer}");
            cases += 1;
        }
        assert_eq!(cases, 40);
    }

    #[test]
    fn rebuilt_pictures_get_the_textures_of_onevpl() {
        let size = |width, height, ten_bit, full_colour| {
            let (fps, quantiser, speed) = (60, 21, 4);
            let config = Config { width, height, fps, ten_bit, full_colour, quantiser, speed };
            let (_, w, h, _) = config.rebuilt();
            (w, h)
        };
        assert_eq!(size(1280, 720, false, true), (1280, 544));
        assert_eq!(size(1920, 1080, false, true), (1920, 816));
        assert_eq!(size(1100, 1080, false, true), (1152, 816));
        assert_eq!(size(2560, 1440, false, true), (2560, 1080));
        assert_eq!(size(3840, 2160, false, true), (3840, 1624));
        assert_eq!(size(1920, 1080, true, true), (1920, 1624));
        assert_eq!(size(1920, 1080, false, false), (1920, 1080));
    }
}
