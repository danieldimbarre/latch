//! DXGI desktop duplication.

use std::time::Duration;

use windows::{
    Win32::Graphics::{
        Direct3D11::{D3D11_TEXTURE2D_DESC, ID3D11Device, ID3D11Texture2D},
        Dxgi::{
            Common::{
                DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_MODE_ROTATION_ROTATE90,
                DXGI_MODE_ROTATION_ROTATE180, DXGI_MODE_ROTATION_ROTATE270,
            },
            DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO, IDXGIOutput5, IDXGIOutputDuplication,
            IDXGIResource,
        },
    },
    core::Interface,
};

use crate::{Error, Target, cursor::Cursor, overlay::Overlay, processor::Processor};

pub struct Duplication {
    device: ID3D11Device,
    duplication: IDXGIOutputDuplication,
    processor: Processor,
    cursor: Option<Cursor>,
    /// Draws the cursor. Without it the video processor has to.
    overlay: Option<Overlay>,
    /// Whether the desktop has the size of the recording and stands upright.
    same: bool,
    /// Set until the first picture arrives.
    fresh: bool,
}

/// A new picture of the screen. Windows gets it back when this is dropped, and
/// cannot copy the next one into it before that. On a busy GPU, keeping it until
/// the next tick loses pictures.
pub struct Picture<'a> {
    source: &'a Duplication,
    desktop: ID3D11Texture2D,
    /// How many appeared on the screen since the last one. Zero if only the
    /// cursor changed.
    pub count: u32,
    _held: Held,
}

struct Held(IDXGIOutputDuplication);

impl Drop for Held {
    fn drop(&mut self) {
        // SAFETY: a frame was acquired.
        let _ = unsafe { self.0.ReleaseFrame() };
    }
}

impl Duplication {
    /// Starts capturing into `surfaces`, all of size `to`.
    pub fn new(
        target: &Target,
        to: (u32, u32),
        stretch: bool,
        surfaces: &[ID3D11Texture2D],
        cursor: bool,
    ) -> Result<Self, Error> {
        // SAFETY: the output belongs to the adapter of the device.
        let duplication = unsafe {
            let output: IDXGIOutput5 = target.output.cast()?;
            // Asking for eight bit makes Windows convert HDR desktops.
            output.DuplicateOutput1(&target.device, 0, &[DXGI_FORMAT_B8G8R8A8_UNORM])?
        };
        // The picture of a rotated monitor arrives as the panel scans it, but
        // the cursor in the coordinates of the desktop.
        let turns = match unsafe { duplication.GetDesc() }.Rotation {
            DXGI_MODE_ROTATION_ROTATE90 => 1,
            DXGI_MODE_ROTATION_ROTATE180 => 2,
            DXGI_MODE_ROTATION_ROTATE270 => 3,
            _ => 0,
        };
        let from = (target.monitor.width, target.monitor.height);
        let (device, context) = (&target.device, &target.context);
        let processor = Processor::new(device, context, from, turns, to, stretch, surfaces)?;
        let overlay = if cursor { Overlay::new(device, context, surfaces).ok() } else { None };
        Ok(Self {
            device: target.device.clone(),
            duplication,
            processor,
            cursor: cursor.then(|| Cursor::new(overlay.is_some())),
            overlay,
            same: turns == 0 && from == to,
            fresh: true,
        })
    }

    /// What this capture needs but the driver cannot do.
    pub fn missing(&self) -> Option<&'static str> {
        match &self.processor {
            p if !p.rotates => Some("turn the picture of this monitor upright"),
            p if !p.blends && self.overlay.is_none() && self.cursor.is_some() => {
                Some("draw the cursor")
            }
            _ => None,
        }
    }

    /// The next picture, as soon as the desktop changes within `wait`. A waiting
    /// thread costs nothing.
    pub fn next(&mut self, wait: Duration) -> Result<Option<Picture<'_>>, Error> {
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource: Option<IDXGIResource> = None;
        let wait = wait.as_millis() as u32;
        // SAFETY: both out pointers are valid.
        match unsafe { self.duplication.AcquireNextFrame(wait, &mut info, &mut resource) } {
            Ok(()) => {}
            Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(None),
            Err(e) => return Err(e.into()),
        }
        let held = Held(self.duplication.clone());
        let mut changed = info.LastPresentTime != 0 || self.fresh;
        if let Some(cursor) = &mut self.cursor
            && info.LastMouseUpdateTime != 0
        {
            cursor.moved(&info.PointerPosition);
            if info.PointerShapeBufferSize > 0 {
                cursor.load(&self.device, &self.duplication, info.PointerShapeBufferSize)?;
            }
            changed = true;
        }
        let Some(resource) = resource.filter(|_| changed) else { return Ok(None) };
        let desktop: ID3D11Texture2D = resource.cast()?;
        if info.LastPresentTime == 0 && !self.fresh && !self.usual(&desktop) {
            // The cursor shows up in its new place with the next picture.
            return Ok(None);
        }
        self.fresh = false;
        Ok(Some(Picture { source: self, desktop, count: info.AccumulatedFrames, _held: held }))
    }

    /// Whether this is the kind of texture that was asked for. Some drivers
    /// hand over something else when only the cursor moved.
    fn usual(&self, desktop: &ID3D11Texture2D) -> bool {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: the out pointer is valid.
        unsafe { desktop.GetDesc(&mut desc) };
        desc.Format == DXGI_FORMAT_B8G8R8A8_UNORM && (desc.Width, desc.Height) == self.processor.raw
    }
}

impl Picture<'_> {
    /// The picture itself, if nothing has to be done to it before it is encoded
    /// in the format of the screen.
    pub fn plain(&self) -> Option<&ID3D11Texture2D> {
        let cursor = self.source.cursor.as_ref().and_then(Cursor::visible);
        let plain = self.source.same && cursor.is_none() && self.source.usual(&self.desktop);
        plain.then_some(&self.desktop)
    }

    /// Fills surface `index`.
    pub fn convert(&self, index: usize) -> Result<(), Error> {
        let Duplication { processor, cursor, overlay, .. } = self.source;
        let desktop = processor.input(&self.desktop)?;
        match (cursor.as_ref().and_then(Cursor::visible), overlay) {
            (Some(shape), Some(overlay)) => {
                processor.convert(desktop, None, index)?;
                let (to, bounds) = processor.place(shape.area);
                overlay.draw(index, shape.view, to, bounds);
            }
            (Some(shape), None) => {
                let cursor = (processor.input(shape.texture)?, shape.area);
                processor.convert(desktop, Some(cursor), index)?;
            }
            (None, _) => processor.convert(desktop, None, index)?,
        }
        Ok(())
    }
}
