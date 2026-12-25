//! Colour conversion, scaling and cursor blending on the video processor.

use std::mem::ManuallyDrop;

use windows::{
    Win32::{
        Foundation::RECT,
        Graphics::{
            Direct3D11::*,
            Dxgi::Common::{
                DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
                DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709, DXGI_FORMAT_B8G8R8A8_UNORM,
                DXGI_RATIONAL,
            },
        },
    },
    core::{Interface, Result},
};

/// Turns pictures of the screen into what the encoder reads.
pub struct Processor {
    device: ID3D11VideoDevice,
    context: ID3D11VideoContext1,
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    outputs: Vec<ID3D11VideoProcessorOutputView>,
    /// Where the desktop lands in the output.
    area: RECT,
    scale: (f64, f64),
    /// Size of the desktop as the panel scans it.
    pub raw: (u32, u32),
    /// Whether the desktop has the size of the output and stands upright.
    pub same: bool,
    /// Whether a second stream can carry the cursor.
    pub blends: bool,
    /// Whether the picture stands upright.
    pub rotates: bool,
}

/// Fits `from` into `to`, centred, keeping the aspect ratio. Edges are even
/// because the usual formats have one colour for four pixels.
fn fit(from: (u32, u32), to: (u32, u32)) -> RECT {
    let scale = (to.0 as f64 / from.0 as f64).min(to.1 as f64 / from.1 as f64);
    let size = |v: u32, limit: u32| ((v as f64 * scale / 2.0).round() as u32 * 2).min(limit);
    let (w, h) = (size(from.0, to.0), size(from.1, to.1));
    let (x, y) = ((to.0 - w) / 4 * 2, (to.1 - h) / 4 * 2);
    RECT { left: x as i32, top: y as i32, right: (x + w) as i32, bottom: (y + h) as i32 }
}

/// A size after `turns` quarter turns.
pub fn turned((w, h): (u32, u32), turns: i32) -> (u32, u32) {
    if turns % 2 == 1 { (h, w) } else { (w, h) }
}

/// The part of a picture of size `size` that stays visible when it is drawn
/// into `to`, and where that part lands. Drivers refuse a rectangle that hangs
/// over the edge of the output, and a cursor does that all the time.
fn clip(size: (i32, i32), to: RECT, bounds: RECT) -> Option<(RECT, RECT)> {
    let seen = RECT {
        left: to.left.max(bounds.left),
        top: to.top.max(bounds.top),
        right: to.right.min(bounds.right),
        bottom: to.bottom.min(bounds.bottom),
    };
    if seen.left >= seen.right || seen.top >= seen.bottom {
        return None;
    }
    let part = |v: i32, start: i32, end: i32, size: i32| {
        ((v - start) as f64 * size as f64 / (end - start) as f64).round() as i32
    };
    let x = |v| part(v, to.left, to.right, size.0);
    let y = |v| part(v, to.top, to.bottom, size.1);
    let from = RECT {
        left: x(seen.left).min(size.0 - 1),
        top: y(seen.top).min(size.1 - 1),
        right: x(seen.right),
        bottom: y(seen.bottom),
    };
    // At least one pixel, however far the cursor is scaled up.
    let from = RECT {
        right: from.right.max(from.left + 1),
        bottom: from.bottom.max(from.top + 1),
        ..from
    };
    Some((from, seen))
}

impl Processor {
    /// Prepares conversion of pictures of size `raw` into `surfaces`. They need
    /// `turns` quarter turns clockwise to stand upright. With `stretch` they fill
    /// the surfaces whatever their shape.
    pub fn new(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        raw: (u32, u32),
        turns: i32,
        to: (u32, u32),
        stretch: bool,
        surfaces: &[ID3D11Texture2D],
    ) -> Result<Self> {
        let from = turned(raw, turns);
        let rate = DXGI_RATIONAL { Numerator: 60, Denominator: 1 };
        let desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: rate,
            InputWidth: raw.0,
            InputHeight: raw.1,
            OutputFrameRate: rate,
            OutputWidth: to.0,
            OutputHeight: to.1,
            Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
        };
        // SAFETY: all structures are fully initialised and outlive the calls.
        unsafe {
            let device: ID3D11VideoDevice = device.cast()?;
            let context: ID3D11VideoContext1 = context.cast()?;
            let enumerator = device.CreateVideoProcessorEnumerator(&desc)?;
            let mut caps = D3D11_VIDEO_PROCESSOR_CAPS::default();
            enumerator.GetVideoProcessorCaps(&mut caps)?;
            let processor = device.CreateVideoProcessor(&enumerator, 0)?;
            let whole = RECT { left: 0, top: 0, right: to.0 as i32, bottom: to.1 as i32 };
            let area = if stretch { whole } else { fit(from, to) };
            for stream in 0..caps.MaxInputStreams.min(2) {
                context.VideoProcessorSetStreamColorSpace1(
                    &processor,
                    stream,
                    DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
                );
                // Drivers may otherwise sharpen or denoise the picture.
                context.VideoProcessorSetStreamAutoProcessingMode(&processor, stream, false);
            }
            // An encoder that takes BGRA converts the colours itself.
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            surfaces[0].GetDesc(&mut desc);
            let colours = match desc.Format {
                DXGI_FORMAT_B8G8R8A8_UNORM => DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
                _ => DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
            };
            context.VideoProcessorSetOutputColorSpace1(&processor, colours);
            context.VideoProcessorSetStreamDestRect(&processor, 0, true, Some(&area));
            // Drivers ignore what they do not know, so this may stay sideways.
            let known = D3D11_VIDEO_PROCESSOR_FEATURE_CAPS_ROTATION.0 as u32;
            let rotates = turns == 0 || caps.FeatureCaps & known != 0;
            if turns != 0 {
                let rotation = D3D11_VIDEO_PROCESSOR_ROTATION(turns);
                context.VideoProcessorSetStreamRotation(&processor, 0, true, rotation);
            }
            let outputs = surfaces
                .iter()
                .map(|surface| {
                    let desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                        ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                        ..Default::default()
                    };
                    let mut view = None;
                    device.CreateVideoProcessorOutputView(
                        surface,
                        &enumerator,
                        &desc,
                        Some(&mut view),
                    )?;
                    Ok(view.unwrap())
                })
                .collect::<Result<_>>()?;
            Ok(Self {
                device,
                context,
                enumerator,
                processor,
                outputs,
                scale: (
                    (area.right - area.left) as f64 / from.0 as f64,
                    (area.bottom - area.top) as f64 / from.1 as f64,
                ),
                area,
                raw,
                same: turns == 0 && raw == to,
                blends: caps.MaxInputStreams >= 2,
                rotates,
            })
        }
    }

    /// Where a part of the desktop lands in the output: left and upper edge,
    /// width and height. Then the part of the output that the desktop fills.
    pub fn place(&self, part: RECT) -> ([f32; 4], RECT) {
        let (x, y) = self.scale;
        let to = [
            self.area.left as f64 + part.left as f64 * x,
            self.area.top as f64 + part.top as f64 * y,
            (part.right - part.left) as f64 * x,
            (part.bottom - part.top) as f64 * y,
        ];
        (to.map(|v| v as f32), self.area)
    }

    pub fn input(&self, texture: &ID3D11Texture2D) -> Result<ID3D11VideoProcessorInputView> {
        let desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            FourCC: 0,
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            ..Default::default()
        };
        let mut view = None;
        // SAFETY: the texture belongs to the same device.
        unsafe {
            self.device.CreateVideoProcessorInputView(
                texture,
                &self.enumerator,
                &desc,
                Some(&mut view),
            )?;
        }
        Ok(view.unwrap())
    }

    /// Converts `desktop` into surface `index`. A `cursor`, given as a view and
    /// its rectangle in desktop pixels, is drawn on top. See the overlay for
    /// what that can cost.
    pub fn convert(
        &self,
        desktop: ID3D11VideoProcessorInputView,
        cursor: Option<(ID3D11VideoProcessorInputView, RECT)>,
        index: usize,
    ) -> Result<()> {
        let stream = |view| D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: true.into(),
            pInputSurface: ManuallyDrop::new(Some(view)),
            ..Default::default()
        };
        let mut streams = vec![stream(desktop)];
        if let Some((view, at)) = cursor.filter(|_| self.blends) {
            let x = |v: i32| self.area.left + (v as f64 * self.scale.0).round() as i32;
            let y = |v: i32| self.area.top + (v as f64 * self.scale.1).round() as i32;
            let to =
                RECT { left: x(at.left), top: y(at.top), right: x(at.right), bottom: y(at.bottom) };
            let size = (at.right - at.left, at.bottom - at.top);
            if let Some((from, to)) = clip(size, to, self.area) {
                let (context, processor) = (&self.context, &self.processor);
                // SAFETY: stream 1 exists because the processor blends.
                unsafe {
                    context.VideoProcessorSetStreamSourceRect(processor, 1, true, Some(&from));
                    context.VideoProcessorSetStreamDestRect(processor, 1, true, Some(&to));
                    context.VideoProcessorSetStreamAlpha(processor, 1, true, 1.0);
                }
                streams.push(stream(view));
            }
        }
        // SAFETY: views stay alive until the call returns, then get released.
        unsafe {
            let result =
                self.context.VideoProcessorBlt(&self.processor, &self.outputs[index], 0, &streams);
            for stream in &mut streams {
                ManuallyDrop::drop(&mut stream.pInputSurface);
            }
            result
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use windows::Win32::Graphics::Dxgi::Common::*;

    #[test]
    fn fits_without_distortion() {
        let r = |from, to| {
            let r = fit(from, to);
            (r.left, r.top, r.right, r.bottom)
        };
        assert_eq!(r((1920, 1080), (1920, 1080)), (0, 0, 1920, 1080));
        assert_eq!(r((1920, 1200), (1920, 1080)), (96, 0, 1824, 1080));
        assert_eq!(r((1280, 720), (2560, 1440)), (0, 0, 2560, 1440));
        assert_eq!(r((1024, 768), (1920, 1080)), (240, 0, 1680, 1080));
    }

    #[test]
    fn a_cursor_is_clipped_to_the_picture() {
        let rect = |(left, top, right, bottom)| RECT { left, top, right, bottom };
        let numbers = |r: RECT| (r.left, r.top, r.right, r.bottom);
        // The desktop lands in the middle of the output, with bars beside it.
        let area = rect((240, 0, 1680, 1080));
        let clip = |to| clip((32, 32), rect(to), area).map(|(a, b)| (numbers(a), numbers(b)));
        assert_eq!(clip((300, 9, 332, 41)), Some(((0, 0, 32, 32), (300, 9, 332, 41))));
        assert_eq!(clip((230, -8, 262, 24)), Some(((10, 8, 32, 32), (240, 0, 262, 24))));
        assert_eq!(
            clip((1664, 1072, 1680, 1088)),
            Some(((0, 0, 32, 16), (1664, 1072, 1680, 1080)))
        );
        assert_eq!(clip((1679, 0, 1711, 32)), Some(((0, 0, 1, 32), (1679, 0, 1680, 32))));
        assert_eq!(clip((1680, 0, 1712, 32)), None);
        assert_eq!(clip((200, -40, 232, -8)), None);
        // Scaled up so far that less than a pixel of the cursor is left.
        assert_eq!(clip((-1040, 0, 241, 1280)).map(|c| c.0), Some((31, 0, 32, 27)));
    }

    /// Creates a texture. Without `bind` the CPU can read it.
    pub(crate) fn texture(
        device: &ID3D11Device,
        (w, h): (u32, u32),
        format: DXGI_FORMAT,
        bind: i32,
        pixels: Option<&[u32]>,
    ) -> Result<ID3D11Texture2D> {
        unsafe {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: w,
                Height: h,
                MipLevels: 1,
                ArraySize: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: if bind == 0 { D3D11_USAGE_STAGING } else { D3D11_USAGE_DEFAULT },
                BindFlags: bind as u32,
                CPUAccessFlags: if bind == 0 { D3D11_CPU_ACCESS_READ.0 as u32 } else { 0 },
                MiscFlags: 0,
            };
            let data = pixels.map(|p| D3D11_SUBRESOURCE_DATA {
                pSysMem: p.as_ptr().cast(),
                SysMemPitch: w * 4,
                SysMemSlicePitch: 0,
            });
            let mut out = None;
            let data = data.as_ref().map(|d| d as *const _);
            device.CreateTexture2D(&desc, data, Some(&mut out))?;
            Ok(out.unwrap())
        }
    }

    pub(crate) const BGRA: DXGI_FORMAT = DXGI_FORMAT_B8G8R8A8_UNORM;
    pub(crate) const TARGET: i32 = D3D11_BIND_RENDER_TARGET.0;
    pub(crate) const ENCODER: i32 = TARGET | D3D11_BIND_VIDEO_ENCODER.0;

    /// What the surfaces of an encoder are for. Not for BGRA, which the driver
    /// does not count among the formats of videos.
    fn bind(format: DXGI_FORMAT) -> i32 {
        if format == BGRA { TARGET } else { ENCODER }
    }

    /// Reads the brightness and the two colour values of a pixel, in the eight
    /// or ten bits of the texture. For BGRA it is red, green and blue.
    pub(crate) fn pixel(
        target: &crate::Target,
        from: &ID3D11Texture2D,
        x: usize,
        y: usize,
    ) -> [u16; 3] {
        unsafe {
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            from.GetDesc(&mut desc);
            let size = (desc.Width, desc.Height);
            let staging = texture(&target.device, size, desc.Format, 0, None).unwrap();
            target.context.CopyResource(&staging, from);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            target.context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut map)).unwrap();
            let row = |y: usize| map.pData.cast::<u8>().add(y * map.RowPitch as usize);
            // One pair of colour values for four pixels, below the brightness.
            let (pair, colour) = (x / 2 * 2, row(size.1 as usize + y / 2));
            let value = match desc.Format {
                DXGI_FORMAT_NV12 => [*row(y).add(x), *colour.add(pair), *colour.add(pair + 1)]
                    .map(|value| value as u16),
                DXGI_FORMAT_P010 => {
                    let colour = colour.cast::<u16>();
                    [*row(y).cast::<u16>().add(x), *colour.add(pair), *colour.add(pair + 1)]
                        .map(|value| value >> 6)
                }
                DXGI_FORMAT_AYUV | BGRA => {
                    let packed = row(y).add(x * 4);
                    [*packed.add(2), *packed.add(1), *packed].map(|value| value as u16)
                }
                DXGI_FORMAT_Y410 => {
                    let packed = *row(y).cast::<u32>().add(x);
                    [packed >> 10, packed, packed >> 20].map(|value| (value & 1023) as u16)
                }
                other => panic!("unexpected format {other:?}"),
            };
            target.context.Unmap(&staging, 0);
            value
        }
    }

    fn luma(target: &crate::Target, from: &ID3D11Texture2D, x: usize, y: usize) -> u16 {
        pixel(target, from, x, y)[0]
    }

    /// Converts a picture of 640 by 360 pixels without scaling it.
    fn converted(
        target: &crate::Target,
        picture: &[u32],
        format: DXGI_FORMAT,
    ) -> Result<ID3D11Texture2D> {
        let (device, context, size) = (&target.device, &target.context, (640, 360));
        let picture = texture(device, size, BGRA, TARGET, Some(picture))?;
        let output = texture(device, size, format, bind(format), None)?;
        let surfaces = std::slice::from_ref(&output);
        let processor = Processor::new(device, context, size, 0, size, false, surfaces)?;
        processor.convert(processor.input(&picture)?, None, 0)?;
        Ok(output)
    }

    /// With eight bits, video has fewer steps from black to white than the
    /// screen, so some neighbouring shades become the same one. Ten bits keep all
    /// of them, and so does the format of the screen itself.
    #[test]
    #[ignore = "needs a GPU"]
    fn ten_bits_keep_every_shade() {
        let target = crate::Target::open("").unwrap();
        let greys: Vec<u32> =
            (0..640 * 360).map(|i| 0xff00_0000 | ((i % 640 / 2).min(255) * 0x01_01_01)).collect();
        for (format, shades, black, white) in [
            (DXGI_FORMAT_NV12, 220, 16, 235),
            (DXGI_FORMAT_P010, 256, 64, 940),
            (DXGI_FORMAT_AYUV, 220, 16, 235),
            (DXGI_FORMAT_Y410, 256, 64, 940),
            (BGRA, 256, 0, 255),
        ] {
            let output = match converted(&target, &greys, format) {
                Ok(output) => output,
                // Every GPU has to write the first one.
                Err(e) if format != DXGI_FORMAT_NV12 => {
                    println!("{format:?}: {e}");
                    continue;
                }
                Err(e) => panic!("{e}"),
            };
            let mut seen: Vec<_> = (0..256).map(|v| luma(&target, &output, v * 2, 180)).collect();
            assert!(seen.is_sorted());
            assert!(seen[0].abs_diff(black) <= 1 && seen[255].abs_diff(white) <= 1, "{seen:?}");
            seen.dedup();
            assert_eq!(seen.len(), shades, "{format:?}");
        }
    }

    /// The usual formats have one colour for four pixels, so a thin line loses
    /// most of its colour.
    #[test]
    #[ignore = "needs a GPU"]
    fn full_colour_keeps_a_thin_line() {
        let target = crate::Target::open("").unwrap();
        let lines: Vec<u32> = (0..640 * 360)
            .map(|i| if i % 640 % 8 == 3 { 0xffff_0000 } else { 0xff00_0000 })
            .collect();
        let near = |a: [u16; 3], b: [u16; 3]| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 2);
        let output = converted(&target, &lines, DXGI_FORMAT_NV12).unwrap();
        let faded = pixel(&target, &output, 323, 180);
        assert!(faded[2] < 200, "{faded:?}");
        for (format, scale) in [(DXGI_FORMAT_AYUV, 1), (DXGI_FORMAT_Y410, 4)] {
            let output = match converted(&target, &lines, format) {
                Ok(output) => output,
                Err(e) => {
                    println!("{format:?}: {e}");
                    continue;
                }
            };
            let (red, black) = ([63, 102, 240], [16, 128, 128]);
            for (x, wanted) in [(322, black), (323, red), (324, black)] {
                let value = pixel(&target, &output, x, 180);
                assert!(near(value, wanted.map(|v| v * scale)), "{format:?}, {x}: {value:?}");
            }
        }
    }

    /// Some encoders want surfaces that are a few rows taller than the picture.
    #[test]
    #[ignore = "needs a GPU"]
    fn a_taller_surface_does_not_stretch_the_picture() {
        let target = crate::Target::open("").unwrap();
        let (device, context, size) = (&target.device, &target.context, (640, 354));
        // Only the last row is white.
        let picture: Vec<u32> = (0..640 * 354)
            .map(|i| if i / 640 == 353 { 0xffff_ffff } else { 0xff00_0000 })
            .collect();
        let picture = texture(device, size, BGRA, TARGET, Some(&picture)).unwrap();
        for format in [DXGI_FORMAT_NV12, DXGI_FORMAT_AYUV, BGRA] {
            let output = texture(device, (640, 360), format, bind(format), None).unwrap();
            let surfaces = std::slice::from_ref(&output);
            let processor =
                Processor::new(device, context, size, 0, size, false, surfaces).unwrap();
            processor.convert(processor.input(&picture).unwrap(), None, 0).unwrap();
            let rows = [352, 353].map(|y| luma(&target, &output, 320, y));
            assert!(rows[0] <= 17 && rows[1] >= 234, "{format:?}: {rows:?}");
        }
    }

    /// The panel of an upright monitor scans a picture that lies on its side.
    #[test]
    #[ignore = "needs a GPU"]
    fn rotated_monitors_are_set_upright() {
        let target = crate::Target::open("").unwrap();
        // White in the upper left quarter.
        let picture: Vec<u32> = (0..640 * 360)
            .map(|i| if i % 640 < 320 && i / 640 < 180 { 0xffff_ffff } else { 0xff00_0000 })
            .collect();
        let (device, context) = (&target.device, &target.context);
        let picture = texture(device, (640, 360), BGRA, TARGET, Some(&picture)).unwrap();
        // Quarter turns clockwise and the corner where the white ends up.
        for (turns, corner) in [(0, (0, 0)), (1, (1, 0)), (2, (1, 1)), (3, (0, 1))] {
            let size = turned((640, 360), turns);
            let output = texture(device, size, DXGI_FORMAT_NV12, ENCODER, None).unwrap();
            let surfaces = std::slice::from_ref(&output);
            let processor =
                Processor::new(device, context, (640, 360), turns, size, false, surfaces).unwrap();
            processor.convert(processor.input(&picture).unwrap(), None, 0).unwrap();
            for at in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let point = |i: usize, size: u32| size as usize / 4 + i * size as usize / 2;
                let value = luma(&target, &output, point(at.0, size.0), point(at.1, size.1));
                let wanted = if at == corner { 235 } else { 16 };
                assert!(value.abs_diff(wanted) <= 2, "{turns} turns, {at:?}: {value}");
            }
        }
    }

    /// Luma that comes out for a black desktop with a cursor that is opaque
    /// white on its left half and half transparent on its right.
    #[test]
    #[ignore = "needs a GPU"]
    fn cursor_is_blended_with_its_alpha() {
        let target = crate::Target::open("").unwrap();
        let (device, context) = (&target.device, &target.context);
        let size = (640, 360);
        let black = vec![0xff00_0000; 640 * 360];
        let desktop = texture(device, size, BGRA, TARGET, Some(&black)).unwrap();
        let shape: Vec<u32> =
            (0..32 * 32).map(|i| if i % 32 < 16 { 0xffff_ffff } else { 0x80ff_ffff }).collect();
        let shape = texture(device, (32, 32), BGRA, TARGET, Some(&shape)).unwrap();
        let output = texture(device, size, DXGI_FORMAT_NV12, ENCODER, None).unwrap();
        let surfaces = std::slice::from_ref(&output);
        let processor = Processor::new(device, context, size, 0, size, false, surfaces).unwrap();
        assert!(processor.blends);
        let area = RECT { left: 100, top: 100, right: 132, bottom: 132 };
        let cursor = Some((processor.input(&shape).unwrap(), area));
        processor.convert(processor.input(&desktop).unwrap(), cursor, 0).unwrap();
        let luma = |x, y| luma(&target, &output, x, y);
        let points = [luma(50, 50), luma(108, 116), luma(124, 116), luma(140, 116)];
        for (value, wanted) in points.iter().zip([16, 235, 126, 16]) {
            assert!(value.abs_diff(wanted) <= 3, "{points:?}");
        }
        // A cursor that hangs over an edge shows only the part inside.
        let hang = |x: i32, y: i32| {
            let area = RECT { left: x, top: y, right: x + 32, bottom: y + 32 };
            let cursor = Some((processor.input(&shape).unwrap(), area));
            processor.convert(processor.input(&desktop).unwrap(), cursor, 0)
        };
        hang(-20, -8).unwrap();
        let points = [luma(4, 10), luma(20, 10)];
        assert!(points[0].abs_diff(126) <= 3 && points[1] == 16, "{points:?}");
        hang(630, 350).unwrap();
        let points = [luma(636, 356), luma(620, 356)];
        assert!(points[0].abs_diff(235) <= 3 && points[1] == 16, "{points:?}");
        hang(640, 100).unwrap();
        hang(-32, -32).unwrap();
        // The next frame without a cursor must not show the old one.
        processor.convert(processor.input(&desktop).unwrap(), None, 0).unwrap();
        assert_eq!(luma(108, 116), 16);
    }
}
