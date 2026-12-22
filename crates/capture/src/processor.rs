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
    /// Prepares conversion from a desktop of size `from` into `surfaces`.
    pub fn new(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        from: (u32, u32),
        to: (u32, u32),
        surfaces: &[ID3D11Texture2D],
    ) -> Result<Self> {
        // SAFETY: all structures are fully initialised and outlive the calls.
        unsafe {
            let device: ID3D11VideoDevice = device.cast()?;
            let context: ID3D11VideoContext1 = context.cast()?;
            let rate = DXGI_RATIONAL { Numerator: 60, Denominator: 1 };
            let enumerator =
                device.CreateVideoProcessorEnumerator(&D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                    InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                    InputFrameRate: rate,
                    InputWidth: from.0,
                    InputHeight: from.1,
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

    /// Luma that comes out for a black desktop with a cursor that is opaque
    /// white on its left half and half transparent on its right.
    #[test]
    #[ignore = "needs a GPU"]
    fn cursor_is_blended_with_its_alpha() {
        use windows::Win32::Graphics::Dxgi::Common::*;
        let target = crate::Target::open("").unwrap();
        let (device, context) = (&target.device, &target.context);
        let texture = |w: u32, h: u32, format, usage, bind: i32, pixels: Option<&[u32]>| unsafe {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: w,
                Height: h,
                MipLevels: 1,
                ArraySize: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: usage,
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
        };
        let (bgra, target_bit) = (DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_RENDER_TARGET.0);
        let black = vec![0xff00_0000; 640 * 360];
        let desktop = texture(640, 360, bgra, D3D11_USAGE_DEFAULT, target_bit, Some(&black));
        let shape: Vec<u32> =
            (0..32 * 32).map(|i| if i % 32 < 16 { 0xffff_ffff } else { 0x80ff_ffff }).collect();
        let shape = texture(32, 32, bgra, D3D11_USAGE_DEFAULT, target_bit, Some(&shape));
        let nv12 = DXGI_FORMAT_NV12;
        let bind = target_bit | D3D11_BIND_VIDEO_ENCODER.0;
        let output = texture(640, 360, nv12, D3D11_USAGE_DEFAULT, bind, None);
        let staging = texture(640, 360, nv12, D3D11_USAGE_STAGING, 0, None);

        let size = (640, 360);
        let processor =
            Processor::new(device, context, size, size, std::slice::from_ref(&output)).unwrap();
        assert!(processor.blends);
        let area = RECT { left: 100, top: 100, right: 132, bottom: 132 };
        let cursor = Some((processor.input(&shape).unwrap(), area));
        processor.convert(processor.input(&desktop).unwrap(), cursor, 0).unwrap();
        let luma = |x: usize, y: usize| unsafe {
            context.CopyResource(&staging, &output);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut map)).unwrap();
            let value = *map.pData.cast::<u8>().add(y * map.RowPitch as usize + x);
            context.Unmap(&staging, 0);
            value
        };
        let points = [luma(50, 50), luma(108, 116), luma(124, 116), luma(140, 116)];
        for (value, wanted) in points.iter().zip([16u8, 235, 126, 16]) {
            assert!(value.abs_diff(wanted) <= 3, "{points:?}");
        }
        // The next frame without a cursor must not show the old one.
        processor.convert(processor.input(&desktop).unwrap(), None, 0).unwrap();
        assert_eq!(luma(108, 116), 16);
    }
}
