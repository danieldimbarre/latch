//! Colour conversion, scaling and cursor blending on the video processor.

use std::mem::ManuallyDrop;

use windows::{
    Win32::{
        Foundation::RECT,
        Graphics::{
            Direct3D11::*,
            Dxgi::Common::{
                DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
                DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709, DXGI_RATIONAL,
            },
        },
    },
    core::{Interface, Result},
};

pub struct Processor {
    device: ID3D11VideoDevice,
    context: ID3D11VideoContext1,
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    outputs: Vec<ID3D11VideoProcessorOutputView>,
    /// Where the desktop lands in the output.
    area: RECT,
    scale: (f64, f64),
    /// Whether a second stream can carry the cursor.
    blends: bool,
}

/// Fits `from` into `to`, centred, keeping the aspect ratio. Edges are even
/// because chroma has half the resolution.
fn fit(from: (u32, u32), to: (u32, u32)) -> RECT {
    let scale = (to.0 as f64 / from.0 as f64).min(to.1 as f64 / from.1 as f64);
    let size = |v: u32, limit: u32| ((v as f64 * scale / 2.0).round() as u32 * 2).min(limit);
    let (w, h) = (size(from.0, to.0), size(from.1, to.1));
    let (x, y) = ((to.0 - w) / 4 * 2, (to.1 - h) / 4 * 2);
    RECT { left: x as i32, top: y as i32, right: (x + w) as i32, bottom: (y + h) as i32 }
}

impl Processor {
    /// Prepares conversion from a desktop of size `from` into `surfaces`. Its
    /// picture needs `turns` quarter turns clockwise to stand upright.
    pub fn new(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        from: (u32, u32),
        turns: i32,
        to: (u32, u32),
        surfaces: &[ID3D11Texture2D],
    ) -> Result<Self> {
        let raw = if turns % 2 == 1 { (from.1, from.0) } else { from };
        // SAFETY: all structures are fully initialised and outlive the calls.
        unsafe {
            let device: ID3D11VideoDevice = device.cast()?;
            let context: ID3D11VideoContext1 = context.cast()?;
            let rate = DXGI_RATIONAL { Numerator: 60, Denominator: 1 };
            let enumerator =
                device.CreateVideoProcessorEnumerator(&D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                    InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                    InputFrameRate: rate,
                    InputWidth: raw.0,
                    InputHeight: raw.1,
                    OutputFrameRate: rate,
                    OutputWidth: to.0,
                    OutputHeight: to.1,
                    Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
                })?;
            let mut caps = D3D11_VIDEO_PROCESSOR_CAPS::default();
            enumerator.GetVideoProcessorCaps(&mut caps)?;
            let processor = device.CreateVideoProcessor(&enumerator, 0)?;
            let area = fit(from, to);
            for stream in 0..caps.MaxInputStreams.min(2) {
                context.VideoProcessorSetStreamColorSpace1(
                    &processor,
                    stream,
                    DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
                );
                // Drivers may otherwise sharpen or denoise the picture.
                context.VideoProcessorSetStreamAutoProcessingMode(&processor, stream, false);
            }
            context.VideoProcessorSetOutputColorSpace1(
                &processor,
                DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
            );
            context.VideoProcessorSetStreamDestRect(&processor, 0, true, Some(&area));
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
                blends: caps.MaxInputStreams >= 2,
            })
        }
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

    /// Converts `desktop` into surface `index` and draws `cursor` on top,
    /// given as a view and its rectangle in desktop pixels.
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
            // SAFETY: stream 1 exists because the processor blends.
            unsafe {
                self.context.VideoProcessorSetStreamDestRect(&self.processor, 1, true, Some(&to));
                self.context.VideoProcessorSetStreamAlpha(&self.processor, 1, true, 1.0);
            }
            streams.push(stream(view));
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
mod tests {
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

    /// Creates a texture. Without `bind` the CPU can read it.
    fn texture(
        device: &ID3D11Device,
        (w, h): (u32, u32),
        format: DXGI_FORMAT,
        bind: i32,
        pixels: Option<&[u32]>,
    ) -> ID3D11Texture2D {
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
            device
                .CreateTexture2D(&desc, data.as_ref().map(|d| d as *const _), Some(&mut out))
                .unwrap();
            out.unwrap()
        }
    }

    const BGRA: DXGI_FORMAT = DXGI_FORMAT_B8G8R8A8_UNORM;
    const TARGET: i32 = D3D11_BIND_RENDER_TARGET.0;
    const ENCODER: i32 = TARGET | D3D11_BIND_VIDEO_ENCODER.0;

    /// Reads the brightness of a pixel.
    fn luma(target: &crate::Target, from: &ID3D11Texture2D, x: usize, y: usize) -> u8 {
        unsafe {
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            from.GetDesc(&mut desc);
            let staging =
                texture(&target.device, (desc.Width, desc.Height), DXGI_FORMAT_NV12, 0, None);
            target.context.CopyResource(&staging, from);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            target.context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut map)).unwrap();
            let value = *map.pData.cast::<u8>().add(y * map.RowPitch as usize + x);
            target.context.Unmap(&staging, 0);
            value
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
        let picture = texture(&target.device, (640, 360), BGRA, TARGET, Some(&picture));
        // Quarter turns clockwise and the corner where the white ends up.
        for (turns, corner) in [(0, (0, 0)), (1, (1, 0)), (2, (1, 1)), (3, (0, 1))] {
            let size = if turns % 2 == 1 { (360, 640) } else { (640, 360) };
            let output = texture(&target.device, size, DXGI_FORMAT_NV12, ENCODER, None);
            let surfaces = std::slice::from_ref(&output);
            let processor =
                Processor::new(&target.device, &target.context, size, turns, size, surfaces)
                    .unwrap();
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
        let desktop = texture(device, size, BGRA, TARGET, Some(&black));
        let shape: Vec<u32> =
            (0..32 * 32).map(|i| if i % 32 < 16 { 0xffff_ffff } else { 0x80ff_ffff }).collect();
        let shape = texture(device, (32, 32), BGRA, TARGET, Some(&shape));
        let output = texture(device, size, DXGI_FORMAT_NV12, ENCODER, None);
        let processor =
            Processor::new(device, context, size, 0, size, std::slice::from_ref(&output)).unwrap();
        assert!(processor.blends);
        let area = RECT { left: 100, top: 100, right: 132, bottom: 132 };
        let cursor = Some((processor.input(&shape).unwrap(), area));
        processor.convert(processor.input(&desktop).unwrap(), cursor, 0).unwrap();
        let luma = |x, y| luma(&target, &output, x, y);
        let points = [luma(50, 50), luma(108, 116), luma(124, 116), luma(140, 116)];
        for (value, wanted) in points.iter().zip([16u8, 235, 126, 16]) {
            assert!(value.abs_diff(wanted) <= 3, "{points:?}");
        }
        // The next frame without a cursor must not show the old one.
        processor.convert(processor.input(&desktop).unwrap(), None, 0).unwrap();
        assert_eq!(luma(108, 116), 16);
    }
}
