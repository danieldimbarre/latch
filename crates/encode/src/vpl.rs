//! Intel encoder on top of the VPL runtime.
//!
//! What was measured on an Arc B580 (driver 32.0.101.9175) and led to the
//! settings below:
//!
//! * Constant quantiser and ICQ reach the same quality per bit. The driver
//!   already raises the quantiser along the B pyramid; adding offsets on top
//!   lowers quality.
//! * Three B-frames beat zero and match seven. Target usage 4 matches 1.
//! * Intra block copy costs nothing on game footage and saves a third of the
//!   bits on scrolling text. Palette mode costs up to 2 % on games.
//! * AV1 QVBR, look-ahead, skip frames, regions of interest and dirty
//!   rectangles are rejected or ignored by the driver.
//! * The D3D12 encoder produces the same picture for five times the CPU time.

use std::{collections::VecDeque, ffi::c_void, ptr};

use latch_core::media::{TICKS_PER_SECOND, VideoCodec, VideoFormat};
use latch_mux::bitstream;
use windows::{
    Win32::{
        Foundation::ERROR_SUCCESS,
        Graphics::{
            Direct3D11::{
                D3D11_BIND_RENDER_TARGET, D3D11_BIND_VIDEO_ENCODER, D3D11_TEXTURE2D_DESC,
                D3D11_USAGE_DEFAULT, ID3D11Device, ID3D11Multithread, ID3D11Texture2D,
            },
            Dxgi::Common::{DXGI_FORMAT_NV12, DXGI_FORMAT_P010, DXGI_SAMPLE_DESC},
        },
        System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW},
    },
    core::{HSTRING, Interface, w},
};

use crate::{Encoded, Encoder, Error, Settings, Sink, vpl_sys::*};

/// Frames in flight. One frame lets a busy GPU stall the capture loop for up to
/// 25 ms. Two are as smooth as four, with and without a game that uses the whole
/// GPU, and take 67 MB less memory.
const ASYNC_DEPTH: u16 = 2;
const GOP_SECONDS: u32 = 2;
/// How many places a frame can move between decoding and showing. The middle of
/// three B-frames is decoded first and the others refer to it.
const REORDER: i64 = 2;
/// VPL counts time in 90 kHz units.
const TICKS_PER_STAMP: i64 = TICKS_PER_SECOND / 90_000;

pub struct VplEncoder {
    runtime: Runtime,
    session: Session,
    /// Boxed because the allocator callback holds the address of the vector.
    #[expect(clippy::box_collection)]
    textures: Box<Vec<ID3D11Texture2D>>,
    /// Must outlive the session, which keeps a pointer to it.
    _allocator: Box<FrameAllocator>,
    /// Boxed because the runtime keeps pointers while a frame is in flight.
    #[expect(clippy::vec_box)]
    frames: Vec<Box<FrameSurface1>>,
    info: FrameInfo,
    running: VecDeque<Box<Task>>,
    /// Boxed for the same reason as `frames`.
    #[expect(clippy::vec_box)]
    idle: Vec<Box<Task>>,
    last: Option<usize>,
    /// Decode times of the packets to come, unused for AV1. The runtime derives
    /// them from the frame rate, which is wrong when frames are skipped.
    decode_times: VecDeque<i64>,
    /// Nominal duration of a frame in session ticks.
    frame_ticks: i64,
    /// Asks for a key frame. Boxed for the same reason as `frames`.
    key: Box<EncodeCtrl>,
    /// Time of the last key frame that was asked for.
    key_at: Option<i64>,
    codec: VideoCodec,
    ten_bit: bool,
    size: (u32, u32),
    format: Option<VideoFormat>,
    scratch: Vec<u8>,
    summary: String,
}

/// An output buffer and the operation that fills it.
struct Task {
    stream: Bitstream,
    data: Vec<u8>,
    sync: SyncPoint,
}

// The runtime allocates nothing itself: all input lives in our textures, and
// the hardware encoder manages its own reference pictures.
unsafe extern "C" fn alloc(
    _: *mut c_void,
    _: *mut FrameAllocRequest,
    _: *mut FrameAllocResponse,
) -> i32 {
    ERR_UNSUPPORTED
}

unsafe extern "C" fn no_lock(_: *mut c_void, _: *mut c_void, _: *mut FrameData) -> i32 {
    ERR_UNSUPPORTED
}

unsafe extern "C" fn free(_: *mut c_void, _: *mut FrameAllocResponse) -> i32 {
    0
}

/// Translates a memory id, the texture index plus one, into a texture.
unsafe extern "C" fn get_handle(this: *mut c_void, id: *mut c_void, out: *mut *mut c_void) -> i32 {
    let textures = &*(this as *const Vec<ID3D11Texture2D>);
    let Some(texture) = (id as usize).checked_sub(1).and_then(|i| textures.get(i)) else {
        return -6;
    };
    *(out as *mut HandlePair) = HandlePair { first: texture.as_raw(), second: ptr::null_mut() };
    0
}

/// The driver publishes the folder of its runtime under the display class key.
fn runtime_path() -> Result<String, Error> {
    const CLASS: &str =
        r"SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}";
    for index in 0..32 {
        let key = HSTRING::from(format!(r"{CLASS}\{index:04}"));
        let mut text = [0u16; 512];
        let mut size = size_of_val(&text) as u32;
        // SAFETY: the buffer and its size match.
        let status = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                &key,
                w!("DriverStorePathForVPL"),
                RRF_RT_REG_SZ,
                None,
                Some(text.as_mut_ptr().cast()),
                Some(&mut size),
            )
        };
        if status == ERROR_SUCCESS {
            let folder = String::from_utf16_lossy(&text[..(size as usize / 2).saturating_sub(1)]);
            return Ok(format!(r"{folder}\libmfx64-gen.dll"));
        }
    }
    Err(Error::RuntimeMissing("no display adapter registers DriverStorePathForVPL".into()))
}

fn check(call: &'static str, status: i32) -> Result<(), Error> {
    match status {
        // Positive values are warnings, such as "parameters were adjusted".
        0.. => Ok(()),
        ERR_DEVICE_LOST | ERR_DEVICE_FAILED | ERR_GPU_HANG => Err(Error::DeviceLost),
        status => Err(Error::Rejected { call, status }),
    }
}

fn ext<T>(id: &[u8; 4]) -> ExtBuffer {
    ExtBuffer { BufferId: fourcc(id), BufferSz: size_of::<T>() as u32 }
}

/// Optional tools, dropped one after the other until the driver agrees. This
/// keeps older Intel GPUs working without a table of what each one supports.
#[derive(Clone, Copy)]
struct Tools {
    block_copy: bool,
    scenario: bool,
    b_frames: u16,
}

const LADDER: [Tools; 4] = [
    Tools { block_copy: true, scenario: true, b_frames: 3 },
    Tools { block_copy: false, scenario: true, b_frames: 3 },
    Tools { block_copy: false, scenario: false, b_frames: 3 },
    Tools { block_copy: false, scenario: false, b_frames: 0 },
];

impl VplEncoder {
    pub fn new(device: &ID3D11Device, settings: &Settings) -> Result<Self, Error> {
        // SAFETY: every pointer handed to the runtime is either copied during
        // the call or owned by the returned value.
        unsafe {
            let runtime = Runtime::load(&runtime_path()?).map_err(Error::RuntimeMissing)?;
            let mut session = ptr::null_mut();
            let init =
                InitializationParam { AccelerationMode: ACCEL_MODE_D3D11, ..Default::default() };
            check("MFXInitialize", (runtime.MFXInitialize)(init, &mut session))?;
            let textures = Box::new(Vec::new());
            let allocator = Box::new(FrameAllocator {
                reserved: [0; 4],
                pthis: ptr::from_ref(&*textures) as *mut c_void,
                Alloc: alloc,
                Lock: no_lock,
                Unlock: no_lock,
                GetHDL: get_handle,
                Free: free,
            });
            // From here on `Drop` closes the session, also on errors.
            let mut this = Self {
                runtime,
                session,
                textures,
                _allocator: allocator,
                frames: Vec::new(),
                info: FrameInfo::default(),
                running: VecDeque::new(),
                idle: Vec::new(),
                last: None,
                decode_times: VecDeque::new(),
                frame_ticks: TICKS_PER_SECOND / settings.fps as i64,
                key: Box::new(EncodeCtrl { FrameType: FRAMETYPE_KEY, ..Default::default() }),
                key_at: None,
                codec: settings.codec,
                ten_bit: settings.ten_bit,
                size: (settings.width, settings.height),
                format: None,
                scratch: Vec::new(),
                summary: String::new(),
            };
            this.init(device, settings)?;
            Ok(this)
        }
    }

    unsafe fn init(&mut self, device: &ID3D11Device, settings: &Settings) -> Result<(), Error> {
        let rt = self.runtime;
        // The runtime uses the device from its own threads and refuses it
        // without this protection.
        let shared: ID3D11Multithread = device.cast()?;
        let _ = shared.SetMultithreadProtected(true);
        check(
            "SetHandle",
            (rt.MFXVideoCORE_SetHandle)(self.session, HANDLE_D3D11_DEVICE, device.as_raw()),
        )?;
        check(
            "SetFrameAllocator",
            (rt.MFXVideoCORE_SetFrameAllocator)(self.session, &mut *self._allocator),
        )?;
        let mut result = Err(Error::Rejected { call: "Query", status: ERR_UNSUPPORTED });
        for tools in LADDER {
            if tools.block_copy && settings.codec != VideoCodec::Av1 {
                continue;
            }
            result = self.configure(settings, tools);
            if !matches!(result, Err(Error::Rejected { .. })) {
                break;
            }
        }
        result?;
        // Reordering holds a mini GOP, the queue holds `ASYNC_DEPTH`, one is
        // being filled and one is kept for repeats.
        let count = 4 + ASYNC_DEPTH as usize + 3;
        for _ in 0..count {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: settings.width,
                Height: settings.height,
                MipLevels: 1,
                ArraySize: 1,
                Format: if settings.ten_bit { DXGI_FORMAT_P010 } else { DXGI_FORMAT_NV12 },
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_VIDEO_ENCODER.0) as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            let mut texture = None;
            device.CreateTexture2D(&desc, None, Some(&mut texture))?;
            self.textures.extend(texture);
        }
        Ok(())
    }

    unsafe fn configure(&mut self, settings: &Settings, tools: Tools) -> Result<(), Error> {
        let (codec_id, profile) = match (settings.codec, settings.ten_bit) {
            (VideoCodec::Av1, _) => (b"AV1 ", 1),
            (VideoCodec::Hevc, false) => (b"HEVC", 1),
            (VideoCodec::Hevc, true) => (b"HEVC", 2),
            (VideoCodec::H264, _) => (b"AVC ", 100),
        };
        let depth = if settings.ten_bit { 10 } else { 8 };
        let mut param = VideoParam {
            AsyncDepth: ASYNC_DEPTH,
            IOPattern: IOPATTERN_IN_VIDEO_MEMORY,
            ..Default::default()
        };
        param.mfx = InfoMFX {
            CodecId: fourcc(codec_id),
            CodecProfile: profile,
            TargetUsage: 4,
            GopPicSize: (settings.fps * GOP_SECONDS) as u16,
            GopRefDist: tools.b_frames + 1,
            // Every key frame must be a point where a clip can start.
            IdrInterval: (settings.codec == VideoCodec::Hevc) as u16,
            RateControlMethod: RATECONTROL_CQP,
            QPI: settings.quantiser,
            QPP: settings.quantiser,
            QPB: settings.quantiser,
            FrameInfo: FrameInfo {
                FourCC: fourcc(if settings.ten_bit { b"P010" } else { b"NV12" }),
                BitDepthLuma: depth,
                BitDepthChroma: depth,
                Shift: settings.ten_bit as u16,
                Width: settings.width.next_multiple_of(16) as u16,
                Height: settings.height.next_multiple_of(8) as u16,
                CropW: settings.width as u16,
                CropH: settings.height as u16,
                FrameRateExtN: settings.fps,
                FrameRateExtD: 1,
                AspectRatioW: 1,
                AspectRatioH: 1,
                PicStruct: 1,
                ChromaFormat: 1,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut option2 = CodingOption2 {
            Header: ext::<CodingOption2>(b"CDO2"),
            BRefType: if tools.b_frames > 0 { B_REF_PYRAMID } else { 0 },
            ..Default::default()
        };
        let mut option3 = CodingOption3 {
            Header: ext::<CodingOption3>(b"CDO3"),
            ScenarioInfo: if tools.scenario { SCENARIO_GAME_STREAMING } else { 0 },
            ..Default::default()
        };
        let mut signal = VideoSignalInfo {
            Header: ext::<VideoSignalInfo>(b"VSIN"),
            VideoFormat: 5,
            VideoFullRange: 0,
            ColourDescriptionPresent: 1,
            ColourPrimaries: 1,
            TransferCharacteristics: 1,
            MatrixCoefficients: 1,
        };
        // Left at zero this would put IVF headers in front of every frame.
        let mut av1 = Av1BitstreamParam {
            Header: ext::<Av1BitstreamParam>(b"A1BS"),
            WriteIVFHeaders: OFF,
            ..Default::default()
        };
        let mut screen = Av1ScreenContentTools {
            Header: ext::<Av1ScreenContentTools>(b"1SCC"),
            Palette: OFF,
            IntraBlockCopy: ON,
            ..Default::default()
        };
        let mut list: Vec<*mut ExtBuffer> = vec![
            ptr::from_mut(&mut option2).cast(),
            ptr::from_mut(&mut option3).cast(),
            ptr::from_mut(&mut signal).cast(),
        ];
        if settings.codec == VideoCodec::Av1 {
            list.push(ptr::from_mut(&mut av1).cast());
            if tools.block_copy {
                list.push(ptr::from_mut(&mut screen).cast());
            }
        }
        param.ExtParam = list.as_mut_ptr();
        param.NumExtParam = list.len() as u16;

        let (rt, p) = (self.runtime, &raw mut param);
        check("Query", (rt.MFXVideoENCODE_Query)(self.session, p, p))?;
        check("Init", (rt.MFXVideoENCODE_Init)(self.session, p))?;
        check("GetVideoParam", (rt.MFXVideoENCODE_GetVideoParam)(self.session, p))?;

        let mfx = &param.mfx;
        self.info = mfx.FrameInfo;
        let capacity = mfx.BufferSizeInKB as usize * 1000 * mfx.BRCParamMultiplier.max(1) as usize;
        self.idle = (0..=param.AsyncDepth.max(1))
            .map(|_| {
                // Zeroed memory is only committed page by page, so the worst
                // case size does not cost real memory.
                let mut data = vec![0; capacity];
                let stream = Bitstream {
                    Data: data.as_mut_ptr(),
                    MaxLength: capacity as u32,
                    ..Default::default()
                };
                Box::new(Task { stream, data, sync: ptr::null_mut() })
            })
            .collect();
        self.summary = format!(
            "Intel VPL, {:?}{} {}x{} at {} fps, quantiser {}, {} B-frames{}{}",
            settings.codec,
            if settings.ten_bit { " 10 bit" } else { "" },
            settings.width,
            settings.height,
            settings.fps,
            mfx.QPP,
            mfx.GopRefDist.saturating_sub(1),
            if mfx.LowPower == ON { ", fixed function" } else { "" },
            if tools.block_copy { ", intra block copy" } else { "" },
        );
        Ok(())
    }

    /// Waits for the oldest operation and passes its output on.
    unsafe fn collect(&mut self, sink: Sink<'_>) -> Result<(), Error> {
        let Some(mut task) = self.running.pop_front() else { return Ok(()) };
        let sync = self.runtime.MFXVideoCORE_SyncOperation;
        let status = sync(self.session, task.sync, 5_000);
        let stream = &mut task.stream;
        let range = stream.DataOffset as usize..(stream.DataOffset + stream.DataLength) as usize;
        (stream.DataOffset, stream.DataLength) = (0, 0);
        if status != 0 {
            // A timeout of five seconds means that the GPU hangs.
            self.idle.push(task);
            return Err(if status > 0 {
                Error::DeviceLost
            } else {
                check("SyncOperation", status).unwrap_err()
            });
        }
        let key = task.stream.FrameType & FRAMETYPE_IDR != 0;
        let pts = task.stream.TimeStamp as i64 * TICKS_PER_STAMP;
        let dts = match self.codec {
            // AV1 hides reordering inside temporal units.
            VideoCodec::Av1 => pts,
            _ => self.decode_times.pop_front().unwrap_or(pts),
        };
        let unit = &task.data[range];
        if key && self.format.is_none() {
            let headers = match self.codec {
                VideoCodec::Av1 => bitstream::av1_sequence_header(unit).unwrap_or(&[]).to_vec(),
                codec => bitstream::parameter_sets(codec, unit),
            };
            self.format = Some(VideoFormat {
                codec: self.codec,
                width: self.size.0,
                height: self.size.1,
                ten_bit: self.ten_bit,
                headers,
            });
        }
        let data = match self.codec {
            VideoCodec::Av1 => bitstream::av1_sample(unit),
            codec => {
                bitstream::annex_b_sample(codec, unit, &mut self.scratch);
                &self.scratch
            }
        };
        sink(Encoded { key, dts, composition_offset: (pts - dts) as i32, data });
        self.idle.push(task);
        Ok(())
    }

    /// Submits one frame, or asks for delayed ones with `None`. Returns false
    /// when there is nothing left to drain.
    unsafe fn submit(
        &mut self,
        frame: Option<usize>,
        pts: i64,
        sink: Sink<'_>,
    ) -> Result<bool, Error> {
        let surface = match frame {
            None => ptr::null_mut(),
            Some(texture) => {
                let index = match self.frames.iter().position(|f| !locked(f)) {
                    Some(index) => index,
                    None => {
                        let frame = FrameSurface1 { Info: self.info, ..Default::default() };
                        self.frames.push(Box::new(frame));
                        self.frames.len() - 1
                    }
                };
                let surface = &mut *self.frames[index];
                surface.Data.MemId = ptr::without_provenance_mut(texture + 1);
                surface.Data.TimeStamp = (pts / TICKS_PER_STAMP) as u64;
                ptr::from_mut(surface)
            }
        };
        // The runtime counts frames, but a still desktop has only a few per
        // second. Clips can only start at a key frame, so time decides.
        let interval = GOP_SECONDS as i64 * TICKS_PER_SECOND;
        let due = frame.is_some() && self.key_at.is_none_or(|at| pts - at >= interval);
        let control: *mut EncodeCtrl = if due {
            self.key_at = Some(pts);
            &mut *self.key
        } else {
            ptr::null_mut()
        };
        loop {
            if self.idle.is_empty() || self.running.len() >= ASYNC_DEPTH as usize {
                self.collect(sink)?;
            }
            let mut task = self.idle.pop().expect("collect returned a task");
            let status = (self.runtime.MFXVideoENCODE_EncodeFrameAsync)(
                self.session,
                control.cast(),
                surface,
                &mut task.stream,
                &mut task.sync,
            );
            match status {
                WRN_DEVICE_BUSY => {
                    self.idle.push(task);
                    if self.running.is_empty() {
                        std::thread::sleep(std::time::Duration::from_millis(1));
                    } else {
                        self.collect(sink)?;
                    }
                }
                ERR_MORE_DATA => {
                    // The frame was taken but no output is due yet.
                    self.idle.push(task);
                    return Ok(false);
                }
                0.. if !task.sync.is_null() => {
                    self.running.push_back(task);
                    return Ok(true);
                }
                0.. => {
                    self.idle.push(task);
                    return Ok(true);
                }
                status => {
                    self.idle.push(task);
                    return check("EncodeFrameAsync", status).map(|_| false);
                }
            }
        }
    }
}

/// The runtime changes this counter from its own threads.
fn locked(frame: &FrameSurface1) -> bool {
    // SAFETY: a valid, aligned field that is only read as a whole.
    unsafe { ptr::read_volatile(&frame.Data.Locked) != 0 }
}

impl Encoder for VplEncoder {
    fn surfaces(&self) -> &[ID3D11Texture2D] {
        &self.textures
    }

    fn free_surface(&self) -> Option<usize> {
        (0..self.textures.len()).find(|i| {
            Some(*i) != self.last
                && !self.frames.iter().any(|f| f.Data.MemId.addr() == i + 1 && locked(f))
        })
    }

    fn encode(&mut self, surface: usize, pts: i64, sink: Sink<'_>) -> Result<(), Error> {
        if self.codec != VideoCodec::Av1 {
            // A packet is decoded when the frame `REORDER` places before it is
            // shown, so that every picture is ready in time.
            if self.last.is_none() {
                self.decode_times.extend((1..=REORDER).rev().map(|n| pts - n * self.frame_ticks));
            }
            self.decode_times.push_back(pts);
        }
        self.last = Some(surface);
        // SAFETY: `submit` keeps everything alive that the runtime refers to.
        unsafe { self.submit(Some(surface), pts, sink).map(|_| ()) }
    }

    fn flush(&mut self, sink: Sink<'_>) -> Result<(), Error> {
        // SAFETY: as in `encode`.
        unsafe {
            while self.submit(None, 0, sink)? {}
            while !self.running.is_empty() {
                self.collect(sink)?;
            }
        }
        Ok(())
    }

    fn format(&self) -> Option<&VideoFormat> {
        self.format.as_ref()
    }

    fn describe(&self) -> String {
        self.summary.clone()
    }
}

impl Drop for VplEncoder {
    fn drop(&mut self) {
        // SAFETY: closing waits for running operations, so the buffers and
        // textures can be released afterwards.
        unsafe {
            (self.runtime.MFXVideoENCODE_Close)(self.session);
            (self.runtime.MFXClose)(self.session);
        }
    }
}
