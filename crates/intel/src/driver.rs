//! The calls into the video driver. Intel does not document them. The
//! structures follow the public driver for Linux and were compared with what
//! oneVPL sends on Windows.

use std::{ffi::c_void, mem::size_of, ptr};

use windows::{
    Win32::{
        Foundation::HANDLE,
        Graphics::{Direct3D11::*, Dxgi::Common::DXGI_FORMAT_NV12},
    },
    core::{GUID, Interface},
};

use crate::{
    Config, Error,
    headers::{Frame, PICTURE_BYTES, SEQUENCE_BYTES, SLICE_BYTES, Stream},
    order::TEXTURES,
};

const HEVC: GUID = GUID::from_u128(0xb8b28e0c_ecab_4217_8c82_eaaa9755aaf0);
const HEVC_10: GUID = GUID::from_u128(0x8732ecfd_9747_4897_b42a_e534f9ff2b7a);
const HEVC_444: GUID = GUID::from_u128(0x87b2ae39_c9a5_4c53_86b8_a52d7edba488);
const HEVC_444_10: GUID = GUID::from_u128(0x10e19ac8_bf39_4443_bec3_1b0cbfe4c7aa);
const NO_ENCRYPTION: GUID = GUID::from_u128(0x1b81bed0_a0c7_11d3_b984_00c04f2e73c5);
/// Says that this decoder is really an encoder.
const ENCODE: u16 = 4;

/// Functions of the driver.
const REGISTER_EVENT: u32 = 0x11;
const EXECUTE: u32 = 0x102;
const COUNTS: u32 = 0x104;
const LISTS: u32 = 0x105;
const STATUS: u32 = 0x121;

/// Kinds of parameters.
const SEQUENCE: u32 = 0;
const PICTURE: u32 = 1;
const SLICE: u32 = 2;
const SCALING: u32 = 3;
const DATA: u32 = 4;
const HEADER: u32 = 16;
const SLICE_HEADER: u32 = 17;

/// One parameter of a frame.
#[repr(C)]
#[derive(Clone, Copy)]
struct Entry {
    data: *const c_void,
    kind: u32,
    zero: u32,
    size: u32,
    /// Only for the picture.
    places: *const Places,
}

/// Where the textures are in the list of resources.
#[repr(C)]
struct Places {
    input: u32,
    input_slice: u32,
    rebuilt: u32,
    rebuilt_slice: u32,
}

/// A header that the driver puts in front of the slice.
#[repr(C)]
struct Packed {
    data: *const u8,
    bytes: u32,
    /// In bits for the slice, in bytes for all others.
    length: u32,
    offset: u32,
    /// Bytes at the start where nothing has to be escaped.
    skip: u32,
    zero: [u32; 2],
}

#[repr(C)]
struct Execute {
    count: u32,
    zero: u32,
    list: *const Entry,
    zeros: [u64; 2],
}

/// An event that is set when the next frame is finished.
#[repr(C)]
struct Register {
    kind: u32,
    zero: u32,
    event: HANDLE,
}

/// A kind of parameter as the driver describes it.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Kind {
    kind: u32,
    format: u32,
    width: u16,
    height: u16,
    flags: u32,
}

#[repr(C)]
struct Lists {
    format_bytes: u32,
    kind_bytes: u32,
    formats: *mut u32,
    kinds: *mut Kind,
}

/// What the driver tells about a finished frame.
#[repr(C)]
#[derive(Clone, Copy)]
struct Status {
    number: u32,
    picture: [u8; 2],
    /// 0 if the frame is finished, 1 if not, 2 if this entry is empty.
    state: u8,
    pad: u8,
    zero: u32,
    size: u32,
    rest: [u32; 36],
}

impl Status {
    const EMPTY: Self =
        Self { number: 0, picture: [0; 2], state: 2, pad: 0, zero: 0, size: 0, rest: [0; 36] };
}

const _: () = {
    assert!(size_of::<Entry>() == 32);
    assert!(size_of::<Packed>() == 32);
    assert!(size_of::<Execute>() == 32);
    assert!(size_of::<Kind>() == 16);
    assert!(size_of::<Status>() == 160);
};

pub struct Driver {
    context: ID3D11VideoContext,
    /// The encoder. To Direct3D it is a decoder.
    decoder: ID3D11VideoDecoder,
}

impl Driver {
    pub unsafe fn new(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        config: &Config,
    ) -> Result<Self, Error> {
        let guid = match (config.full_colour, config.ten_bit) {
            (false, false) => HEVC,
            (false, true) => HEVC_10,
            (true, false) => HEVC_444,
            (true, true) => HEVC_444_10,
        };
        let (width, height) = config.coded();
        let desc = D3D11_VIDEO_DECODER_DESC {
            Guid: guid,
            SampleWidth: width,
            SampleHeight: height,
            OutputFormat: DXGI_FORMAT_NV12,
        };
        let options = D3D11_VIDEO_DECODER_CONFIG {
            guidConfigBitstreamEncryption: NO_ENCRYPTION,
            ConfigDecoderSpecific: ENCODE,
            ..Default::default()
        };
        let decoder = device.cast::<ID3D11VideoDevice>()?.CreateVideoDecoder(&desc, &options)?;
        let this = Self { context: context.cast()?, decoder };
        this.compare()?;
        Ok(this)
    }

    /// Whether the driver expects the structures of this library.
    unsafe fn compare(&self) -> Result<(), Error> {
        let mut counts = [0u8; 2];
        self.call("counts", COUNTS, None::<&()>, &mut counts, &[])?;
        let mut formats = vec![0; counts[0] as usize];
        let mut kinds = vec![Kind::default(); counts[1] as usize];
        let mut lists = [Lists {
            format_bytes: size_of_val(&formats[..]) as u32,
            kind_bytes: size_of_val(&kinds[..]) as u32,
            formats: formats.as_mut_ptr(),
            kinds: kinds.as_mut_ptr(),
        }];
        self.call("lists", LISTS, None::<&()>, &mut lists, &[])?;
        for (kind, size) in [
            (SEQUENCE, SEQUENCE_BYTES),
            (PICTURE, PICTURE_BYTES),
            (SLICE, SLICE_BYTES),
            (HEADER, size_of::<Packed>()),
            (SLICE_HEADER, size_of::<Packed>()),
        ] {
            let found = kinds.iter().find(|k| k.kind == kind).map_or(0, |k| k.width as usize);
            if found != size {
                return Err(Error::Unknown(format!("parameter {kind} has {found} bytes")));
            }
        }
        Ok(())
    }

    /// Starts a frame. The resources are the output buffer, the input and the
    /// textures for rebuilt pictures. `event` is set when it is finished.
    pub unsafe fn encode(
        &self,
        stream: &Stream,
        frame: &Frame,
        texture: u8,
        resources: &[*mut c_void; 2 + TEXTURES],
        event: HANDLE,
    ) -> Result<(), Error> {
        let pack = |header: &Vec<u8>, length| Packed {
            data: header.as_ptr(),
            bytes: header.len() as u32,
            length,
            offset: 0,
            skip: 4,
            zero: [0; 2],
        };
        let sets = stream.sets.iter().filter(|_| frame.key);
        let mut packed: Vec<_> = sets.map(|set| pack(set, set.len() as u32)).collect();
        packed.push(pack(&frame.header, frame.bits));

        let entry = |data: *const c_void, kind, size: usize| Entry {
            data,
            kind,
            zero: 0,
            size: size as u32,
            places: ptr::null(),
        };
        let places =
            Places { input: 1, input_slice: 0, rebuilt: 2 + texture as u32, rebuilt_slice: 0 };
        let zero = 0u32;
        let mut list = Vec::with_capacity(9);
        list.extend([
            entry(stream.sequence.as_ptr().cast(), SEQUENCE, stream.sequence.len()),
            Entry {
                places: &places,
                ..entry(frame.picture.as_ptr().cast(), PICTURE, frame.picture.len())
            },
            entry(frame.slice.as_ptr().cast(), SLICE, frame.slice.len()),
            entry((&raw const zero).cast(), DATA, size_of_val(&zero)),
            entry(stream.scaling.as_ptr().cast(), SCALING, stream.scaling.len()),
        ]);
        list.extend(packed.iter().enumerate().map(|(i, header)| {
            let kind = if i + 1 == packed.len() { SLICE_HEADER } else { HEADER };
            entry((&raw const *header).cast(), kind, size_of::<Packed>())
        }));
        let execute =
            Execute { count: list.len() as u32, zero: 0, list: list.as_ptr(), zeros: [0; 2] };

        let register = Register { kind: 3, zero: 0, event };
        self.call("event", REGISTER_EVENT, Some(&register), &mut [(); 0], &[])?;
        self.call("execute", EXECUTE, Some(&execute), &mut [(); 0], resources)?;
        self.context.DecoderEndFrame(&self.decoder)?;
        Ok(())
    }

    /// The numbers and sizes of the frames that were finished since the last
    /// time. The driver keeps them until somebody asks.
    pub unsafe fn finished(&self, most: usize) -> Result<Vec<(u32, u32)>, Error> {
        let mut out = vec![Status::EMPTY; most];
        let question = [0u32, size_of::<Status>() as u32, 0, 0];
        self.call("status", STATUS, Some(&question), &mut out, &[])?;
        let done = out.iter().filter(|s| s.state == 0 && s.number != 0);
        Ok(done.map(|s| (s.number, s.size)).collect())
    }

    unsafe fn call<I, O>(
        &self,
        call: &'static str,
        function: u32,
        input: Option<&I>,
        output: &mut [O],
        resources: &[*mut c_void],
    ) -> Result<(), Error> {
        let bytes = size_of_val(output) as u32;
        let extension = D3D11_VIDEO_DECODER_EXTENSION {
            Function: function,
            pPrivateInputData: input.map_or(ptr::null_mut(), |i| ptr::from_ref(i) as *mut c_void),
            PrivateInputDataSize: input.map_or(0, |_| size_of::<I>() as u32),
            pPrivateOutputData: if bytes == 0 {
                ptr::null_mut()
            } else {
                output.as_mut_ptr().cast()
            },
            PrivateOutputDataSize: bytes,
            ResourceCount: resources.len() as u32,
            // An optional interface is a pointer to it.
            ppResourceList: if resources.is_empty() {
                ptr::null_mut()
            } else {
                resources.as_ptr() as *mut Option<ID3D11Resource>
            },
        };
        // An HRESULT, though the header says otherwise.
        match self.context.DecoderExtension(&self.decoder, &extension) {
            0 => Ok(()),
            status => Err(Error::Refused { call, status }),
        }
    }
}
