//! The mouse cursor. Hardware cursors are not part of the desktop image, so
//! they are kept as a small texture and drawn on every picture.

use windows::{
    Win32::{
        Foundation::RECT,
        Graphics::{
            Direct3D11::*,
            Dxgi::{
                Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC},
                DXGI_OUTDUPL_POINTER_POSITION, DXGI_OUTDUPL_POINTER_SHAPE_INFO,
                DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR, DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME,
                IDXGIOutputDuplication,
            },
        },
    },
    core::Result,
};

const CLEAR: u32 = 0;
const BLACK: u32 = 0xff00_0000;
const WHITE: u32 = 0xffff_ffff;

#[derive(Default)]
pub struct Cursor {
    /// Whether the colours are multiplied by the alpha. The overlay needs that,
    /// the video processor the opposite.
    multiplied: bool,
    texture: Option<(ID3D11Texture2D, ID3D11ShaderResourceView)>,
    size: (i32, i32),
    at: (i32, i32),
    visible: bool,
    buffer: Vec<u8>,
}

/// A cursor that is on the screen.
pub struct Shape<'a> {
    pub texture: &'a ID3D11Texture2D,
    pub view: &'a ID3D11ShaderResourceView,
    /// Its place on the desktop.
    pub area: RECT,
}

impl Cursor {
    pub fn new(multiplied: bool) -> Self {
        Self { multiplied, ..Self::default() }
    }

    pub fn moved(&mut self, position: &DXGI_OUTDUPL_POINTER_POSITION) {
        self.visible = position.Visible.as_bool();
        if self.visible {
            self.at = (position.Position.x, position.Position.y);
        }
    }

    /// The cursor, if there is something to see.
    pub fn visible(&self) -> Option<Shape<'_>> {
        let (texture, view) = self.texture.as_ref().filter(|_| self.visible)?;
        let (x, y) = self.at;
        let area = RECT { left: x, top: y, right: x + self.size.0, bottom: y + self.size.1 };
        Some(Shape { texture, view, area })
    }

    /// Loads a new shape of `bytes` bytes.
    pub fn load(
        &mut self,
        device: &ID3D11Device,
        duplication: &IDXGIOutputDuplication,
        bytes: u32,
    ) -> Result<()> {
        self.buffer.resize(bytes as usize, 0);
        let mut needed = 0;
        let mut info = DXGI_OUTDUPL_POINTER_SHAPE_INFO::default();
        // SAFETY: the buffer has the size that is passed along.
        unsafe {
            duplication.GetFramePointerShape(
                bytes,
                self.buffer.as_mut_ptr().cast(),
                &mut needed,
                &mut info,
            )?;
        }
        let (width, height, mut pixels) = decode(&info, &self.buffer);
        if self.multiplied {
            pixels.iter_mut().for_each(|pixel| *pixel = multiply(*pixel));
        }
        if is_clear(&pixels) {
            self.texture = None;
            return Ok(());
        }
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width as u32,
            Height: height as u32,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let data = D3D11_SUBRESOURCE_DATA {
            pSysMem: pixels.as_ptr().cast(),
            SysMemPitch: width as u32 * 4,
            SysMemSlicePitch: 0,
        };
        let (mut texture, mut view) = (None, None);
        // SAFETY: `pixels` holds width * height values.
        unsafe {
            device.CreateTexture2D(&desc, Some(&data), Some(&mut texture))?;
            let texture = texture.unwrap();
            device.CreateShaderResourceView(&texture, None, Some(&mut view))?;
            self.texture = view.map(|view| (texture, view));
        }
        self.size = (width as i32, height as i32);
        Ok(())
    }
}

/// Whether there is nothing to see. Some games hide the cursor with such a shape.
fn is_clear(pixels: &[u32]) -> bool {
    pixels.iter().all(|pixel| pixel >> 24 == 0)
}

/// Multiplies the colours of a pixel by its alpha.
fn multiply(pixel: u32) -> u32 {
    let alpha = pixel >> 24;
    let [blue, green, red, _] = pixel.to_le_bytes().map(|v| ((v as u32 * alpha + 127) / 255) as u8);
    u32::from_le_bytes([blue, green, red, alpha as u8])
}

/// Converts a shape to BGRA. Some cursors, most notably the text cursor,
/// invert what is below them. That would need another way of drawing, so
/// inverted pixels become black with a white outline, which is visible on any
/// colour.
fn decode(info: &DXGI_OUTDUPL_POINTER_SHAPE_INFO, data: &[u8]) -> (usize, usize, Vec<u32>) {
    let (width, pitch) = (info.Width as usize, info.Pitch as usize);
    let mono = info.Type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0 as u32;
    // Monochrome shapes store an AND mask on top of an XOR mask.
    let height = info.Height as usize / if mono { 2 } else { 1 };
    let needed = pitch * info.Height as usize;
    if width == 0 || height == 0 || data.len() < needed {
        return (0, 0, Vec::new());
    }
    let mut pixels = vec![CLEAR; width * height];
    let mut inverted = vec![false; width * height];
    for y in 0..height {
        for x in 0..width {
            let i = y * width + x;
            if mono {
                let bit = |row: usize| data[row * pitch + x / 8] >> (7 - x % 8) & 1 == 1;
                match (bit(y), bit(y + height)) {
                    (false, false) => pixels[i] = BLACK,
                    (false, true) => pixels[i] = WHITE,
                    (true, false) => {}
                    (true, true) => inverted[i] = true,
                }
                continue;
            }
            let at = y * pitch + x * 4;
            let value = u32::from_le_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]);
            if info.Type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR.0 as u32 {
                pixels[i] = value;
            } else if value >> 24 == 0 {
                // Masked colour: zero alpha replaces. Otherwise every colour
                // but black inverts.
                pixels[i] = value | BLACK;
            } else {
                inverted[i] = value & 0xff_ffff != 0;
            }
        }
    }
    for y in 0..height {
        for x in 0..width {
            if !inverted[y * width + x] {
                continue;
            }
            pixels[y * width + x] = BLACK;
            for ny in y.saturating_sub(1)..(y + 2).min(height) {
                for nx in x.saturating_sub(1)..(x + 2).min(width) {
                    let i = ny * width + nx;
                    if pixels[i] == CLEAR && !inverted[i] {
                        pixels[i] = WHITE;
                    }
                }
            }
        }
    }
    (width, height, pixels)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Dxgi::DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR;

    #[test]
    fn inverting_pixels_get_an_outline() {
        let info = DXGI_OUTDUPL_POINTER_SHAPE_INFO {
            Type: DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0 as u32,
            Width: 8,
            Height: 2,
            Pitch: 1,
            ..Default::default()
        };
        // Black, white, clear, clear, clear, inverted, clear, clear.
        let (w, h, p) = decode(&info, &[0b0011_1111, 0b0100_0100]);
        assert_eq!((w, h), (8, 1));
        assert_eq!(p, [BLACK, WHITE, CLEAR, CLEAR, WHITE, BLACK, WHITE, CLEAR]);
    }

    #[test]
    fn colours_are_multiplied_by_the_alpha() {
        for solid in [BLACK, WHITE, 0xff12_3456] {
            assert_eq!(multiply(solid), solid);
        }
        assert_eq!(multiply(0x00ff_ffff), CLEAR);
        assert_eq!(multiply(0x80ff_8000), 0x8080_4000);
    }

    #[test]
    fn short_buffers_are_ignored() {
        let info = DXGI_OUTDUPL_POINTER_SHAPE_INFO {
            Type: DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR.0 as u32,
            Width: 32,
            Height: 32,
            Pitch: 128,
            ..Default::default()
        };
        assert!(decode(&info, &[0; 100]).2.is_empty());
    }

    #[test]
    fn a_cursor_without_a_pixel_is_hidden() {
        let masked = (0..128).map(|i| if i % 4 == 3 { 0xff } else { 0 }).collect();
        // Shapes of one row, and a byte of each that makes a pixel visible.
        let shapes = [
            (DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR, 1, vec![0; 128], (3, 0xff)),
            (DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR, 1, masked, (0, 1)),
            (
                DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME,
                2,
                [[0xff; 4], [0; 4]].concat(),
                (4, 0x80),
            ),
        ];
        for (kind, rows, mut data, (at, value)) in shapes {
            let info = DXGI_OUTDUPL_POINTER_SHAPE_INFO {
                Type: kind.0 as u32,
                Width: 32,
                Height: rows,
                Pitch: data.len() as u32 / rows,
                ..Default::default()
            };
            assert!(is_clear(&decode(&info, &data).2), "{kind:?}");
            data[at] = value;
            assert!(!is_clear(&decode(&info, &data).2), "{kind:?}");
        }
    }
}
