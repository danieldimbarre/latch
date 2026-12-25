//! NVIDIA encoder on top of NVENC.
//!
//! Written for the RTX 4060 Ti, whose eighth generation encoder has AV1. Older
//! cards work the same way with HEVC and H.264.
//!
//! * Everything here runs on the fixed function encoder. Two-pass rate control,
//!   look-ahead, adaptive quantisation, weighted prediction and RGB input would
//!   take shader time from the game, so they stay off.
//! * Constant quantiser, like on Intel. NVENC does not raise it for B-frames by
//!   itself, so that is done here.
//! * The driver wakes nobody: each output has an event, which is polled when
//!   the next frame arrives and only waited for when the encoder falls behind.

use std::{
    collections::VecDeque,
    ffi::{CStr, c_void},
    ptr, slice,
    time::{Duration, Instant},
};

use latch_core::media::{TICKS_PER_SECOND, VideoCodec, VideoFormat};
use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0},
        Graphics::Direct3D11::{ID3D11Device, ID3D11Multithread, ID3D11Texture2D},
        System::Threading::{CreateEventW, WaitForSingleObject},
    },
    core::Interface,
};

use crate::{Encoder, Error, Settings, Sink, input_textures, nvenc_sys::*, packager::Packager};

const B_FRAMES: i32 = 3;
/// Groups of pictures that may be late by this many frames before the capture
/// loop waits for the encoder. NVIDIA asks for at least three.
const SPARE: usize = 3;
/// The GPU hangs when a frame takes longer than this.
const PATIENCE: Duration = Duration::from_secs(5);
const OPEN: &str = "OpenEncodeSession";

macro_rules! call {
    ($api:expr, $name:ident($($arg:expr),* $(,)?)) => {
        match $api.$name {
            Some(function) => function($($arg),*),
            None => ERR_INVALID_VERSION,
        }
    };
}

struct Input {
    registered: *mut c_void,
    mapped: *mut c_void,
    /// Frames in the encoder that show this texture. More than one when a
    /// picture is repeated.
    uses: u32,
}

struct Output {
    buffer: *mut c_void,
    done: HANDLE,
}

pub struct NvencEncoder {
    api: FunctionList,
    session: *mut c_void,
    device: ID3D11Device,
    textures: Vec<ID3D11Texture2D>,
    inputs: Vec<Input>,
    outputs: Vec<Output>,
    idle: Vec<usize>,
    /// Outputs of frames that wait for a later one.
    pending: VecDeque<usize>,
    /// Outputs that the encoder is filling, oldest first.
    running: VecDeque<usize>,
    /// Time and texture of the frames in the encoder.
    frames: Vec<(i64, usize)>,
    count: u32,
    last: Option<usize>,
    asynchronous: bool,
    lost: bool,
    size: (u32, u32),
    format: u32,
    frame_ticks: i64,
    packager: Packager,
    summary: String,
}

impl NvencEncoder {
    pub fn new(device: &ID3D11Device, settings: &Settings) -> Result<Self, Error> {
        // SAFETY: loads the library of the display driver.
        let api = unsafe { load() }.map_err(Error::RuntimeMissing)?;
        // SAFETY: the driver filled the table.
        unsafe { Self::with(api, device, settings) }
    }

    unsafe fn with(
        api: FunctionList,
        device: &ID3D11Device,
        settings: &Settings,
    ) -> Result<Self, Error> {
        // The driver uses the device from its own threads.
        let shared: ID3D11Multithread = device.cast()?;
        let _ = shared.SetMultithreadProtected(true);
        let mut params = OpenSessionParams {
            device: device.as_raw(),
            apiVersion: API_VERSION,
            ..Default::default()
        };
        // From here on `Drop` closes the session, also on errors. NVENC wants
        // that even when opening it failed.
        let mut this = Self {
            api,
            session: ptr::null_mut(),
            device: device.clone(),
            textures: Vec::new(),
            inputs: Vec::new(),
            outputs: Vec::new(),
            idle: Vec::new(),
            pending: VecDeque::new(),
            running: VecDeque::new(),
            frames: Vec::new(),
            count: 0,
            last: None,
            asynchronous: false,
            lost: false,
            size: (settings.width, settings.height),
            format: match (settings.ten_bit, settings.full_colour) {
                (true, _) => FORMAT_P010,
                (_, true) => FORMAT_AYUV,
                _ => FORMAT_NV12,
            },
            frame_ticks: TICKS_PER_SECOND / settings.fps as i64,
            packager: Packager::new(settings),
            summary: String::new(),
        };
        let status = call!(api, openEncodeSessionEx(&mut params, &mut this.session));
        this.check(OPEN, status)?;
        let b_frames = this.configure(settings)?;
        this.allocate(settings, b_frames as usize + 1 + SPARE)?;
        Ok(this)
    }

    fn check(&mut self, call: &'static str, status: i32) -> Result<(), Error> {
        if status == SUCCESS {
            return Ok(());
        }
        // SAFETY: a plain query.
        let removed = unsafe { self.device.GetDeviceRemovedReason() }.is_err();
        if removed || status == ERR_DEVICE_NOT_EXIST {
            self.lost = true;
            return Err(Error::DeviceLost);
        }
        Err(match status {
            ERR_INVALID_VERSION => Error::RuntimeMissing("the NVIDIA driver is too old".into()),
            // Consumer cards allow a fixed number of encoders per PC.
            ERR_OUT_OF_MEMORY | ERR_INCOMPATIBLE_CLIENT_KEY if call == OPEN => Error::Rejected {
                call,
                status,
                detail: "probably too many recordings at the same time".into(),
            },
            status => Error::Rejected { call, status, detail: self.explanation() },
        })
    }

    /// The driver's own words about the last error.
    fn explanation(&self) -> String {
        match self.api.getLastErrorString {
            Some(function) if !self.session.is_null() => {
                // SAFETY: the driver returns a terminated string or null, which
                // lives until the next call.
                unsafe {
                    let text = function(self.session);
                    if text.is_null() {
                        return String::new();
                    }
                    CStr::from_ptr(text).to_string_lossy().trim().into()
                }
            }
            _ => String::new(),
        }
    }

    unsafe fn capability(&self, codec: windows::core::GUID, which: u32) -> i32 {
        let mut value = 0;
        let mut query = CapsParam { capsToQuery: which, ..Default::default() };
        let status = call!(self.api, getEncodeCaps(self.session, codec, &mut query, &mut value));
        if status == SUCCESS { value } else { 0 }
    }

    /// Starts the encoder and returns the number of B-frames it uses.
    unsafe fn configure(&mut self, settings: &Settings) -> Result<i32, Error> {
        let (codec, profile) = match (settings.codec, settings.ten_bit) {
            (VideoCodec::Av1, _) => (CODEC_AV1, PROFILE_AV1_MAIN),
            (VideoCodec::Hevc, _) if settings.full_colour => (CODEC_HEVC, PROFILE_HEVC_FREXT),
            (VideoCodec::Hevc, false) => (CODEC_HEVC, PROFILE_HEVC_MAIN),
            (VideoCodec::Hevc, true) => (CODEC_HEVC, PROFILE_HEVC_MAIN10),
            (VideoCodec::H264, _) => (CODEC_H264, PROFILE_H264_HIGH),
        };
        let ten_bit = settings.ten_bit && settings.codec != VideoCodec::H264;
        let unsupported = |call| {
            let status = ERR_UNSUPPORTED_PARAM;
            Err(Error::Rejected { call, status, detail: String::new() })
        };
        if (self.capability(codec, CAPS_WIDTH_MAX) as u32) < settings.width
            || (self.capability(codec, CAPS_HEIGHT_MAX) as u32) < settings.height
        {
            return unsupported("codec or size");
        }
        if ten_bit && self.capability(codec, CAPS_TEN_BIT) == 0 {
            return unsupported("ten bit");
        }
        // Direct3D has no YUV format for ten bits in full colour that NVENC takes,
        // and RGB would cost shader time.
        if settings.full_colour && (ten_bit || self.capability(codec, CAPS_YUV444) == 0) {
            return unsupported("full colour");
        }
        let b_frames = self.capability(codec, CAPS_MAX_B_FRAMES).clamp(0, B_FRAMES);
        // The answer is a set of bits, one for each way to refer to B-frames.
        let b_reference =
            b_frames > 1 && self.capability(codec, CAPS_B_REF) as u32 & B_REF_MIDDLE != 0;
        self.asynchronous = self.capability(codec, CAPS_ASYNC) != 0;

        let mut preset = PresetConfig::default();
        preset.presetCfg.version = Config::default().version;
        let status = call!(
            self.api,
            getEncodePresetConfigEx(
                self.session,
                codec,
                PRESET_P4,
                TUNING_HIGH_QUALITY,
                &mut preset
            )
        );
        self.check("GetEncodePresetConfig", status)?;

        let mut config = preset.presetCfg;
        config.version = Config::default().version;
        config.profileGUID = profile;
        // Key frames come by time, see `Packager::submit`.
        config.gopLength = INFINITE_GOP;
        config.frameIntervalP = b_frames + 1;
        let quantiser = settings.quantiser as u32;
        let raised = match settings.codec {
            VideoCodec::Av1 => (quantiser * 6 / 5).min(255),
            _ => (quantiser + 2).min(51),
        };
        config.rcParams = RcParams {
            version: config.rcParams.version,
            rateControlMode: RC_CONSTQP,
            constQP: Qp { qpInterP: quantiser, qpInterB: raised, qpIntra: quantiser },
            ..Default::default()
        };
        let b_reference = if b_reference { B_REF_MIDDLE } else { 0 };
        let vui = |vui: &mut Vui| {
            vui.videoSignalTypePresentFlag = 1;
            vui.videoFormat = 5;
            vui.videoFullRangeFlag = 0;
            vui.colourDescriptionPresentFlag = 1;
            vui.colourPrimaries = 1;
            vui.transferCharacteristics = 1;
            vui.colourMatrix = 1;
        };
        match settings.codec {
            VideoCodec::Av1 => {
                let av1 = &mut config.codec.av1;
                av1.flags = av1.flags & !AV1_FORMAT_MASK | AV1_REPEAT_HEADERS | AV1_CHROMA_420;
                if ten_bit {
                    av1.flags |= AV1_TEN_BIT;
                }
                av1.idrPeriod = INFINITE_GOP;
                (av1.colorPrimaries, av1.transferCharacteristics) = (1, 1);
                (av1.matrixCoefficients, av1.colorRange) = (1, 0);
                av1.useBFramesAsRef = b_reference;
            }
            VideoCodec::Hevc => {
                let hevc = &mut config.codec.hevc;
                let chroma = if settings.full_colour { HEVC_CHROMA_444 } else { HEVC_CHROMA_420 };
                hevc.flags = hevc.flags & !HEVC_FORMAT_MASK | HEVC_REPEAT_HEADERS | chroma;
                if ten_bit {
                    hevc.flags |= HEVC_TEN_BIT;
                }
                hevc.idrPeriod = INFINITE_GOP;
                vui(&mut hevc.vui);
                hevc.useBFramesAsRef = b_reference;
            }
            VideoCodec::H264 => {
                let h264 = &mut config.codec.h264;
                h264.flags |= H264_REPEAT_HEADERS;
                h264.idrPeriod = INFINITE_GOP;
                h264.chromaFormatIDC = 1;
                vui(&mut h264.vui);
                h264.useBFramesAsRef = b_reference;
            }
        }

        let mut params = InitializeParams {
            encodeGUID: codec,
            presetGUID: PRESET_P4,
            encodeWidth: settings.width,
            encodeHeight: settings.height,
            darWidth: settings.width,
            darHeight: settings.height,
            frameRateNum: settings.fps,
            frameRateDen: 1,
            enableEncodeAsync: self.asynchronous as u32,
            enablePTD: 1,
            encodeConfig: &mut config,
            tuningInfo: TUNING_HIGH_QUALITY,
            ..Default::default()
        };
        let status = call!(self.api, initializeEncoder(self.session, &mut params));
        self.check("InitializeEncoder", status)?;
        self.summary = format!(
            "NVIDIA NVENC, {:?}{}{} {}x{} at {} fps, quantiser {quantiser}, {b_frames} B-frames{}",
            settings.codec,
            if ten_bit { " 10 bit" } else { "" },
            if settings.full_colour { " 4:4:4" } else { "" },
            settings.width,
            settings.height,
            settings.fps,
            if self.asynchronous { "" } else { ", synchronous" },
        );
        Ok(b_frames)
    }

    unsafe fn allocate(&mut self, settings: &Settings, outputs: usize) -> Result<(), Error> {
        for index in 0..outputs {
            let mut buffer = CreateBitstreamBuffer::default();
            let status = call!(self.api, createBitstreamBuffer(self.session, &mut buffer));
            self.check("CreateBitstreamBuffer", status)?;
            self.outputs.push(Output { buffer: buffer.bitstreamBuffer, done: HANDLE::default() });
            self.idle.push(index);
            if self.asynchronous {
                let done = CreateEventW(None, false, false, None)?;
                let mut event = EventParams { completionEvent: done.0, ..Default::default() };
                let status = call!(self.api, registerAsyncEvent(self.session, &mut event));
                if status != SUCCESS {
                    let _ = CloseHandle(done);
                }
                self.check("RegisterAsyncEvent", status)?;
                self.outputs[index].done = done;
            }
        }
        // One is being filled and one is kept for repeats.
        self.textures = input_textures(&self.device, settings, outputs + 2, false)?;
        for index in 0..self.textures.len() {
            let mut resource = RegisterResource {
                width: settings.width,
                height: settings.height,
                resourceToRegister: self.textures[index].as_raw(),
                bufferFormat: self.format,
                ..Default::default()
            };
            let status = call!(self.api, registerResource(self.session, &mut resource));
            self.check("RegisterResource", status)?;
            self.inputs.push(Input {
                registered: resource.registeredResource,
                mapped: ptr::null_mut(),
                uses: 0,
            });
        }
        Ok(())
    }

    /// Passes the oldest output on. Returns false when there is none, or when
    /// it is not ready and `wait` is not set.
    unsafe fn collect(&mut self, wait: bool, sink: Sink<'_>) -> Result<bool, Error> {
        let Some(&index) = self.running.front() else { return Ok(false) };
        let (buffer, done) = (self.outputs[index].buffer, self.outputs[index].done);
        if self.asynchronous
            && WaitForSingleObject(done, if wait { PATIENCE.as_millis() as u32 } else { 0 })
                != WAIT_OBJECT_0
        {
            if wait {
                self.lost = true;
                return Err(Error::DeviceLost);
            }
            return Ok(false);
        }
        let mut lock = LockBitstream { outputBitstream: buffer, ..Default::default() };
        lock.flags = (!self.asynchronous && !wait) as u32;
        match call!(self.api, lockBitstream(self.session, &mut lock)) {
            ERR_LOCK_BUSY if !wait => return Ok(false),
            status => self.check("LockBitstream", status)?,
        }
        self.running.pop_front();
        let pts = lock.outputTimeStamp as i64;
        let unit = slice::from_raw_parts(
            lock.bitstreamBufferPtr.cast::<u8>(),
            lock.bitstreamSizeInBytes as usize,
        );
        self.packager.deliver(unit, lock.pictureType == PIC_TYPE_IDR, pts, sink);
        let status = call!(self.api, unlockBitstream(self.session, buffer));
        self.idle.push(index);
        self.check("UnlockBitstream", status)?;
        if let Some(at) = self.frames.iter().position(|f| f.0 == pts) {
            let (_, texture) = self.frames.swap_remove(at);
            self.release(texture)?;
        }
        Ok(true)
    }

    /// One frame less shows this texture.
    unsafe fn release(&mut self, texture: usize) -> Result<(), Error> {
        let input = &mut self.inputs[texture];
        input.uses -= 1;
        if input.uses > 0 {
            return Ok(());
        }
        let mapped = std::mem::replace(&mut input.mapped, ptr::null_mut());
        let status = call!(self.api, unmapInputResource(self.session, mapped));
        self.check("UnmapInputResource", status)
    }

    unsafe fn submit(
        &mut self,
        texture: usize,
        pts: i64,
        key: bool,
        sink: Sink<'_>,
    ) -> Result<(), Error> {
        while self.idle.is_empty() {
            self.collect(true, sink)?;
        }
        if self.inputs[texture].uses == 0 {
            let mut map = MapInputResource {
                registeredResource: self.inputs[texture].registered,
                ..Default::default()
            };
            let status = call!(self.api, mapInputResource(self.session, &mut map));
            self.check("MapInputResource", status)?;
            self.inputs[texture].mapped = map.mappedResource;
        }
        self.inputs[texture].uses += 1;
        self.frames.push((pts, texture));
        let index = self.idle.pop().expect("one was collected");
        let output = &self.outputs[index];
        let mut picture = PicParams {
            inputWidth: self.size.0,
            inputHeight: self.size.1,
            inputPitch: self.size.0,
            encodePicFlags: if key { PIC_FLAG_FORCEIDR } else { 0 },
            frameIdx: self.count,
            inputTimeStamp: pts as u64,
            inputDuration: self.frame_ticks as u64,
            inputBuffer: self.inputs[texture].mapped,
            outputBitstream: output.buffer,
            completionEvent: output.done.0,
            bufferFmt: self.format,
            pictureStruct: PIC_STRUCT_FRAME,
            ..Default::default()
        };
        self.count = self.count.wrapping_add(1);
        let start = Instant::now();
        loop {
            match call!(self.api, encodePicture(self.session, &mut picture)) {
                ERR_NEED_MORE_INPUT => {
                    self.pending.push_back(index);
                    break;
                }
                ERR_ENCODER_BUSY if start.elapsed() < PATIENCE => self.make_room(sink)?,
                SUCCESS => {
                    self.running.append(&mut self.pending);
                    self.running.push_back(index);
                    break;
                }
                status => {
                    self.idle.push(index);
                    self.frames.pop();
                    // Keep the texture usable, but report the first problem.
                    let _ = self.release(texture);
                    return self.check("EncodePicture", status);
                }
            }
        }
        while self.collect(false, sink)? {}
        Ok(())
    }

    /// Gives a busy encoder time to finish something.
    unsafe fn make_room(&mut self, sink: Sink<'_>) -> Result<(), Error> {
        if !self.collect(true, sink)? {
            std::thread::sleep(Duration::from_millis(1));
        }
        Ok(())
    }

    unsafe fn drain(&mut self, sink: Sink<'_>) -> Result<(), Error> {
        let start = Instant::now();
        loop {
            let mut end = PicParams { encodePicFlags: PIC_FLAG_EOS, ..Default::default() };
            match call!(self.api, encodePicture(self.session, &mut end)) {
                ERR_ENCODER_BUSY if start.elapsed() < PATIENCE => self.make_room(sink)?,
                status => break self.check("EncodePicture", status)?,
            }
        }
        self.running.append(&mut self.pending);
        while self.collect(true, sink)? {}
        Ok(())
    }
}

impl Encoder for NvencEncoder {
    fn surfaces(&self) -> &[ID3D11Texture2D] {
        &self.textures
    }

    fn free_surface(&self) -> Option<usize> {
        (0..self.inputs.len()).find(|i| Some(*i) != self.last && self.inputs[*i].uses == 0)
    }

    fn encode(&mut self, surface: usize, pts: i64, sink: Sink<'_>) -> Result<(), Error> {
        let key = self.packager.submit(pts);
        self.last = Some(surface);
        // SAFETY: textures, buffers and events live as long as the session.
        unsafe { self.submit(surface, pts, key, sink) }
    }

    fn flush(&mut self, sink: Sink<'_>) -> Result<(), Error> {
        // SAFETY: as in `encode`.
        unsafe { self.drain(sink) }
    }

    fn format(&self) -> Option<&VideoFormat> {
        self.packager.format()
    }

    fn describe(&self) -> String {
        self.summary.clone()
    }
}

impl Drop for NvencEncoder {
    fn drop(&mut self) {
        // SAFETY: everything is released in the order NVENC asks for, and the
        // encoder has finished with it unless the GPU is gone.
        unsafe {
            if self.session.is_null() {
                return;
            }
            if !self.lost && !self.frames.is_empty() {
                let _ = self.drain(&mut |_| {});
            }
            let api = self.api;
            for input in &self.inputs {
                if !input.mapped.is_null() {
                    call!(api, unmapInputResource(self.session, input.mapped));
                }
                call!(api, unregisterResource(self.session, input.registered));
            }
            for output in &self.outputs {
                call!(api, destroyBitstreamBuffer(self.session, output.buffer));
                if !output.done.is_invalid() {
                    let mut event =
                        EventParams { completionEvent: output.done.0, ..Default::default() };
                    call!(api, unregisterAsyncEvent(self.session, &mut event));
                    let _ = CloseHandle(output.done);
                }
            }
            call!(api, destroyEncoder(self.session));
        }
    }
}

/// No machine of the author has an NVIDIA GPU, so a stand-in for the driver
/// checks the rules of the interface: order, mapping and clean-up.
#[cfg(test)]
mod tests {
    use std::{cell::RefCell, collections::HashMap};

    use windows::{
        Win32::{
            Foundation::HMODULE,
            Graphics::{
                Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP},
                Direct3D11::{D3D11_CREATE_DEVICE_FLAG, D3D11_SDK_VERSION, D3D11CreateDevice},
            },
            System::Threading::SetEvent,
        },
        core::GUID,
    };

    use super::*;

    #[derive(Default)]
    struct Driver {
        codec: Option<GUID>,
        max_b_frames: i32,
        asynchronous: bool,
        /// Time until an output is ready.
        delay: Option<Duration>,
        open: u32,
        next: usize,
        config: Option<Config>,
        registered: Vec<usize>,
        mapped: HashMap<usize, usize>,
        buffers: Vec<usize>,
        events: Vec<usize>,
        /// Time, input and whether a key frame was asked for.
        waiting: Vec<(u64, usize, bool)>,
        slots: Vec<(usize, usize)>,
        /// Buffer, time, type and content.
        ready: HashMap<usize, (u64, u32, Vec<u8>)>,
        locked: Option<usize>,
        b_reference: i32,
        /// How often the end of the stream is refused at first.
        busy: u32,
    }

    thread_local!(static DRIVER: RefCell<Driver> = RefCell::default());

    fn driver<R>(f: impl FnOnce(&mut Driver) -> R) -> R {
        DRIVER.with_borrow_mut(f)
    }

    impl Driver {
        fn handle(&mut self) -> usize {
            self.next += 1;
            self.next
        }

        /// Encodes what is waiting, in the order the real encoder would.
        fn encode(&mut self) {
            let shown = std::mem::take(&mut self.waiting);
            let mut order: Vec<usize> = (0..shown.len()).collect();
            // AV1 hides the order inside temporal units.
            if self.codec != Some(CODEC_AV1) && shown.len() > 1 {
                let last = order.pop().unwrap();
                let middle = order.remove((order.len() - 1) / 2);
                order.splice(0..0, [last, middle]);
            }
            for (index, (buffer, event)) in order.into_iter().zip(std::mem::take(&mut self.slots)) {
                let (pts, input, key) = shown[index];
                assert!(self.mapped.contains_key(&input), "input unmapped while in use");
                let kind = if key { PIC_TYPE_IDR } else { 0 };
                self.ready.insert(buffer, (pts, kind, vec![0x32, 1, index as u8]));
                match self.delay {
                    _ if event == 0 => {}
                    None => unsafe { SetEvent(HANDLE(event as _)).unwrap() },
                    Some(delay) => {
                        std::thread::spawn(move || {
                            std::thread::sleep(delay);
                            let _ = unsafe { SetEvent(HANDLE(event as _)) };
                        });
                    }
                }
            }
        }
    }

    unsafe extern "C" fn open(params: *mut OpenSessionParams, session: *mut *mut c_void) -> i32 {
        assert_eq!((*params).apiVersion, 12);
        assert!(!(*params).device.is_null());
        driver(|d| d.open += 1);
        *session = 0x5e55 as _;
        SUCCESS
    }

    unsafe extern "C" fn caps(
        _: *mut c_void,
        codec: GUID,
        query: *mut CapsParam,
        value: *mut i32,
    ) -> i32 {
        driver(|d| {
            if d.codec != Some(codec) {
                return 12;
            }
            *value = match (*query).capsToQuery {
                CAPS_MAX_B_FRAMES => d.max_b_frames,
                CAPS_WIDTH_MAX | CAPS_HEIGHT_MAX => 4096,
                CAPS_ASYNC => d.asynchronous as i32,
                CAPS_TEN_BIT | CAPS_YUV444 => 1,
                CAPS_B_REF => d.b_reference,
                other => panic!("unexpected query {other}"),
            };
            SUCCESS
        })
    }

    unsafe extern "C" fn preset(
        _: *mut c_void,
        _: GUID,
        preset: GUID,
        tuning: u32,
        out: *mut PresetConfig,
    ) -> i32 {
        assert_eq!((preset, tuning), (PRESET_P4, TUNING_HIGH_QUALITY));
        assert_eq!((*out).version, 0xf004000c);
        assert_eq!((*out).presetCfg.version, 0xf008000c);
        // Tools that the encoder has to switch off.
        (*out).presetCfg.rcParams.tools = u32::MAX;
        SUCCESS
    }

    unsafe extern "C" fn initialize(_: *mut c_void, params: *mut InitializeParams) -> i32 {
        let config = *(*params).encodeConfig;
        assert_eq!((*params).version, 0xf005000c);
        assert_eq!(config.rcParams.tools, 0, "no tool that uses shaders");
        assert_eq!(config.gopLength, u32::MAX);
        driver(|d| {
            assert_eq!((*params).enableEncodeAsync, d.asynchronous as u32);
            d.config = Some(config);
        });
        SUCCESS
    }

    unsafe extern "C" fn create_buffer(_: *mut c_void, out: *mut CreateBitstreamBuffer) -> i32 {
        driver(|d| {
            let handle = d.handle();
            d.buffers.push(handle);
            (*out).bitstreamBuffer = handle as _;
        });
        SUCCESS
    }

    unsafe extern "C" fn destroy_buffer(_: *mut c_void, buffer: *mut c_void) -> i32 {
        driver(|d| d.buffers.retain(|b| *b != buffer as usize));
        SUCCESS
    }

    unsafe extern "C" fn register_event(_: *mut c_void, event: *mut EventParams) -> i32 {
        driver(|d| d.events.push((*event).completionEvent as usize));
        SUCCESS
    }

    unsafe extern "C" fn unregister_event(_: *mut c_void, event: *mut EventParams) -> i32 {
        driver(|d| d.events.retain(|e| *e != (*event).completionEvent as usize));
        SUCCESS
    }

    unsafe extern "C" fn register(_: *mut c_void, resource: *mut RegisterResource) -> i32 {
        driver(|d| {
            let handle = d.handle();
            d.registered.push(handle);
            (*resource).registeredResource = handle as _;
        });
        SUCCESS
    }

    unsafe extern "C" fn unregister(_: *mut c_void, resource: *mut c_void) -> i32 {
        driver(|d| {
            assert!(d.mapped.values().all(|r| *r != resource as usize), "still mapped");
            d.registered.retain(|r| *r != resource as usize);
        });
        SUCCESS
    }

    unsafe extern "C" fn map(_: *mut c_void, map: *mut MapInputResource) -> i32 {
        driver(|d| {
            let resource = (*map).registeredResource as usize;
            assert!(d.mapped.values().all(|r| *r != resource), "mapped twice");
            let handle = d.handle();
            d.mapped.insert(handle, resource);
            (*map).mappedResource = handle as _;
        });
        SUCCESS
    }

    unsafe extern "C" fn unmap(_: *mut c_void, mapped: *mut c_void) -> i32 {
        driver(|d| assert!(d.mapped.remove(&(mapped as usize)).is_some(), "was not mapped"));
        SUCCESS
    }

    unsafe extern "C" fn encode(_: *mut c_void, picture: *mut PicParams) -> i32 {
        let picture = &*picture;
        driver(|d| {
            if picture.encodePicFlags & PIC_FLAG_EOS != 0 {
                assert!(picture.inputBuffer.is_null());
                if d.busy > 0 {
                    d.busy -= 1;
                    return ERR_ENCODER_BUSY;
                }
                d.encode();
                return SUCCESS;
            }
            let key = picture.encodePicFlags & PIC_FLAG_FORCEIDR != 0;
            let buffer = picture.outputBitstream as usize;
            assert!(!d.ready.contains_key(&buffer), "output still in use");
            assert!(d.slots.iter().all(|s| s.0 != buffer), "output still in use");
            if key {
                d.encode();
            }
            d.waiting.push((picture.inputTimeStamp, picture.inputBuffer as usize, key));
            d.slots.push((buffer, picture.completionEvent as usize));
            if key || d.waiting.len() as i32 == d.config.unwrap().frameIntervalP {
                d.encode();
                return SUCCESS;
            }
            ERR_NEED_MORE_INPUT
        })
    }

    unsafe extern "C" fn lock(_: *mut c_void, lock: *mut LockBitstream) -> i32 {
        driver(|d| {
            assert!(d.locked.is_none());
            let buffer = (*lock).outputBitstream as usize;
            let Some((pts, kind, data)) = d.ready.get(&buffer) else { return ERR_LOCK_BUSY };
            (*lock).outputTimeStamp = *pts;
            (*lock).pictureType = *kind;
            (*lock).bitstreamSizeInBytes = data.len() as u32;
            (*lock).bitstreamBufferPtr = data.as_ptr() as _;
            d.locked = Some(buffer);
            SUCCESS
        })
    }

    unsafe extern "C" fn unlock(_: *mut c_void, buffer: *mut c_void) -> i32 {
        driver(|d| {
            assert_eq!(d.locked.take(), Some(buffer as usize));
            d.ready.remove(&(buffer as usize));
        });
        SUCCESS
    }

    unsafe extern "C" fn destroy(_: *mut c_void) -> i32 {
        driver(|d| {
            assert!(d.registered.is_empty() && d.mapped.is_empty(), "inputs were left behind");
            assert!(d.buffers.is_empty() && d.events.is_empty(), "outputs were left behind");
            d.open -= 1;
        });
        SUCCESS
    }

    fn api() -> FunctionList {
        FunctionList {
            openEncodeSessionEx: Some(open),
            getEncodeCaps: Some(caps),
            getEncodePresetConfigEx: Some(preset),
            initializeEncoder: Some(initialize),
            createBitstreamBuffer: Some(create_buffer),
            destroyBitstreamBuffer: Some(destroy_buffer),
            registerAsyncEvent: Some(register_event),
            unregisterAsyncEvent: Some(unregister_event),
            registerResource: Some(register),
            unregisterResource: Some(unregister),
            mapInputResource: Some(map),
            unmapInputResource: Some(unmap),
            encodePicture: Some(encode),
            lockBitstream: Some(lock),
            unlockBitstream: Some(unlock),
            destroyEncoder: Some(destroy),
            ..Default::default()
        }
    }

    fn device() -> ID3D11Device {
        [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP]
            .into_iter()
            .find_map(|kind| unsafe {
                let mut device = None;
                D3D11CreateDevice(
                    None,
                    kind,
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_FLAG(0),
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    None,
                )
                .ok()?;
                device
            })
            .expect("Direct3D 11")
    }

    fn settings(codec: VideoCodec) -> Settings {
        let (width, height) = (640, 360);
        let (ten_bit, full_colour) = (false, false);
        Settings { codec, width, height, fps: 60, ten_bit, full_colour, quantiser: 80 }
    }

    /// Encodes 300 frames, every third one a repeat, and returns the packets.
    fn run(codec: VideoCodec, setup: impl FnOnce(&mut Driver)) -> Vec<(i64, i64, bool)> {
        let id = match codec {
            VideoCodec::Av1 => CODEC_AV1,
            VideoCodec::Hevc => CODEC_HEVC,
            VideoCodec::H264 => CODEC_H264,
        };
        driver(|d| {
            *d = Driver { codec: Some(id), max_b_frames: 7, b_reference: 2, ..Default::default() };
            setup(d);
        });
        let mut encoder =
            unsafe { NvencEncoder::with(api(), &device(), &settings(codec)) }.unwrap();
        let mut packets = Vec::new();
        let frame = TICKS_PER_SECOND / 60;
        let mut surface = 0;
        for n in 0..300 {
            if n % 3 != 2 {
                surface = encoder.free_surface().expect("a surface is always free");
            }
            let mut sink = |e: crate::Encoded<'_>| {
                packets.push((e.dts, e.dts + e.composition_offset as i64, e.key));
            };
            encoder.encode(surface, n * frame, &mut sink).unwrap();
        }
        encoder
            .flush(&mut |e| packets.push((e.dts, e.dts + e.composition_offset as i64, e.key)))
            .unwrap();
        drop(encoder);
        assert_eq!(driver(|d| d.open), 0, "the session was not closed");

        assert!(packets.windows(2).all(|p| p[0].0 < p[1].0), "decode times must increase");
        assert!(packets.iter().all(|p| p.0 <= p.1), "shown before it is decoded");
        let mut shown: Vec<_> = packets.iter().map(|p| p.1 / frame).collect();
        shown.sort_unstable();
        assert_eq!(shown, (0..300).collect::<Vec<_>>());
        let keys: Vec<_> = packets.iter().filter(|p| p.2).map(|p| p.1 / frame).collect();
        assert_eq!(keys, [0, 120, 240]);
        packets
    }

    #[test]
    fn frames_come_out_in_order_and_everything_is_released() {
        let packets = run(VideoCodec::Av1, |d| d.asynchronous = true);
        assert!(packets.iter().all(|p| p.0 == p.1));
        run(VideoCodec::Hevc, |d| d.asynchronous = true);
        run(VideoCodec::H264, |d| (d.asynchronous, d.max_b_frames) = (true, 0));
    }

    #[test]
    fn a_busy_encoder_still_finishes_the_recording() {
        for asynchronous in [false, true] {
            run(VideoCodec::Hevc, |d| (d.asynchronous, d.busy) = (asynchronous, 3));
        }
    }

    #[test]
    fn b_frames_are_only_referred_to_in_a_way_the_card_knows() {
        for (bits, wanted) in [(0, 0), (1, 0), (2, B_REF_MIDDLE), (3, B_REF_MIDDLE), (4, 0)] {
            run(VideoCodec::Hevc, |d| d.b_reference = bits);
            let config = driver(|d| d.config.unwrap());
            assert_eq!(unsafe { config.codec.hevc }.useBFramesAsRef, wanted, "{bits}");
        }
    }

    unsafe extern "C" fn no_session(_: *mut OpenSessionParams, _: *mut *mut c_void) -> i32 {
        ERR_OUT_OF_MEMORY
    }

    #[test]
    fn too_many_recordings_are_named_as_such() {
        let api = FunctionList { openEncodeSessionEx: Some(no_session), ..api() };
        let result = unsafe { NvencEncoder::with(api, &device(), &settings(VideoCodec::Av1)) };
        let Err(error) = result else { panic!("no session was given") };
        assert!(error.to_string().contains("too many recordings"), "{error}");
    }

    #[test]
    fn a_slow_encoder_makes_the_caller_wait() {
        run(VideoCodec::Av1, |d| {
            (d.asynchronous, d.delay) = (true, Some(Duration::from_millis(2)));
        });
    }

    #[test]
    fn it_works_without_events() {
        run(VideoCodec::Hevc, |d| d.asynchronous = false);
    }

    #[test]
    fn a_codec_that_the_card_lacks_is_refused() {
        driver(|d| *d = Driver { codec: Some(CODEC_HEVC), ..Default::default() });
        let result = unsafe { NvencEncoder::with(api(), &device(), &settings(VideoCodec::Av1)) };
        assert!(matches!(result, Err(Error::Rejected { .. })));
        assert_eq!(driver(|d| d.open), 0);
    }

    #[test]
    fn a_session_is_closed_with_frames_inside() {
        driver(|d| {
            *d = Driver {
                codec: Some(CODEC_AV1),
                max_b_frames: 3,
                asynchronous: true,
                ..Default::default()
            };
        });
        let mut encoder =
            unsafe { NvencEncoder::with(api(), &device(), &settings(VideoCodec::Av1)) }.unwrap();
        for n in 0..3 {
            let surface = encoder.free_surface().unwrap();
            encoder.encode(surface, n * 1000, &mut |_| {}).unwrap();
        }
        drop(encoder);
        assert_eq!(driver(|d| d.open), 0);
    }

    #[test]
    fn every_quantiser_and_format_bit_is_set() {
        let set = |codec, id, ten_bit, quantiser| {
            driver(|d| {
                *d = Driver {
                    codec: Some(id),
                    max_b_frames: 3,
                    b_reference: 2,
                    ..Default::default()
                }
            });
            let settings = Settings { ten_bit, quantiser, ..settings(codec) };
            drop(unsafe { NvencEncoder::with(api(), &device(), &settings) }.unwrap());
            driver(|d| d.config).unwrap()
        };
        let config = set(VideoCodec::Av1, CODEC_AV1, true, 80);
        let qp = config.rcParams.constQP;
        assert_eq!((qp.qpInterP, qp.qpInterB, qp.qpIntra), (80, 96, 80));
        // Repeated headers, 4:2:0, ten bit in and out.
        assert_eq!(unsafe { config.codec.av1 }.flags, 1 << 5 | 1 << 7 | 2 << 12 | 2 << 15);
        assert_eq!(unsafe { config.codec.av1 }.useBFramesAsRef, B_REF_MIDDLE);
        let config = set(VideoCodec::Hevc, CODEC_HEVC, true, 50);
        assert_eq!(config.rcParams.constQP.qpInterB, 51);
        assert_eq!(unsafe { config.codec.hevc }.flags, 1 << 7 | 1 << 9 | 2 << 11);
        assert_eq!(config.profileGUID, PROFILE_HEVC_MAIN10);
        let full = |ten_bit| Settings { ten_bit, full_colour: true, ..settings(VideoCodec::Hevc) };
        drop(unsafe { NvencEncoder::with(api(), &device(), &full(false)) }.unwrap());
        let config = driver(|d| d.config).unwrap();
        assert_eq!(unsafe { config.codec.hevc }.flags, 1 << 7 | 3 << 9);
        assert_eq!(config.profileGUID, PROFILE_HEVC_FREXT);
        assert!(unsafe { NvencEncoder::with(api(), &device(), &full(true)) }.is_err());
        // H.264 is always eight bit, see `Backend::open`.
        let config = set(VideoCodec::H264, CODEC_H264, false, 25);
        assert_eq!(unsafe { config.codec.h264 }.flags, 1 << 12);
    }
}
