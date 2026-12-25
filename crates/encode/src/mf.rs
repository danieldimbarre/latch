//! Any other GPU, through the encoder that its driver registers with Media
//! Foundation. AMD, Intel, NVIDIA and Qualcomm all ship one.
//!
//! This is also the way out when the vendor's own runtime refuses to work. It
//! is a little heavier: each frame costs a sample object, and Windows runs the
//! encoder on threads of its own.
//!
//! Drivers differ in what they can be told, so everything but the format is a
//! request that may be ignored.

use std::{
    ffi::c_void,
    mem::ManuallyDrop,
    ptr, slice,
    time::{Duration, Instant},
};

use latch_core::media::{TICKS_PER_SECOND, VideoCodec, VideoFormat};
use windows::{
    Win32::{
        Graphics::{
            Direct3D11::{ID3D11Device, ID3D11Multithread, ID3D11Texture2D},
            Dxgi::IDXGIDevice,
        },
        Media::MediaFoundation::*,
        System::{
            Com::{COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree},
            Variant::VARIANT,
        },
    },
    core::{GUID, Interface},
};

use crate::{
    Encoder, Error, Settings, Sink, input_textures,
    packager::{GOP_SECONDS, Packager},
};

/// Encoders ask for up to four frames ahead and keep three for reordering.
const SURFACES: usize = 10;
/// The GPU hangs when a frame takes longer than this.
const PATIENCE: Duration = Duration::from_secs(5);
/// Media Foundation counts time in units of 100 ns.
const UNITS_PER_SECOND: i64 = 10_000_000;

pub struct MfEncoder {
    activate: IMFActivate,
    transform: IMFTransform,
    events: IMFMediaEventGenerator,
    api: Option<ICodecAPI>,
    device: ID3D11Device,
    _manager: IMFDXGIDeviceManager,
    textures: Vec<ID3D11Texture2D>,
    /// Whether the transform hands out its own output samples.
    own_samples: bool,
    output_size: u32,
    /// Frames that the encoder has asked for.
    wanted: u32,
    drained: bool,
    /// Time and texture of the frames in the encoder.
    frames: Vec<(i64, usize)>,
    last: Option<usize>,
    frame_ticks: i64,
    packager: Packager,
    summary: String,
}

fn units(ticks: i64) -> i64 {
    (ticks as i128 * UNITS_PER_SECOND as i128 / TICKS_PER_SECOND as i128) as i64
}

fn pair(high: u32, low: u32) -> u64 {
    (high as u64) << 32 | low as u64
}

fn subtype(codec: VideoCodec) -> GUID {
    match codec {
        VideoCodec::Av1 => MFVideoFormat_AV1,
        VideoCodec::Hevc => MFVideoFormat_HEVC,
        VideoCodec::H264 => MFVideoFormat_H264,
    }
}

/// The hardware encoders for `codec` on the GPU that owns `device`.
unsafe fn find(device: &ID3D11Device, codec: VideoCodec) -> Result<Vec<IMFActivate>, Error> {
    let adapter = device.cast::<IDXGIDevice>()?.GetAdapter()?;
    let luid = adapter.GetDesc()?.AdapterLuid;
    let mut attributes = None;
    MFCreateAttributes(&mut attributes, 1)?;
    let attributes = attributes.expect("created");
    let bytes = slice::from_raw_parts(ptr::from_ref(&luid).cast::<u8>(), size_of_val(&luid));
    attributes.SetBlob(&MFT_ENUM_ADAPTER_LUID, bytes)?;
    let output =
        MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: subtype(codec) };
    let (mut list, mut count) = (ptr::null_mut::<Option<IMFActivate>>(), 0);
    MFTEnum2(
        MFT_CATEGORY_VIDEO_ENCODER,
        MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
        None,
        Some(&output),
        &attributes,
        &mut list,
        &mut count,
    )?;
    if list.is_null() {
        return Ok(Vec::new());
    }
    let found = (0..count as usize).filter_map(|i| list.add(i).read()).collect();
    CoTaskMemFree(Some(list as *const c_void));
    Ok(found)
}

unsafe fn video_type(settings: &Settings, subtype: &GUID) -> windows::core::Result<IMFMediaType> {
    let kind = MFCreateMediaType()?;
    kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
    kind.SetGUID(&MF_MT_SUBTYPE, subtype)?;
    kind.SetUINT64(&MF_MT_FRAME_SIZE, pair(settings.width, settings.height))?;
    kind.SetUINT64(&MF_MT_FRAME_RATE, pair(settings.fps, 1))?;
    kind.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
    kind.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
    // BT.709 with limited range.
    kind.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
    kind.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
    kind.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
    kind.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
    Ok(kind)
}

/// The largest quantiser that the driver takes for the property `id`, if it
/// tells.
unsafe fn highest_quantiser(api: &ICodecAPI, id: &GUID) -> Option<u64> {
    let (mut low, mut high, mut step) = Default::default();
    api.GetParameterRange(id, &mut low, &mut high, &mut step).ok()?;
    // Every kind of picture has 16 bits and the same range.
    let highest = u64::try_from(&high).ok()? & 0xffff;
    (highest > 0).then_some(highest)
}

impl MfEncoder {
    pub fn new(device: &ID3D11Device, settings: &Settings) -> Result<Self, Error> {
        // SAFETY: a documented sequence of calls on objects owned here.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            MFStartup(MF_VERSION, MFSTARTUP_LITE)?;
            let mut result = Err(Error::RuntimeMissing(
                "the driver registers no hardware encoder for this codec".into(),
            ));
            for activate in find(device, settings.codec)? {
                result = Self::start(&activate, device, settings);
                match result {
                    Ok(_) | Err(Error::DeviceLost) => break,
                    Err(_) => _ = activate.ShutdownObject(),
                }
            }
            result
        }
    }

    unsafe fn start(
        activate: &IMFActivate,
        device: &ID3D11Device,
        settings: &Settings,
    ) -> Result<Self, Error> {
        // The driver uses the device from its own threads.
        let shared: ID3D11Multithread = device.cast()?;
        let _ = shared.SetMultithreadProtected(true);
        let transform: IMFTransform = activate.ActivateObject()?;
        // Hardware encoders refuse everything until this is set.
        let attributes = transform.GetAttributes()?;
        attributes.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
        let (mut token, mut manager) = (0, None);
        MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
        let manager = manager.expect("created");
        manager.ResetDevice(device, token)?;
        transform.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize)?;

        let api = transform.cast::<ICodecAPI>().ok();
        let tune = |id: &GUID, value: VARIANT| {
            api.as_ref().is_some_and(|api| api.SetValue(id, &value).is_ok())
        };
        let constant = tune(
            &CODECAPI_AVEncCommonRateControlMode,
            VARIANT::from(eAVEncCommonRateControlMode_Quality.0 as u32),
        );
        let _ = tune(&CODECAPI_AVEncMPVGOPSize, VARIANT::from(settings.fps * GOP_SECONDS));
        // B-frames slow AV1 down to a tenth on Intel, and other drivers do not
        // know them. More than two are not certified for any codec, so many
        // drivers stop there.
        let wanted: &[u32] = if settings.codec == VideoCodec::Av1 { &[0] } else { &[3, 2, 0] };
        let b_frames = wanted
            .iter()
            .copied()
            .find(|n| tune(&CODECAPI_AVEncMPVDefaultBPictureCount, VARIANT::from(*n)))
            .unwrap_or(0);

        let output = video_type(settings, &subtype(settings.codec))?;
        let profile = match (settings.codec, settings.ten_bit) {
            (VideoCodec::Av1, false) => eAVEncAV1VProfile_Main_420_8.0,
            (VideoCodec::Av1, true) => eAVEncAV1VProfile_Main_420_10.0,
            (VideoCodec::Hevc, false) => eAVEncH265VProfile_Main_420_8.0,
            (VideoCodec::Hevc, true) => eAVEncH265VProfile_Main_420_10.0,
            (VideoCodec::H264, _) => eAVEncH264VProfile_High.0,
        };
        output.SetUINT32(&MF_MT_VIDEO_PROFILE, profile as u32)?;
        // Required, and only used when the driver has no constant quality.
        let pixels = settings.width as u64 * settings.height as u64 * settings.fps as u64;
        output.SetUINT32(&MF_MT_AVG_BITRATE, (pixels / 10).min(80_000_000) as u32)?;
        transform.SetOutputType(0, &output, 0)?;
        let input = if settings.ten_bit { MFVideoFormat_P010 } else { MFVideoFormat_NV12 };
        transform.SetInputType(0, &video_type(settings, &input)?, 0)?;

        // AV1 has 255 steps, which some drivers divide by four.
        let quantiser = settings.quantiser as u64;
        let scale = if settings.codec == VideoCodec::Av1 { 255 } else { 51 };
        let raised = if scale == 255 { quantiser * 6 / 5 } else { quantiser + 2 };
        // Two properties hold one quantiser for each kind of picture. The first
        // has one more for everything else, and some drivers only read that.
        let (i, p, b) = (quantiser, quantiser, raised);
        let properties = [
            (&CODECAPI_AVEncVideoEncodeQP, vec![quantiser, i, p, b]),
            (&CODECAPI_AVEncVideoEncodeFrameTypeQP, vec![i, p, b]),
        ];
        // Some drivers divide the 255 steps of AV1 by four. They may tell that
        // for one property only, but it is true for both.
        let steps = properties.iter().find_map(|(id, _)| highest_quantiser(api.as_ref()?, id));
        let steps = steps.unwrap_or(scale);
        let [all, kinds] = properties.map(|(id, values)| {
            let step = |q: u64| (q.min(scale) * steps + scale / 2) / scale;
            let packed = values.into_iter().rev().fold(0, |packed, q| packed << 16 | step(q));
            tune(id, VARIANT::from(packed))
        });
        let exact = all || kinds;
        if !exact {
            let quality = 100 - (quantiser * 100 / scale).min(99) as u32;
            let _ = tune(&CODECAPI_AVEncCommonQuality, VARIANT::from(quality));
        }

        // Some drivers want the flag for encoders, others do not know it.
        let textures = input_textures(device, settings, SURFACES, true)
            .or_else(|_| input_textures(device, settings, SURFACES, false))?;
        let info = transform.GetOutputStreamInfo(0)?;
        let provides =
            MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0;
        let events: IMFMediaEventGenerator = transform.cast()?;
        transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
        transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;

        let mut name = [0u16; 128];
        let _ = activate.GetString(&MFT_FRIENDLY_NAME_Attribute, &mut name, None);
        let name = String::from_utf16_lossy(&name);
        let summary = format!(
            "{}, {:?}{} {}x{} at {} fps, {} {quantiser}, {b_frames} B-frames",
            name.trim_end_matches('\0'),
            settings.codec,
            if settings.ten_bit { " 10 bit" } else { "" },
            settings.width,
            settings.height,
            settings.fps,
            if exact {
                "quantiser"
            } else if constant {
                "quality for quantiser"
            } else {
                "bitrate instead of quantiser"
            },
        );
        Ok(Self {
            activate: activate.clone(),
            transform,
            events,
            api,
            device: device.clone(),
            _manager: manager,
            textures,
            own_samples: info.dwFlags & provides as u32 != 0,
            output_size: info.cbSize,
            wanted: 0,
            drained: false,
            frames: Vec::new(),
            last: None,
            frame_ticks: TICKS_PER_SECOND / settings.fps as i64,
            packager: Packager::new(settings),
            summary,
        })
    }

    /// Tells a lost GPU from other problems.
    fn explain(&self, error: windows::core::Error) -> Error {
        // SAFETY: a plain query.
        match unsafe { self.device.GetDeviceRemovedReason() } {
            Err(_) => Error::DeviceLost,
            Ok(()) => Error::Windows(error),
        }
    }

    /// Handles everything the encoder has announced.
    unsafe fn listen(&mut self, sink: Sink<'_>) -> Result<(), Error> {
        loop {
            let event = match self.events.GetEvent(MF_EVENT_FLAG_NO_WAIT) {
                Ok(event) => event,
                Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => return Ok(()),
                Err(e) => return Err(self.explain(e)),
            };
            event.GetStatus().and_then(|s| s.ok()).map_err(|e| self.explain(e))?;
            match event.GetType().map(|t| MF_EVENT_TYPE(t as i32)) {
                Ok(t) if t == METransformNeedInput => self.wanted += 1,
                Ok(t) if t == METransformHaveOutput => self.collect(sink)?,
                Ok(t) if t == METransformDrainComplete => self.drained = true,
                _ => {}
            }
        }
    }

    /// Listens until `done`, for as long as a working GPU could take.
    unsafe fn wait(&mut self, sink: Sink<'_>, done: fn(&Self) -> bool) -> Result<(), Error> {
        let start = Instant::now();
        loop {
            self.listen(sink)?;
            if done(self) {
                return Ok(());
            }
            if start.elapsed() > PATIENCE {
                return Err(Error::DeviceLost);
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    unsafe fn collect(&mut self, sink: Sink<'_>) -> Result<(), Error> {
        let mut own = None;
        if !self.own_samples {
            let sample = MFCreateSample()?;
            sample.AddBuffer(&MFCreateMemoryBuffer(self.output_size.max(1 << 22))?)?;
            own = Some(sample);
        }
        let mut buffers =
            [MFT_OUTPUT_DATA_BUFFER { pSample: ManuallyDrop::new(own), ..Default::default() }];
        let mut status = 0;
        let result = self.transform.ProcessOutput(0, &mut buffers, &mut status);
        let sample = ManuallyDrop::take(&mut buffers[0].pSample);
        ManuallyDrop::drop(&mut buffers[0].pEvents);
        match result {
            Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                // The driver only wants to hear its own format confirmed.
                let format = self.transform.GetOutputAvailableType(0, 0)?;
                self.transform.SetOutputType(0, &format, 0)?;
                return Ok(());
            }
            Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
            Err(e) => return Err(self.explain(e)),
            Ok(()) => {}
        }
        let Some(sample) = sample else { return Ok(()) };
        let time = sample.GetSampleTime()?;
        let key = sample.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) != 0;
        let buffer = sample.ConvertToContiguousBuffer()?;
        let (mut from, mut len) = (ptr::null_mut(), 0);
        buffer.Lock(&mut from, None, Some(&mut len))?;
        // The way back is not exact, so look for the frame it belongs to.
        let at = (0..self.frames.len()).min_by_key(|i| (units(self.frames[*i].0) - time).abs());
        let Some(at) = at else { return Ok(()) };
        let (pts, _) = self.frames.swap_remove(at);
        if key {
            // Nothing refers across a key frame, so older frames are done even
            // when the driver dropped them.
            self.frames.retain(|f| f.0 > pts);
        }
        self.packager.deliver(slice::from_raw_parts(from, len as usize), key, pts, sink);
        buffer.Unlock()?;
        Ok(())
    }
}

impl Encoder for MfEncoder {
    fn surfaces(&self) -> &[ID3D11Texture2D] {
        &self.textures
    }

    fn free_surface(&self) -> Option<usize> {
        (0..self.textures.len())
            .find(|i| Some(*i) != self.last && !self.frames.iter().any(|f| f.1 == *i))
    }

    fn encode(&mut self, surface: usize, pts: i64, sink: Sink<'_>) -> Result<(), Error> {
        let key = self.packager.submit(pts);
        self.last = Some(surface);
        // SAFETY: textures outlive the encoder, which is shut down in `drop`.
        unsafe {
            self.wait(sink, |this| this.wanted > 0)?;
            if key && let Some(api) = &self.api {
                let _ = api.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &VARIANT::from(1u32));
            }
            let buffer = MFCreateDXGISurfaceBuffer(
                &ID3D11Texture2D::IID,
                &self.textures[surface],
                0,
                false,
            )?;
            // Texture buffers start out empty.
            buffer.SetCurrentLength(buffer.GetMaxLength()?)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(units(pts))?;
            sample.SetSampleDuration(units(self.frame_ticks))?;
            let start = Instant::now();
            loop {
                match self.transform.ProcessInput(0, &sample, 0) {
                    // Some drivers ask for a picture and refuse it all the same.
                    // Nobody says whether they ask again, so this just retries.
                    Err(e) if e.code() == MF_E_NOTACCEPTING && start.elapsed() < PATIENCE => {
                        self.listen(sink)?;
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    result => break result.map_err(|e| self.explain(e))?,
                }
            }
            self.wanted -= 1;
            self.frames.push((pts, surface));
            self.listen(sink)
        }
    }

    fn flush(&mut self, sink: Sink<'_>) -> Result<(), Error> {
        // SAFETY: as in `encode`.
        unsafe {
            self.drained = false;
            self.transform.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0)?;
            self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)?;
            self.wait(sink, |this| this.drained)
        }
    }

    fn format(&self) -> Option<&VideoFormat> {
        self.packager.format()
    }

    fn describe(&self) -> String {
        self.summary.clone()
    }
}

impl Drop for MfEncoder {
    fn drop(&mut self) {
        // SAFETY: ends the threads of the encoder before the textures go.
        unsafe {
            let _ = self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
            let _ = self.transform.ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
            let _ = self.transform.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, 0);
            let _ = self.activate.ShutdownObject();
        }
    }
}
