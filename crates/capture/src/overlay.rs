//! Draws the cursor on a finished picture.
//!
//! The video processor can do it too, as a second stream. But then the driver
//! of Intel sends the whole picture through the shader cores instead of the
//! video engine. That makes the slowest frames of a game a tenth slower and
//! holds the capture thread up for longer than a frame. Here the shader cores
//! only see the few pixels of the cursor.

use windows::{
    Win32::{
        Foundation::RECT,
        Graphics::{Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, Direct3D11::*, Dxgi::Common::*},
    },
    core::Result,
};

const VERTEX: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/vertex.cso"));
const PIXEL: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/pixel.cso"));

/// Rows that turn red, green, blue and alpha into the channels of a texture.
type Colours = [[f32; 4]; 4];

const ALPHA: [f32; 4] = [0.0, 0.0, 0.0, 1.0];
const NOTHING: [f32; 4] = [0.0; 4];
const RGB: Colours = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], ALPHA];

/// Brightness and the two colour values of BT.709 in limited range, for
/// channels where `step` is the distance between two values of eight bits.
fn video(step: f32) -> [[f32; 4]; 3] {
    let row = |rgb: [f32; 3], range: f32, zero: f32| {
        [rgb[0] * range * step, rgb[1] * range * step, rgb[2] * range * step, zero * step]
    };
    [
        row([0.2126, 0.7152, 0.0722], 219.0, 16.0),
        row([-0.1146, -0.3854, 0.5], 224.0, 128.0),
        row([0.5, -0.4542, -0.0458], 224.0, 128.0),
    ]
}

/// The planes of a texture: the format of a view of each, what its channels
/// hold and how many pixels of the picture share one of its values in a row.
fn planes(format: DXGI_FORMAT) -> Vec<(DXGI_FORMAT, Colours, f32)> {
    let two = |step, luma, chroma| {
        let [y, u, v] = video(step);
        vec![(luma, [y, NOTHING, NOTHING, ALPHA], 1.0), (chroma, [u, v, NOTHING, ALPHA], 2.0)]
    };
    match format {
        DXGI_FORMAT_NV12 => two(1.0 / 255.0, DXGI_FORMAT_R8_UNORM, DXGI_FORMAT_R8G8_UNORM),
        // Ten bits in the upper part of sixteen.
        DXGI_FORMAT_P010 => two(256.0 / 65535.0, DXGI_FORMAT_R16_UNORM, DXGI_FORMAT_R16G16_UNORM),
        DXGI_FORMAT_AYUV => {
            let [y, u, v] = video(1.0 / 255.0);
            vec![(DXGI_FORMAT_R8G8B8A8_UNORM, [v, u, y, ALPHA], 1.0)]
        }
        DXGI_FORMAT_Y410 => {
            let [y, u, v] = video(4.0 / 1023.0);
            vec![(DXGI_FORMAT_R10G10B10A2_UNORM, [u, y, v, ALPHA], 1.0)]
        }
        format => vec![(format, RGB, 1.0)],
    }
}

struct Plane {
    /// One view for each surface.
    views: Vec<ID3D11RenderTargetView>,
    colours: ID3D11Buffer,
    share: f32,
}

pub struct Overlay {
    context: ID3D11DeviceContext,
    vertex: ID3D11VertexShader,
    pixel: ID3D11PixelShader,
    sampler: ID3D11SamplerState,
    blend: ID3D11BlendState,
    raster: ID3D11RasterizerState,
    planes: Vec<Plane>,
}

impl Overlay {
    /// Fails if the GPU cannot draw into the format of the surfaces.
    pub fn new(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        surfaces: &[ID3D11Texture2D],
    ) -> Result<Self> {
        // SAFETY: all structures are complete and outlive the calls.
        unsafe {
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            surfaces[0].GetDesc(&mut desc);
            let plane = |(format, colours, share): (DXGI_FORMAT, Colours, f32)| {
                let view = |surface| {
                    let desc = D3D11_RENDER_TARGET_VIEW_DESC {
                        Format: format,
                        ViewDimension: D3D11_RTV_DIMENSION_TEXTURE2D,
                        ..Default::default()
                    };
                    let mut view = None;
                    device.CreateRenderTargetView(surface, Some(&desc), Some(&mut view))?;
                    Ok(view.unwrap())
                };
                let desc = D3D11_BUFFER_DESC {
                    ByteWidth: size_of::<Colours>() as u32,
                    Usage: D3D11_USAGE_IMMUTABLE,
                    BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                    ..Default::default()
                };
                let data = D3D11_SUBRESOURCE_DATA {
                    pSysMem: colours.as_ptr().cast(),
                    ..Default::default()
                };
                let mut buffer = None;
                device.CreateBuffer(&desc, Some(&data), Some(&mut buffer))?;
                let views = surfaces.iter().map(view).collect::<Result<_>>()?;
                Ok(Plane { views, colours: buffer.unwrap(), share })
            };
            let planes = planes(desc.Format).into_iter().map(plane).collect::<Result<_>>()?;

            let (mut vertex, mut pixel) = (None, None);
            device.CreateVertexShader(VERTEX, None, Some(&mut vertex))?;
            device.CreatePixelShader(PIXEL, None, Some(&mut pixel))?;

            let desc = D3D11_SAMPLER_DESC {
                Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                ..Default::default()
            };
            let mut sampler = None;
            device.CreateSamplerState(&desc, Some(&mut sampler))?;

            let mut desc = D3D11_BLEND_DESC::default();
            desc.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                BlendEnable: true.into(),
                SrcBlend: D3D11_BLEND_ONE,
                DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOp: D3D11_BLEND_OP_ADD,
                SrcBlendAlpha: D3D11_BLEND_ONE,
                DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOpAlpha: D3D11_BLEND_OP_ADD,
                RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
            };
            let mut blend = None;
            device.CreateBlendState(&desc, Some(&mut blend))?;

            // The cursor must not hang over into the bars beside the picture.
            let desc = D3D11_RASTERIZER_DESC {
                FillMode: D3D11_FILL_SOLID,
                CullMode: D3D11_CULL_NONE,
                DepthClipEnable: true.into(),
                ScissorEnable: true.into(),
                ..Default::default()
            };
            let mut raster = None;
            device.CreateRasterizerState(&desc, Some(&mut raster))?;

            Ok(Self {
                context: context.clone(),
                vertex: vertex.unwrap(),
                pixel: pixel.unwrap(),
                sampler: sampler.unwrap(),
                blend: blend.unwrap(),
                raster: raster.unwrap(),
                planes,
            })
        }
    }

    /// Draws `shape` on surface `index`. `to` holds its left and upper edge, its
    /// width and its height. Only what lies inside `bounds` is drawn.
    pub fn draw(&self, index: usize, shape: &ID3D11ShaderResourceView, to: [f32; 4], bounds: RECT) {
        let context = &self.context;
        // SAFETY: plain state changes with objects of the same device. Nothing
        // stays bound, because the encoder reads the surface next.
        unsafe {
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.VSSetShader(&self.vertex, None);
            context.RSSetState(&self.raster);
            context.PSSetShader(&self.pixel, None);
            context.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            context.PSSetShaderResources(0, Some(&[Some(shape.clone())]));
            context.OMSetBlendState(&self.blend, None, u32::MAX);
            for plane in &self.planes {
                let [x, y, w, h] = to.map(|v| v / plane.share);
                let edge = |v: i32| (v as f32 / plane.share) as i32;
                context.RSSetViewports(Some(&[D3D11_VIEWPORT {
                    TopLeftX: x,
                    TopLeftY: y,
                    Width: w,
                    Height: h,
                    MinDepth: 0.0,
                    MaxDepth: 1.0,
                }]));
                context.RSSetScissorRects(Some(&[RECT {
                    left: edge(bounds.left),
                    top: edge(bounds.top),
                    right: edge(bounds.right),
                    bottom: edge(bounds.bottom),
                }]));
                context.PSSetConstantBuffers(0, Some(&[Some(plane.colours.clone())]));
                context.OMSetRenderTargets(Some(&[Some(plane.views[index].clone())]), None);
                context.Draw(3, 0);
            }
            context.OMSetRenderTargets(None, None);
            context.PSSetShaderResources(0, Some(&[None]));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::processor::{
        Processor,
        tests::{BGRA, ENCODER, TARGET, pixel, texture},
    };

    /// A cursor with solid colours on its left half and see-through ones on its
    /// right. The video processor draws the same thing, so it is the judge.
    #[test]
    #[ignore = "needs a GPU"]
    fn it_draws_what_the_video_processor_draws() {
        let target = crate::Target::open("").unwrap();
        let (device, context) = (&target.device, &target.context);
        // The picture fills the middle of the output, with bars beside it.
        let (from, to) = ((320, 240), (640, 360));
        let desktop = vec![0xff30_60a0; 320 * 240];
        let desktop = texture(device, from, BGRA, TARGET, Some(&desktop)).unwrap();
        let shape = |alpha: u32, dim: u32| -> Vec<u32> {
            let half = |solid: u32, seen: u32| [[solid; 16], [seen; 16]].concat();
            let row = |c: u32| half(0xff00_0000 | c, (alpha << 24) | (c / 0xff * dim));
            [0xff_ffff, 0xff_0000, 0x00_ff00, 0x00_00ff].map(|c| row(c).repeat(8)).concat()
        };
        let bind = TARGET | D3D11_BIND_SHADER_RESOURCE.0;
        let straight = texture(device, (32, 32), BGRA, bind, Some(&shape(0x80, 0xff))).unwrap();
        let multiplied = texture(device, (32, 32), BGRA, bind, Some(&shape(0x80, 0x80))).unwrap();
        let mut view = None;
        unsafe { device.CreateShaderResourceView(&multiplied, None, Some(&mut view)).unwrap() };
        let view = view.unwrap();
        for format in [
            DXGI_FORMAT_NV12,
            DXGI_FORMAT_P010,
            DXGI_FORMAT_AYUV,
            DXGI_FORMAT_Y410,
            DXGI_FORMAT_B8G8R8A8_UNORM,
        ] {
            let bind = if format == BGRA { TARGET } else { ENCODER };
            let surfaces = [0, 1].map(|_| texture(device, to, format, bind, None).unwrap());
            let processor = Processor::new(device, context, from, 0, to, false, &surfaces).unwrap();
            let overlay = Overlay::new(device, context, &surfaces).unwrap();
            // In the middle, over the left edge and over the lower right corner.
            for (x, y) in [(100, 100), (-20, 40), (304, 224)] {
                let area = RECT { left: x, top: y, right: x + 32, bottom: y + 32 };
                let input = |texture| processor.input(texture).unwrap();
                processor.convert(input(&desktop), Some((input(&straight), area)), 0).unwrap();
                processor.convert(input(&desktop), None, 1).unwrap();
                let (place, bounds) = processor.place(area);
                overlay.draw(1, &view, place, bounds);
                // The middle of each field, and what lies around the cursor.
                for (dx, dy) in (-1..5).flat_map(|n| [8, 24, 40].map(|dx| (dx, n * 8 + 4))) {
                    let at = |v: i32, start: f32, limit: i32| {
                        (start + v as f32 * 1.5).clamp(0.0, limit as f32 - 2.0) as usize
                    };
                    let (px, py) = (at(dx, place[0], 640), at(dy, place[1], 360));
                    let [wanted, seen] = [0, 1].map(|i| pixel(&target, &surfaces[i], px, py));
                    let limit =
                        if matches!(format, DXGI_FORMAT_P010 | DXGI_FORMAT_Y410) { 12 } else { 3 };
                    let near = wanted.iter().zip(seen).all(|(a, b)| a.abs_diff(b) <= limit);
                    assert!(near, "{format:?} {x},{y} at {px},{py}: {wanted:?}, not {seen:?}");
                }
            }
        }
    }
}
