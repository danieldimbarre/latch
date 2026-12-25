//! Hand-written bindings for the part of the NVENC API that Latch uses, at
//! version 12.0: the first one with AV1. NVIDIA guarantees that newer drivers
//! keep accepting it, and every driver that knows the RTX 40 series has it.
//!
//! The assertions at the end hold offsets that were computed from the official
//! header, not from this file.

#![allow(non_snake_case)]

use std::{
    ffi::{c_char, c_void},
    mem::{offset_of, size_of},
};

use windows::core::GUID;

/// Major version in the low byte, minor version in the high one.
pub const API_VERSION: u32 = 12;
/// The form in which `NvEncodeAPIGetMaxSupportedVersion` answers.
pub const DRIVER_VERSION: u32 = 12 << 4;

const fn version(number: u32) -> u32 {
    API_VERSION | number << 16 | 7 << 28
}
/// Structures that contain a codec configuration carry one more bit.
const fn versionx(number: u32) -> u32 {
    version(number) | 1 << 31
}

pub const CODEC_H264: GUID = GUID::from_u128(0x6bc82762_4e63_4ca4_aa85_1e50f321f6bf);
pub const CODEC_HEVC: GUID = GUID::from_u128(0x790cdc88_4522_4d7b_9425_bda9975f7603);
pub const CODEC_AV1: GUID = GUID::from_u128(0x0a352289_0aa7_4759_862d_5d15cd16d254);
pub const PROFILE_H264_HIGH: GUID = GUID::from_u128(0xe7cbc309_4f7a_4b89_af2a_d537c92be310);
pub const PROFILE_HEVC_MAIN: GUID = GUID::from_u128(0xb514c39a_b55b_40fa_878f_f1253b4dfdec);
pub const PROFILE_HEVC_MAIN10: GUID = GUID::from_u128(0xfa4d2b6c_3a5b_411a_8018_0a3f5e3c9be5);
pub const PROFILE_HEVC_FREXT: GUID = GUID::from_u128(0x51ec32b5_1b4c_453c_9cbd_b616bd621341);
pub const PROFILE_AV1_MAIN: GUID = GUID::from_u128(0x5f2a39f5_f14e_4f95_9a9e_b76d568fcf97);
pub const PRESET_P4: GUID = GUID::from_u128(0x90a7b826_df06_4862_b9d2_cd6d73a08681);

pub const SUCCESS: i32 = 0;
pub const ERR_DEVICE_NOT_EXIST: i32 = 5;
pub const ERR_OUT_OF_MEMORY: i32 = 10;
pub const ERR_UNSUPPORTED_PARAM: i32 = 12;
pub const ERR_LOCK_BUSY: i32 = 13;
pub const ERR_INVALID_VERSION: i32 = 15;
pub const ERR_NEED_MORE_INPUT: i32 = 17;
pub const ERR_ENCODER_BUSY: i32 = 18;
pub const ERR_INCOMPATIBLE_CLIENT_KEY: i32 = 21;

pub const TUNING_HIGH_QUALITY: u32 = 1;
pub const RC_CONSTQP: u32 = 0;
pub const PIC_STRUCT_FRAME: u32 = 1;
pub const PIC_TYPE_IDR: u32 = 3;
pub const PIC_FLAG_FORCEIDR: u32 = 2;
pub const PIC_FLAG_EOS: u32 = 8;
pub const INFINITE_GOP: u32 = u32::MAX;
pub const FORMAT_NV12: u32 = 1;
pub const FORMAT_P010: u32 = 0x10000;
pub const FORMAT_AYUV: u32 = 0x400_0000;
pub const B_REF_MIDDLE: u32 = 2;

pub const CAPS_MAX_B_FRAMES: u32 = 0;
pub const CAPS_WIDTH_MAX: u32 = 16;
pub const CAPS_HEIGHT_MAX: u32 = 17;
pub const CAPS_ASYNC: u32 = 30;
pub const CAPS_YUV444: u32 = 33;
pub const CAPS_TEN_BIT: u32 = 39;
pub const CAPS_B_REF: u32 = 43;

// Bit fields.
pub const H264_REPEAT_HEADERS: u32 = 1 << 12;
pub const HEVC_FORMAT_MASK: u32 = 0x1f << 9;
pub const HEVC_REPEAT_HEADERS: u32 = 1 << 7;
pub const HEVC_CHROMA_420: u32 = 1 << 9;
pub const HEVC_CHROMA_444: u32 = 3 << 9;
pub const HEVC_TEN_BIT: u32 = 2 << 11;
pub const AV1_FORMAT_MASK: u32 = 3 << 7 | 0x3f << 12;
pub const AV1_REPEAT_HEADERS: u32 = 1 << 5;
pub const AV1_CHROMA_420: u32 = 1 << 7;
pub const AV1_TEN_BIT: u32 = 2 << 12 | 2 << 15;

macro_rules! zeroed {
    ($($t:ty $(= $version:expr)?),* $(,)?) => {
        $(impl Default for $t {
            fn default() -> Self {
                // SAFETY: plain C data for which zero means "default".
                #[allow(unused_mut)]
                let mut this: Self = unsafe { std::mem::zeroed() };
                $(this.version = $version;)?
                this
            }
        })*
    };
}

#[repr(C)]
pub struct CapsParam {
    pub version: u32,
    pub capsToQuery: u32,
    pub reserved: [u32; 62],
}

#[repr(C)]
pub struct CreateBitstreamBuffer {
    pub version: u32,
    pub size: u32,
    pub memoryHeap: u32,
    pub reserved: u32,
    pub bitstreamBuffer: *mut c_void,
    pub bitstreamBufferPtr: *mut c_void,
    pub reserved1: [u32; 58],
    pub reserved2: [*mut c_void; 64],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Qp {
    pub qpInterP: u32,
    pub qpInterB: u32,
    pub qpIntra: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct RcParams {
    pub version: u32,
    pub rateControlMode: u32,
    pub constQP: Qp,
    pub averageBitRate: u32,
    pub maxBitRate: u32,
    pub vbvBufferSize: u32,
    pub vbvInitialDelay: u32,
    /// Look-ahead, adaptive quantisation and quantiser limits.
    pub tools: u32,
    pub minQP: Qp,
    pub maxQP: Qp,
    pub initialRCQP: Qp,
    pub temporallayerIdxMask: u32,
    pub temporalLayerQP: [u8; 8],
    pub targetQuality: u8,
    pub targetQualityLSB: u8,
    pub lookaheadDepth: u16,
    pub lowDelayKeyFrameScale: u8,
    pub qpIndexOffsets: [i8; 3],
    pub qpMapMode: u32,
    pub multiPass: u32,
    pub alphaLayerBitrateRatio: u32,
    pub chromaQPIndexOffsets: [i8; 2],
    pub reserved2: u16,
    pub reserved: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Vui {
    pub overscanInfoPresentFlag: u32,
    pub overscanInfo: u32,
    pub videoSignalTypePresentFlag: u32,
    pub videoFormat: u32,
    pub videoFullRangeFlag: u32,
    pub colourDescriptionPresentFlag: u32,
    pub colourPrimaries: u32,
    pub transferCharacteristics: u32,
    pub colourMatrix: u32,
    pub chromaSampleLocation: [u32; 3],
    pub bitstreamRestrictionFlag: u32,
    pub timing: [u32; 3],
    pub reserved: [u32; 12],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct H264Config {
    pub flags: u32,
    pub level: u32,
    pub idrPeriod: u32,
    pub unused: [u32; 15],
    pub vui: Vui,
    pub ltrNumFrames: u32,
    pub ltrTrustMode: u32,
    pub chromaFormatIDC: u32,
    pub maxTemporalLayers: u32,
    pub useBFramesAsRef: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct HevcConfig {
    pub level: u32,
    pub tier: u32,
    pub minCUSize: u32,
    pub maxCUSize: u32,
    pub flags: u32,
    pub idrPeriod: u32,
    pub unused: [u32; 10],
    pub vui: Vui,
    pub ltrTrustMode: u32,
    pub useBFramesAsRef: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Av1Config {
    pub level: u32,
    pub tier: u32,
    pub minPartSize: u32,
    pub maxPartSize: u32,
    pub flags: u32,
    pub idrPeriod: u32,
    pub unused: [u32; 5],
    pub tileWidths: *mut u32,
    pub tileHeights: *mut u32,
    pub maxTemporalLayersMinus1: u32,
    pub colorPrimaries: u32,
    pub transferCharacteristics: u32,
    pub matrixCoefficients: u32,
    pub colorRange: u32,
    pub chromaSamplePosition: u32,
    pub useBFramesAsRef: u32,
}

/// The unused ends of the members are covered by `size`.
#[repr(C)]
#[derive(Clone, Copy)]
pub union CodecConfig {
    pub h264: H264Config,
    pub hevc: HevcConfig,
    pub av1: Av1Config,
    pub size: [u64; 224],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Config {
    pub version: u32,
    pub profileGUID: GUID,
    pub gopLength: u32,
    pub frameIntervalP: i32,
    pub monoChromeEncoding: u32,
    pub frameFieldMode: u32,
    pub mvPrecision: u32,
    pub rcParams: RcParams,
    pub codec: CodecConfig,
    pub reserved: [u32; 278],
    pub reserved2: [*mut c_void; 64],
}

#[repr(C)]
pub struct PresetConfig {
    pub version: u32,
    pub presetCfg: Config,
    pub reserved1: [u32; 255],
    pub reserved2: [*mut c_void; 64],
}

#[repr(C)]
pub struct InitializeParams {
    pub version: u32,
    pub encodeGUID: GUID,
    pub presetGUID: GUID,
    pub encodeWidth: u32,
    pub encodeHeight: u32,
    pub darWidth: u32,
    pub darHeight: u32,
    pub frameRateNum: u32,
    pub frameRateDen: u32,
    pub enableEncodeAsync: u32,
    pub enablePTD: u32,
    pub flags: u32,
    pub privDataSize: u32,
    pub privData: *mut c_void,
    pub encodeConfig: *mut Config,
    pub maxEncodeWidth: u32,
    pub maxEncodeHeight: u32,
    pub maxMEHintCountsPerBlock: [[u32; 4]; 2],
    pub tuningInfo: u32,
    pub bufferFormat: u32,
    pub reserved: [u32; 287],
    pub reserved2: [*mut c_void; 64],
}

#[repr(C)]
pub struct PicParams {
    pub version: u32,
    pub inputWidth: u32,
    pub inputHeight: u32,
    pub inputPitch: u32,
    pub encodePicFlags: u32,
    pub frameIdx: u32,
    pub inputTimeStamp: u64,
    pub inputDuration: u64,
    pub inputBuffer: *mut c_void,
    pub outputBitstream: *mut c_void,
    pub completionEvent: *mut c_void,
    pub bufferFmt: u32,
    pub pictureStruct: u32,
    pub pictureType: u32,
    pub codecPicParams: [u64; 194],
    pub meHintCountsPerBlock: [[u32; 4]; 2],
    pub meExternalHints: *mut c_void,
    pub reserved1: [u32; 6],
    pub reserved2: [*mut c_void; 2],
    pub qpDeltaMap: *mut i8,
    pub qpDeltaMapSize: u32,
    pub reservedBitFields: u32,
    pub meHintRefPicDist: [u16; 2],
    pub alphaBuffer: *mut c_void,
    pub meExternalSbHints: *mut c_void,
    pub meSbHintsCount: u32,
    pub reserved3: [u32; 285],
    pub reserved4: [*mut c_void; 58],
}

#[repr(C)]
pub struct LockBitstream {
    pub version: u32,
    /// One in the lowest bit returns instead of waiting.
    pub flags: u32,
    pub outputBitstream: *mut c_void,
    pub sliceOffsets: *mut u32,
    pub frameIdx: u32,
    pub hwEncodeStatus: u32,
    pub numSlices: u32,
    pub bitstreamSizeInBytes: u32,
    pub outputTimeStamp: u64,
    pub outputDuration: u64,
    pub bitstreamBufferPtr: *mut c_void,
    pub pictureType: u32,
    pub pictureStruct: u32,
    pub frameAvgQP: u32,
    pub unused: [u32; 21],
    pub reserved1: [u32; 218],
    pub reserved2: [*mut c_void; 64],
}

#[repr(C)]
pub struct MapInputResource {
    pub version: u32,
    pub subResourceIndex: u32,
    pub inputResource: *mut c_void,
    pub registeredResource: *mut c_void,
    pub mappedResource: *mut c_void,
    pub mappedBufferFmt: u32,
    pub reserved1: [u32; 251],
    pub reserved2: [*mut c_void; 63],
}

#[repr(C)]
pub struct RegisterResource {
    pub version: u32,
    /// Zero stands for DirectX.
    pub resourceType: u32,
    pub width: u32,
    pub height: u32,
    pub pitch: u32,
    pub subResourceIndex: u32,
    pub resourceToRegister: *mut c_void,
    pub registeredResource: *mut c_void,
    pub bufferFormat: u32,
    /// Zero stands for an input picture.
    pub bufferUsage: u32,
    pub pInputFencePoint: *mut c_void,
    pub reserved1: [u32; 247],
    pub reserved2: [*mut c_void; 61],
}

#[repr(C)]
pub struct EventParams {
    pub version: u32,
    pub reserved: u32,
    pub completionEvent: *mut c_void,
    pub reserved1: [u32; 254],
    pub reserved2: [*mut c_void; 64],
}

#[repr(C)]
pub struct OpenSessionParams {
    pub version: u32,
    /// Zero stands for DirectX.
    pub deviceType: u32,
    pub device: *mut c_void,
    pub reserved: *mut c_void,
    pub apiVersion: u32,
    pub reserved1: [u32; 253],
    pub reserved2: [*mut c_void; 64],
}

type Session = *mut c_void;
type Unused = *mut c_void;

/// Filled by the driver. Functions that Latch does not call are opaque.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct FunctionList {
    pub version: u32,
    pub reserved: u32,
    pub unused0: [Unused; 7],
    pub getEncodeCaps: Option<unsafe extern "C" fn(Session, GUID, *mut CapsParam, *mut i32) -> i32>,
    pub unused1: [Unused; 3],
    pub initializeEncoder: Option<unsafe extern "C" fn(Session, *mut InitializeParams) -> i32>,
    pub unused2: [Unused; 2],
    pub createBitstreamBuffer:
        Option<unsafe extern "C" fn(Session, *mut CreateBitstreamBuffer) -> i32>,
    pub destroyBitstreamBuffer: Option<unsafe extern "C" fn(Session, *mut c_void) -> i32>,
    pub encodePicture: Option<unsafe extern "C" fn(Session, *mut PicParams) -> i32>,
    pub lockBitstream: Option<unsafe extern "C" fn(Session, *mut LockBitstream) -> i32>,
    pub unlockBitstream: Option<unsafe extern "C" fn(Session, *mut c_void) -> i32>,
    pub unused3: [Unused; 4],
    pub registerAsyncEvent: Option<unsafe extern "C" fn(Session, *mut EventParams) -> i32>,
    pub unregisterAsyncEvent: Option<unsafe extern "C" fn(Session, *mut EventParams) -> i32>,
    pub mapInputResource: Option<unsafe extern "C" fn(Session, *mut MapInputResource) -> i32>,
    pub unmapInputResource: Option<unsafe extern "C" fn(Session, *mut c_void) -> i32>,
    pub destroyEncoder: Option<unsafe extern "C" fn(Session) -> i32>,
    pub unused4: Unused,
    pub openEncodeSessionEx:
        Option<unsafe extern "C" fn(*mut OpenSessionParams, *mut Session) -> i32>,
    pub registerResource: Option<unsafe extern "C" fn(Session, *mut RegisterResource) -> i32>,
    pub unregisterResource: Option<unsafe extern "C" fn(Session, *mut c_void) -> i32>,
    pub unused5: [Unused; 5],
    pub getLastErrorString: Option<unsafe extern "C" fn(Session) -> *const c_char>,
    pub unused6: Unused,
    pub getEncodePresetConfigEx:
        Option<unsafe extern "C" fn(Session, GUID, GUID, u32, *mut PresetConfig) -> i32>,
    pub unused7: [Unused; 278],
}

zeroed!(
    RcParams,
    CapsParam = version(1),
    CreateBitstreamBuffer = version(1),
    Config = versionx(8),
    PresetConfig = versionx(4),
    InitializeParams = versionx(5),
    PicParams = versionx(6),
    LockBitstream = version(2),
    MapInputResource = version(4),
    RegisterResource = version(4),
    EventParams = version(1),
    OpenSessionParams = version(1),
    FunctionList = version(2),
);

/// Loads the driver's library and asks for its functions. The library stays
/// loaded, like the rest of the driver.
///
/// # Safety
/// Loads code from the system folder.
pub unsafe fn load() -> Result<FunctionList, String> {
    use windows::{
        Win32::System::LibraryLoader::{
            GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
        },
        core::{s, w},
    };
    let library = LoadLibraryExW(w!("nvEncodeAPI64.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)
        .map_err(|e| format!("nvEncodeAPI64.dll: {e}"))?;
    let missing = || "nvEncodeAPI64.dll is incomplete".to_string();
    let supported =
        GetProcAddress(library, s!("NvEncodeAPIGetMaxSupportedVersion")).ok_or_else(missing)?;
    let create = GetProcAddress(library, s!("NvEncodeAPICreateInstance")).ok_or_else(missing)?;
    type Symbol = unsafe extern "system" fn() -> isize;
    let supported = std::mem::transmute::<Symbol, unsafe extern "C" fn(*mut u32) -> i32>(supported);
    let create =
        std::mem::transmute::<Symbol, unsafe extern "C" fn(*mut FunctionList) -> i32>(create);
    let mut newest = 0;
    let status = supported(&mut newest);
    if status != SUCCESS || newest < DRIVER_VERSION {
        return Err(format!("the NVIDIA driver is too old, it offers NVENC {}", newest >> 4));
    }
    let mut list = FunctionList::default();
    match create(&mut list) {
        SUCCESS => Ok(list),
        status => Err(format!("NvEncodeAPICreateInstance failed with status {status}")),
    }
}

const _: () = {
    assert!(size_of::<CapsParam>() == 256);
    assert!(size_of::<CreateBitstreamBuffer>() == 776);
    assert!(offset_of!(CreateBitstreamBuffer, bitstreamBuffer) == 16);
    assert!(size_of::<RcParams>() == 128);
    assert!(offset_of!(RcParams, constQP) == 8);
    assert!(offset_of!(RcParams, tools) == 36);
    assert!(offset_of!(RcParams, targetQuality) == 88);
    assert!(offset_of!(RcParams, multiPass) == 100);
    assert!(size_of::<Vui>() == 112);
    assert!(offset_of!(Vui, videoSignalTypePresentFlag) == 8);
    assert!(offset_of!(Vui, colourMatrix) == 32);
    assert!(offset_of!(H264Config, idrPeriod) == 8);
    assert!(offset_of!(H264Config, vui) == 72);
    assert!(offset_of!(H264Config, chromaFormatIDC) == 192);
    assert!(offset_of!(H264Config, useBFramesAsRef) == 200);
    assert!(offset_of!(HevcConfig, flags) == 16);
    assert!(offset_of!(HevcConfig, idrPeriod) == 20);
    assert!(offset_of!(HevcConfig, vui) == 64);
    assert!(offset_of!(HevcConfig, useBFramesAsRef) == 180);
    assert!(offset_of!(Av1Config, flags) == 16);
    assert!(offset_of!(Av1Config, idrPeriod) == 20);
    assert!(offset_of!(Av1Config, tileWidths) == 48);
    assert!(offset_of!(Av1Config, colorPrimaries) == 68);
    assert!(offset_of!(Av1Config, colorRange) == 80);
    assert!(offset_of!(Av1Config, useBFramesAsRef) == 88);
    assert!(size_of::<CodecConfig>() == 1792);
    assert!(size_of::<Config>() == 3584);
    assert!(offset_of!(Config, gopLength) == 20);
    assert!(offset_of!(Config, rcParams) == 40);
    assert!(offset_of!(Config, codec) == 168);
    assert!(size_of::<PresetConfig>() == 5128);
    assert!(offset_of!(PresetConfig, presetCfg) == 8);
    assert!(size_of::<InitializeParams>() == 1808);
    assert!(offset_of!(InitializeParams, encodeWidth) == 36);
    assert!(offset_of!(InitializeParams, enableEncodeAsync) == 60);
    assert!(offset_of!(InitializeParams, encodeConfig) == 88);
    assert!(offset_of!(InitializeParams, tuningInfo) == 136);
    assert!(size_of::<PicParams>() == 3360);
    assert!(offset_of!(PicParams, inputTimeStamp) == 24);
    assert!(offset_of!(PicParams, completionEvent) == 56);
    assert!(offset_of!(PicParams, pictureStruct) == 68);
    assert!(offset_of!(PicParams, codecPicParams) == 80);
    assert!(offset_of!(PicParams, qpDeltaMap) == 1712);
    assert!(size_of::<LockBitstream>() == 1544);
    assert!(offset_of!(LockBitstream, bitstreamSizeInBytes) == 36);
    assert!(offset_of!(LockBitstream, outputTimeStamp) == 40);
    assert!(offset_of!(LockBitstream, bitstreamBufferPtr) == 56);
    assert!(offset_of!(LockBitstream, pictureType) == 64);
    assert!(offset_of!(LockBitstream, reserved1) == 160);
    assert!(size_of::<MapInputResource>() == 1544);
    assert!(offset_of!(MapInputResource, mappedResource) == 24);
    assert!(size_of::<RegisterResource>() == 1536);
    assert!(offset_of!(RegisterResource, resourceToRegister) == 24);
    assert!(offset_of!(RegisterResource, bufferFormat) == 40);
    assert!(size_of::<EventParams>() == 1544);
    assert!(offset_of!(EventParams, completionEvent) == 8);
    assert!(size_of::<OpenSessionParams>() == 1552);
    assert!(offset_of!(OpenSessionParams, apiVersion) == 24);
    assert!(size_of::<FunctionList>() == 2552);
    assert!(offset_of!(FunctionList, getEncodeCaps) == 64);
    assert!(offset_of!(FunctionList, initializeEncoder) == 96);
    assert!(offset_of!(FunctionList, createBitstreamBuffer) == 120);
    assert!(offset_of!(FunctionList, encodePicture) == 136);
    assert!(offset_of!(FunctionList, unlockBitstream) == 152);
    assert!(offset_of!(FunctionList, registerAsyncEvent) == 192);
    assert!(offset_of!(FunctionList, unmapInputResource) == 216);
    assert!(offset_of!(FunctionList, destroyEncoder) == 224);
    assert!(offset_of!(FunctionList, openEncodeSessionEx) == 240);
    assert!(offset_of!(FunctionList, unregisterResource) == 256);
    assert!(offset_of!(FunctionList, getLastErrorString) == 304);
    assert!(offset_of!(FunctionList, getEncodePresetConfigEx) == 320);
};
