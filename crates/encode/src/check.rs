//! Checks that the stream of an Intel encoder shows the right pictures.
//!
//! [`Backend::Intel`] uses calls that nobody documents, so a new driver may
//! change what they mean without reporting an error. This encodes a short film,
//! decodes it with oneVPL and compares every block of every frame.

use std::{ptr, slice, thread::sleep, time::Duration};

use latch_core::media::{TICKS_PER_SECOND, VideoCodec};
use windows::Win32::Graphics::{
    Direct3D11::{D3D11_BOX, ID3D11Device},
    Dxgi::Common::*,
};

use crate::{
    Backend, Error, GOP_SECONDS, Settings,
    vpl::{check as called, locked, runtime_path},
    vpl_sys::{self as sys, *},
};

/// Enough for frames with three references in both groups.
const FRAMES: usize = 24;
/// The second key frame comes in the middle of a round.
const SECOND_KEY: usize = 13;
/// Blocks are compared one by one, because a mean hides a single broken one.
const BLOCK: usize = 64;
/// Mean squared error of a block that is still right. The coarsest quality stays
/// at half of it, and a block of the frame before is far above.
const LIMIT: f64 = 60.0;
/// Change of the mean brightness or colour of a block that is still right. What
/// encoding changes evens out to less than two. A driver that takes the colours of
/// the screen for others changes some blocks by more than four, and most of these
/// mistakes stay below [`LIMIT`].
const SHIFT: f64 = 2.5;

/// Brightness and both colours, in the limited range of videos.
type Pixel = [u8; 3];

/// One large picture that the frames slide over.
struct Film {
    width: usize,
    height: usize,
    stride: usize,
    pixels: Vec<Pixel>,
}

impl Film {
    /// How far it moves with every frame. Even, because the usual formats have
    /// one colour for four pixels.
    const STEP: (usize, usize) = (6, 2);

    fn new(width: usize, height: usize) -> Self {
        let stride = width + FRAMES * Self::STEP.0;
        // Every colour here also exists in BGRA.
        let pixel = |x: usize, y: usize| {
            let tile = (x / 40 * 7 + y / 32 * 5) % 11;
            let luma = 56 + tile * 10 + (x + y) % 32;
            [luma, 108 + tile * 4, 156 - (x / 80 + y / 64) % 7 * 8].map(|v| v as u8)
        };
        let rows = 0..height + FRAMES * Self::STEP.1;
        let pixels = rows.flat_map(|y| (0..stride).map(move |x| pixel(x, y))).collect();
        Self { width, height, stride, pixels }
    }

    fn row(&self, n: usize, y: usize) -> &[Pixel] {
        let left = FRAMES - n;
        let start = (y + left * Self::STEP.1) * self.stride + left * Self::STEP.0;
        &self.pixels[start..][..self.width]
    }

    /// Frame `n` as an encoder reads it, and its bytes per row.
    fn frame(&self, n: usize, format: DXGI_FORMAT) -> (Vec<u8>, usize) {
        let rows = || (0..self.height).map(|y| self.row(n, y));
        let packed = |pack: fn(&Pixel) -> [u8; 4]| {
            let pixels: Vec<_> = rows().flatten().map(pack).collect();
            (pixels.into_flattened(), self.width * 4)
        };
        let planes = || {
            let colours = rows().step_by(2).flat_map(|row| row.iter().step_by(2));
            rows().flatten().map(|p| p[0]).chain(colours.flat_map(|p| [p[1], p[2]]))
        };
        match format {
            DXGI_FORMAT_NV12 => (planes().collect(), self.width),
            DXGI_FORMAT_P010 => {
                let wide: Vec<_> = planes().map(|v| [0, v]).collect();
                (wide.into_flattened(), self.width * 2)
            }
            DXGI_FORMAT_AYUV => packed(|&[y, u, v]| [v, u, y, 255]),
            DXGI_FORMAT_Y410 => packed(|p| {
                let [y, u, v] = p.map(|v| (v as u32) << 2);
                (3 << 30 | v << 20 | y << 10 | u).to_le_bytes()
            }),
            _ => packed(|&[y, u, v]| {
                let y = (y as f32 - 16.0) * 255.0 / 219.0;
                let [u, v] = [u, v].map(|c| (c as f32 - 128.0) * 255.0 / 224.0);
                let [b, g, r] = [y + 1.8556 * u, y - 0.1873 * u - 0.4681 * v, y + 1.5748 * v]
                    .map(|c| (c + 0.5) as u8);
                [b, g, r, 255]
            }),
        }
    }
}

/// Encodes the film. Returns the stream with start codes.
fn encode(
    backend: Backend,
    device: &ID3D11Device,
    settings: &Settings,
    film: &Film,
) -> Result<Vec<u8>, Error> {
    let mut encoder = backend.open(device, settings)?;
    // SAFETY: a plain query.
    let context = unsafe { device.GetImmediateContext()? };
    let mut samples = Vec::new();
    for n in 0..FRAMES {
        let Some(surface) = encoder.free_surface() else {
            return Err(wrong("the encoder keeps every surface".into()));
        };
        let texture = encoder.surfaces()[surface].clone();
        let (picture, pitch) = film.frame(n, encoder.input_format());
        // Surfaces may be taller than the picture.
        let (right, bottom) = (settings.width, settings.height);
        let part = D3D11_BOX { left: 0, top: 0, front: 0, right, bottom, back: 1 };
        // SAFETY: the picture has the size and the layout of this part.
        unsafe {
            let data = picture.as_ptr().cast();
            context.UpdateSubresource(&texture, 0, Some(&part), data, pitch as u32, 0);
        }
        // Key frames come after a while and not after a number of frames.
        let skipped = if n < SECOND_KEY { 0 } else { GOP_SECONDS as i64 * TICKS_PER_SECOND };
        let pts = n as i64 * TICKS_PER_SECOND / settings.fps as i64 + skipped;
        let sink = &mut |e: crate::Encoded<'_>| samples.extend_from_slice(e.data);
        // Surfaces come alone, in a row, and in turn with pictures of Windows.
        if encoder.reads_desktop() && matches!(n % 8, 3 | 4 | 6) {
            encoder.encode_desktop(&texture, pts, sink)?;
        } else {
            encoder.encode(surface, pts, sink)?;
        }
    }
    encoder.flush(&mut |e| samples.extend_from_slice(e.data))?;
    let mut stream = encoder.format().map(|f| f.headers.clone()).unwrap_or_default();
    let mut rest = &samples[..];
    while let Some((length, unit)) = rest.split_first_chunk() {
        let (unit, others) = unit.split_at(u32::from_be_bytes(*length) as usize);
        stream.extend_from_slice(&[0, 0, 0, 1]);
        stream.extend_from_slice(unit);
        rest = others;
    }
    Ok(stream)
}

fn wrong(detail: String) -> Error {
    Error::Rejected { call: "check", status: 0, detail }
}

/// A decoded frame in system memory.
struct Decoded<'a> {
    data: &'a [u8],
    pitch: usize,
    /// Rows of the brightness, which the colours follow in the usual formats.
    rows: usize,
    format: DXGI_FORMAT,
}

impl Decoded<'_> {
    fn row(&self, y: usize, width: usize) -> Vec<Pixel> {
        let line = &self.data[y * self.pitch..];
        let packed = || line.as_chunks().0[..width].iter();
        let colours = || &self.data[(self.rows + y / 2) * self.pitch..];
        match self.format {
            DXGI_FORMAT_NV12 => {
                let c = colours();
                (0..width).map(|x| [line[x], c[x & !1], c[x | 1]]).collect()
            }
            // Ten bits at the upper end of sixteen.
            DXGI_FORMAT_P010 => {
                let c = colours();
                let high = |x: usize| x * 2 + 1;
                (0..width).map(|x| [line[high(x)], c[high(x & !1)], c[high(x | 1)]]).collect()
            }
            DXGI_FORMAT_Y410 => packed()
                .map(|p| [10, 0, 20].map(|at| (u32::from_le_bytes(*p) >> at >> 2) as u8))
                .collect(),
            _ => packed().map(|[v, u, y, _]| [*y, *u, *v]).collect(),
        }
    }
}

/// What is wrong with a block, added up over its pixels.
#[derive(Clone, Default)]
struct Errors {
    pixels: u32,
    squares: u32,
    /// With their signs, for the brightness and both colours.
    changes: [i32; 3],
}

/// The mean squared error of the worst block of a frame, and the largest change of
/// a mean.
fn worst(film: &Film, n: usize, row: impl Fn(usize) -> Vec<Pixel>) -> (f64, f64) {
    // What is left at the edges belongs to the last blocks. Alone it would look
    // bad, because encoders fill it up with whatever lies behind the picture.
    let (columns, rows) = (film.width / BLOCK, film.height / BLOCK);
    let mut blocks = vec![Errors::default(); columns * rows];
    for y in 0..film.height {
        let first = (y / BLOCK).min(rows - 1) * columns;
        let row = row(y);
        let pieces = row.chunks(BLOCK).zip(film.row(n, y).chunks(BLOCK));
        for (i, (a, b)) in pieces.enumerate() {
            let block = &mut blocks[first + i.min(columns - 1)];
            block.pixels += a.len() as u32;
            for (a, b) in a.iter().zip(b) {
                for ((sum, a), b) in block.changes.iter_mut().zip(a).zip(b) {
                    let change = *a as i32 - *b as i32;
                    *sum += change;
                    block.squares += (change * change) as u32;
                }
            }
        }
    }
    blocks.iter().fold((0.0, 0.0), |(square, shift), block| {
        let pixels = block.pixels as f64;
        let change = block.changes.iter().map(|sum| sum.abs()).max().unwrap_or(0);
        (
            f64::max(square, block.squares as f64 / pixels / 3.0),
            f64::max(shift, change as f64 / pixels),
        )
    })
}

/// Decodes a stream with oneVPL and passes every frame on, in the order in which
/// they are shown.
fn decode(
    codec: &[u8; 4],
    stream: &mut [u8],
    with: &mut dyn FnMut(Decoded<'_>),
) -> Result<(), Error> {
    // SAFETY: every pointer that the runtime gets lives until the session is
    // closed, and a surface is only read after its operation has finished.
    unsafe {
        let rt = Runtime::load(&runtime_path()?).map_err(Error::RuntimeMissing)?;
        let mut session = ptr::null_mut();
        let init = InitializationParam { AccelerationMode: ACCEL_MODE_D3D11, ..Default::default() };
        called("MFXInitialize", (rt.MFXInitialize)(init, &mut session))?;
        let mut surfaces = Vec::new();
        let result = decode_with(&rt, session, codec, stream, &mut surfaces, with);
        (rt.MFXVideoDECODE_Close)(session);
        (rt.MFXClose)(session);
        result
    }
}

/// A surface and its memory. Planes have to start at a multiple of 16 bytes.
type Surface = (Box<FrameSurface1>, Vec<u128>);

unsafe fn decode_with(
    rt: &Runtime,
    session: sys::Session,
    codec: &[u8; 4],
    stream: &mut [u8],
    surfaces: &mut Vec<Surface>,
    with: &mut dyn FnMut(Decoded<'_>),
) -> Result<(), Error> {
    let mut data = Bitstream {
        Data: stream.as_mut_ptr(),
        DataLength: stream.len() as u32,
        MaxLength: stream.len() as u32,
        ..Default::default()
    };
    let mut param =
        VideoParam { AsyncDepth: 1, IOPattern: IOPATTERN_OUT_SYSTEM_MEMORY, ..Default::default() };
    param.mfx.CodecId = fourcc(codec);
    called("DecodeHeader", (rt.MFXVideoDECODE_DecodeHeader)(session, &mut data, &mut param))?;
    let mut request = FrameAllocRequest::default();
    called("QueryIOSurf", (rt.MFXVideoDECODE_QueryIOSurf)(session, &mut param, &mut request))?;
    called("Init", (rt.MFXVideoDECODE_Init)(session, &mut param))?;

    let info = param.mfx.FrameInfo;
    let (width, rows) = (info.Width as usize, info.Height as usize);
    let known = [
        (b"NV12", DXGI_FORMAT_NV12, 1),
        (b"P010", DXGI_FORMAT_P010, 2),
        (b"AYUV", DXGI_FORMAT_AYUV, 4),
        (b"Y410", DXGI_FORMAT_Y410, 4),
    ];
    let format = known.into_iter().find(|(name, ..)| fourcc(name) == info.FourCC);
    let Some((_, format, bytes)) = format else {
        return Err(wrong(format!("decoded as {:#x}", info.FourCC)));
    };
    let pitch = (width * bytes).next_multiple_of(64);
    let size = pitch * if bytes < 4 { rows * 3 / 2 } else { rows };
    for _ in 0..request.NumFrameSuggested.max(4) {
        let mut memory = vec![0u128; size.div_ceil(16)];
        let base = memory.as_mut_ptr().cast::<u8>();
        let mut surface = Box::new(FrameSurface1 { Info: info, ..Default::default() });
        let planes = &mut surface.Data;
        (planes.Pitch, planes.PitchHigh) = (pitch as u16, (pitch >> 16) as u16);
        match format {
            DXGI_FORMAT_AYUV => {
                (planes.V, planes.UV) = (base, base.add(1));
                (planes.Y, planes.A) = (base.add(2), base.add(3));
            }
            DXGI_FORMAT_Y410 => planes.UV = base,
            _ => (planes.Y, planes.UV) = (base, base.add(pitch * rows)),
        }
        surfaces.push((surface, memory));
    }

    let mut end = false;
    loop {
        let Some((free, _)) = surfaces.iter_mut().find(|(s, _)| !locked(s)) else {
            return Err(wrong("the decoder keeps every surface".into()));
        };
        let (mut out, mut sync) = (ptr::null_mut(), ptr::null_mut());
        let input = if end { ptr::null_mut() } else { &raw mut data };
        let status =
            (rt.MFXVideoDECODE_DecodeFrameAsync)(session, input, &mut **free, &mut out, &mut sync);
        match status {
            ERR_MORE_DATA if end => return Ok(()),
            ERR_MORE_DATA => end = true,
            ERR_MORE_SURFACE => {}
            0.. if !sync.is_null() => {
                called("SyncOperation", (rt.MFXVideoCORE_SyncOperation)(session, sync, 5_000))?;
                let found = surfaces.iter().find(|(s, _)| ptr::eq(&**s, out));
                let (_, memory) = found.ok_or_else(|| wrong("an unknown surface".into()))?;
                let data = slice::from_raw_parts(memory.as_ptr().cast(), size);
                with(Decoded { data, pitch, rows, format });
            }
            WRN_DEVICE_BUSY => sleep(Duration::from_millis(1)),
            status => called("DecodeFrameAsync", status)?,
        }
    }
}

/// Checks an encoder for HEVC or H.264 with these settings. Returns the error of
/// the worst block. A driver that does not work may also crash or hang, so this
/// belongs into a process of its own.
pub fn check(backend: Backend, device: &ID3D11Device, settings: &Settings) -> Result<f64, Error> {
    let codec = match settings.codec {
        VideoCodec::Hevc => b"HEVC",
        VideoCodec::H264 => b"AVC ",
        VideoCodec::Av1 => return Err(wrong("AV1 has no start codes".into())),
    };
    let film = Film::new(settings.width as usize, settings.height as usize);
    let mut stream = encode(backend, device, settings, &film)?;
    let (mut frames, mut error, mut shift) = (0, 0f64, 0f64);
    decode(codec, &mut stream, &mut |frame| {
        if frames < FRAMES {
            let (square, change) = worst(&film, frames, |y| frame.row(y, film.width));
            (error, shift) = (error.max(square), shift.max(change));
        }
        frames += 1;
    })?;
    if frames != FRAMES {
        return Err(wrong(format!("{frames} of {FRAMES} frames came out")));
    }
    if error > LIMIT {
        return Err(wrong(format!("a block is {error:.0} off")));
    }
    if shift > SHIFT {
        return Err(wrong(format!("the colours of a block are {shift:.1} off")));
    }
    Ok(error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wrong_frame_does_not_pass() {
        let film = Film::new(1100, 720);
        for n in 1..FRAMES {
            assert_eq!(worst(&film, n, |y| film.row(n, y).to_vec()), (0.0, 0.0));
            assert!(worst(&film, n, |y| film.row(n - 1, y).to_vec()).0 > 5.0 * LIMIT);
        }
    }

    #[test]
    fn every_layout_holds_the_same_picture() {
        let film = Film::new(1100, 720);
        for format in [DXGI_FORMAT_NV12, DXGI_FORMAT_P010, DXGI_FORMAT_AYUV, DXGI_FORMAT_Y410] {
            let (data, pitch) = film.frame(5, format);
            let frame = Decoded { data: &data, pitch, rows: film.height, format };
            assert_eq!(worst(&film, 5, |y| frame.row(y, film.width)), (0.0, 0.0), "{format:?}");
        }
    }

    /// A driver that converts the colours of the screen in another way.
    #[test]
    fn the_wrong_colours_do_not_pass() {
        let film = Film::new(1100, 720);
        let (data, pitch) = film.frame(5, DXGI_FORMAT_B8G8R8A8_UNORM);
        let shift = |red: f32, blue: f32, full: bool| {
            let (black, luma, colour) =
                if full { (0.0, 255.0, 255.0) } else { (16.0, 219.0, 224.0) };
            let convert = |&[b, g, r, _]: &[u8; 4]| {
                let [b, g, r] = [b, g, r].map(|v| v as f32 / 255.0);
                let y = red * r + (1.0 - red - blue) * g + blue * b;
                let (u, v) = ((b - y) / (1.0 - blue) / 2.0, (r - y) / (1.0 - red) / 2.0);
                [black + luma * y, 128.0 + colour * u, 128.0 + colour * v].map(|v| v.round() as u8)
            };
            let row =
                |y: usize| data[y * pitch..][..pitch].as_chunks().0.iter().map(convert).collect();
            worst(&film, 5, row).1
        };
        // BT.709 with the range of videos is right. BT.601 and the range of screens
        // are not.
        assert!(shift(0.2126, 0.0722, false) < 0.1);
        assert!(shift(0.2126, 0.0722, true) > 1.5 * SHIFT);
        assert!(shift(0.299, 0.114, false) > 1.5 * SHIFT);
        assert!(shift(0.299, 0.114, true) > 3.0 * SHIFT);
    }
}
