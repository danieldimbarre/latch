//! Hand-written bindings for the small part of the Intel VPL API that Latch
//! uses. Calling the driver's runtime directly avoids shipping the dispatcher
//! and needs neither CMake nor libclang to build.
//!
//! The headers use 4 byte packing for some structures. The assertions below
//! hold the values that a C compiler gives for the official headers, API 2.17.

#![allow(non_snake_case)]

use std::{
    ffi::c_void,
    mem::{offset_of, size_of},
};

pub type Session = *mut c_void;
pub type SyncPoint = *mut c_void;

macro_rules! zeroed {
    ($($t:ty),* $(,)?) => {
        $(impl Default for $t {
            fn default() -> Self {
                // SAFETY: plain C data for which zero means "default".
                unsafe { std::mem::zeroed() }
            }
        })*
    };
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct FrameInfo {
    pub reserved: [u32; 4],
    pub ChannelId: u16,
    pub BitDepthLuma: u16,
    pub BitDepthChroma: u16,
    pub Shift: u16,
    pub FrameId: [u16; 4],
    pub FourCC: u32,
    pub Width: u16,
    pub Height: u16,
    pub CropX: u16,
    pub CropY: u16,
    pub CropW: u16,
    pub CropH: u16,
    pub FrameRateExtN: u32,
    pub FrameRateExtD: u32,
    pub reserved3: u16,
    pub AspectRatioW: u16,
    pub AspectRatioH: u16,
    pub PicStruct: u16,
    pub ChromaFormat: u16,
    pub reserved2: u16,
}

#[repr(C)]
pub struct FrameData {
    pub ExtParam: *mut *mut ExtBuffer,
    pub NumExtParam: u16,
    pub reserved: [u16; 9],
    pub MemType: u16,
    pub PitchHigh: u16,
    pub TimeStamp: u64,
    pub FrameOrder: u32,
    pub Locked: u16,
    pub Pitch: u16,
    pub Y: *mut u8,
    pub UV: *mut u8,
    pub V: *mut u8,
    pub A: *mut u8,
    pub MemId: *mut c_void,
    pub Corrupted: u16,
    pub DataFlag: u16,
}

#[repr(C)]
pub struct FrameSurface1 {
    pub FrameInterface: *mut c_void,
    pub Version: u16,
    pub reserved1: [u16; 3],
    pub Info: FrameInfo,
    pub Data: FrameData,
}

/// `QPI`, `QPP` and `QPB` share storage with bitrate fields of other rate
/// control methods.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct InfoMFX {
    pub reserved: [u32; 7],
    pub LowPower: u16,
    pub BRCParamMultiplier: u16,
    pub FrameInfo: FrameInfo,
    pub CodecId: u32,
    pub CodecProfile: u16,
    pub CodecLevel: u16,
    pub NumThread: u16,
    pub TargetUsage: u16,
    pub GopPicSize: u16,
    pub GopRefDist: u16,
    pub GopOptFlag: u16,
    pub IdrInterval: u16,
    pub RateControlMethod: u16,
    pub QPI: u16,
    pub BufferSizeInKB: u16,
    pub QPP: u16,
    pub QPB: u16,
    pub NumSlice: u16,
    pub NumRefFrame: u16,
    pub EncodedOrder: u16,
}

#[repr(C)]
pub struct VideoParam {
    pub AllocId: u32,
    pub reserved: [u32; 2],
    pub reserved3: u16,
    pub AsyncDepth: u16,
    pub mfx: InfoMFX,
    pub vpp_tail: [u32; 8],
    pub Protected: u16,
    pub IOPattern: u16,
    pub ExtParam: *mut *mut ExtBuffer,
    pub NumExtParam: u16,
    pub reserved2: u16,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ExtBuffer {
    pub BufferId: u32,
    pub BufferSz: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CodingOption2 {
    pub Header: ExtBuffer,
    pub head: [u16; 3],
    pub MaxFrameSize: u32,
    pub MaxSliceSize: u32,
    pub mid: [u16; 6],
    pub BRefType: u16,
    pub tail: [u16; 15],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CodingOption3 {
    pub Header: ExtBuffer,
    pub head: [u16; 23],
    pub ScenarioInfo: u16,
    pub tail: [u16; 228],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VideoSignalInfo {
    pub Header: ExtBuffer,
    pub VideoFormat: u16,
    pub VideoFullRange: u16,
    pub ColourDescriptionPresent: u16,
    pub ColourPrimaries: u16,
    pub TransferCharacteristics: u16,
    pub MatrixCoefficients: u16,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Av1BitstreamParam {
    pub Header: ExtBuffer,
    pub WriteIVFHeaders: u16,
    pub reserved: [u16; 31],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Av1ScreenContentTools {
    pub Header: ExtBuffer,
    pub Palette: u16,
    pub IntraBlockCopy: u16,
    pub reserved: [u16; 10],
}

#[repr(C)]
pub struct EncodeCtrl {
    pub Header: ExtBuffer,
    pub reserved: [u32; 4],
    pub reserved1: u16,
    pub MfxNalUnitType: u16,
    pub SkipFrame: u16,
    pub QP: u16,
    pub FrameType: u16,
    pub NumExtParam: u16,
    pub NumPayload: u16,
    pub reserved2: u16,
    pub ExtParam: *mut *mut ExtBuffer,
    pub Payload: *mut c_void,
}

#[repr(C)]
pub struct Bitstream {
    pub reserved: [u32; 6],
    pub DecodeTimeStamp: i64,
    pub TimeStamp: u64,
    pub Data: *mut u8,
    pub DataOffset: u32,
    pub DataLength: u32,
    pub MaxLength: u32,
    pub PicStruct: u16,
    pub FrameType: u16,
    pub DataFlag: u16,
    pub reserved2: u16,
}

#[repr(C)]
pub struct InitializationParam {
    pub AccelerationMode: u32,
    pub reserved: [u16; 3],
    pub NumExtParam: u16,
    pub ExtParam: *mut *mut ExtBuffer,
    pub VendorImplID: u32,
    pub reserved2: [u32; 3],
}

#[repr(C)]
pub struct FrameAllocRequest {
    pub AllocId: u32,
    pub reserved3: [u32; 3],
    pub Info: FrameInfo,
    pub Type: u16,
    pub NumFrameMin: u16,
    pub NumFrameSuggested: u16,
    pub reserved2: u16,
}

#[repr(C)]
pub struct FrameAllocResponse {
    pub AllocId: u32,
    pub reserved: [u32; 3],
    pub mids: *mut *mut c_void,
    pub NumFrameActual: u16,
    pub reserved2: u16,
}

#[repr(C)]
pub struct HandlePair {
    pub first: *mut c_void,
    pub second: *mut c_void,
}

#[repr(C)]
pub struct FrameAllocator {
    pub reserved: [u32; 4],
    pub pthis: *mut c_void,
    pub Alloc:
        unsafe extern "C" fn(*mut c_void, *mut FrameAllocRequest, *mut FrameAllocResponse) -> i32,
    pub Lock: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut FrameData) -> i32,
    pub Unlock: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut FrameData) -> i32,
    pub GetHDL: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut *mut c_void) -> i32,
    pub Free: unsafe extern "C" fn(*mut c_void, *mut FrameAllocResponse) -> i32,
}

zeroed!(
    FrameInfo,
    FrameData,
    FrameSurface1,
    InfoMFX,
    VideoParam,
    CodingOption2,
    CodingOption3,
    VideoSignalInfo,
    Av1BitstreamParam,
    Av1ScreenContentTools,
    EncodeCtrl,
    Bitstream,
    InitializationParam,
    FrameAllocRequest,
);

const _: () = {
    assert!(size_of::<FrameInfo>() == 68);
    assert!(offset_of!(FrameInfo, FourCC) == 32);
    assert!(offset_of!(FrameInfo, FrameRateExtN) == 48);
    assert!(offset_of!(FrameInfo, ChromaFormat) == 64);
    assert!(size_of::<FrameData>() == 96);
    assert!(offset_of!(FrameData, TimeStamp) == 32);
    assert!(offset_of!(FrameData, Locked) == 44);
    assert!(offset_of!(FrameData, MemId) == 80);
    assert!(size_of::<FrameSurface1>() == 184);
    assert!(offset_of!(FrameSurface1, Info) == 16);
    assert!(offset_of!(FrameSurface1, Data) == 88);
    assert!(size_of::<InfoMFX>() == 136);
    assert!(offset_of!(InfoMFX, CodecId) == 100);
    assert!(offset_of!(InfoMFX, TargetUsage) == 110);
    assert!(offset_of!(InfoMFX, QPI) == 122);
    assert!(offset_of!(InfoMFX, EncodedOrder) == 134);
    assert!(size_of::<VideoParam>() == 208);
    assert!(offset_of!(VideoParam, mfx) == 16);
    assert!(offset_of!(VideoParam, IOPattern) == 186);
    assert!(offset_of!(VideoParam, ExtParam) == 192);
    assert!(size_of::<CodingOption2>() == 68);
    assert!(offset_of!(CodingOption2, BRefType) == 36);
    assert!(size_of::<CodingOption3>() == 512);
    assert!(offset_of!(CodingOption3, ScenarioInfo) == 54);
    assert!(size_of::<VideoSignalInfo>() == 20);
    assert!(size_of::<Av1BitstreamParam>() == 72);
    assert!(size_of::<Av1ScreenContentTools>() == 32);
    assert!(size_of::<EncodeCtrl>() == 56);
    assert!(offset_of!(EncodeCtrl, FrameType) == 32);
    assert!(size_of::<Bitstream>() == 72);
    assert!(offset_of!(Bitstream, Data) == 40);
    assert!(offset_of!(Bitstream, FrameType) == 62);
    assert!(size_of::<InitializationParam>() == 40);
    assert!(offset_of!(InitializationParam, VendorImplID) == 24);
    assert!(size_of::<FrameAllocator>() == 64);
    assert!(offset_of!(FrameAllocator, GetHDL) == 48);
    assert!(size_of::<FrameAllocRequest>() == 92);
    assert!(size_of::<FrameAllocResponse>() == 32);
};

pub const fn fourcc(code: &[u8; 4]) -> u32 {
    u32::from_le_bytes(*code)
}

pub const ON: u16 = 0x10;
pub const OFF: u16 = 0x20;
pub const ACCEL_MODE_D3D11: u32 = 0x300;
pub const HANDLE_D3D11_DEVICE: u32 = 3;
pub const IOPATTERN_IN_VIDEO_MEMORY: u16 = 1;
pub const IOPATTERN_OUT_SYSTEM_MEMORY: u16 = 0x20;
pub const RATECONTROL_CQP: u16 = 3;
pub const B_REF_PYRAMID: u16 = 2;
pub const SCENARIO_GAME_STREAMING: u16 = 7;
pub const FRAMETYPE_IDR: u16 = 0x80;
/// An intra picture that others refer to and that resets the decoder.
pub const FRAMETYPE_KEY: u16 = FRAMETYPE_IDR | 0x40 | 0x01;

pub const ERR_UNSUPPORTED: i32 = -3;
pub const ERR_MORE_DATA: i32 = -10;
pub const ERR_MORE_SURFACE: i32 = -11;
pub const ERR_DEVICE_LOST: i32 = -13;
pub const ERR_DEVICE_FAILED: i32 = -17;
pub const ERR_GPU_HANG: i32 = -21;
pub const WRN_DEVICE_BUSY: i32 = 2;

macro_rules! runtime {
    ($($name:ident: fn($($arg:ty),*)),* $(,)?) => {
        /// Entry points of the loaded runtime. The library is never unloaded
        /// because it owns worker threads.
        #[derive(Clone, Copy)]
        pub struct Runtime {
            $(pub $name: unsafe extern "C" fn($($arg),*) -> i32,)*
        }

        impl Runtime {
            /// # Safety
            /// `path` must name an Intel VPL runtime.
            pub unsafe fn load(path: &str) -> Result<Self, String> {
                use windows::{
                    Win32::System::LibraryLoader::{
                        GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW,
                    },
                    core::{HSTRING, PCSTR},
                };
                let library =
                    LoadLibraryExW(&HSTRING::from(path), None, LOAD_WITH_ALTERED_SEARCH_PATH)
                        .map_err(|e| format!("{path}: {e}"))?;
                Ok(Self {
                    $($name: {
                        let symbol = concat!(stringify!($name), "\0");
                        let address = GetProcAddress(library, PCSTR(symbol.as_ptr()))
                            .ok_or_else(|| format!("{path} lacks {}", stringify!($name)))?;
                        std::mem::transmute::<
                            unsafe extern "system" fn() -> isize,
                            unsafe extern "C" fn($($arg),*) -> i32,
                        >(address)
                    },)*
                })
            }
        }
    };
}

runtime! {
    MFXInitialize: fn(InitializationParam, *mut Session),
    MFXClose: fn(Session),
    MFXVideoCORE_SetHandle: fn(Session, u32, *mut c_void),
    MFXVideoCORE_SetFrameAllocator: fn(Session, *mut FrameAllocator),
    MFXVideoCORE_SyncOperation: fn(Session, SyncPoint, u32),
    MFXVideoENCODE_Query: fn(Session, *mut VideoParam, *mut VideoParam),
    MFXVideoENCODE_Init: fn(Session, *mut VideoParam),
    MFXVideoENCODE_GetVideoParam: fn(Session, *mut VideoParam),
    MFXVideoENCODE_Close: fn(Session),
    MFXVideoENCODE_EncodeFrameAsync: fn(
        Session, *mut c_void, *mut FrameSurface1, *mut Bitstream, *mut SyncPoint
    ),
    MFXVideoDECODE_DecodeHeader: fn(Session, *mut Bitstream, *mut VideoParam),
    MFXVideoDECODE_QueryIOSurf: fn(Session, *mut VideoParam, *mut FrameAllocRequest),
    MFXVideoDECODE_Init: fn(Session, *mut VideoParam),
    MFXVideoDECODE_Close: fn(Session),
    MFXVideoDECODE_DecodeFrameAsync: fn(
        Session, *mut Bitstream, *mut FrameSurface1, *mut *mut FrameSurface1, *mut SyncPoint
    ),
}
