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

use crate::{Error, Grab, Target, cursor::Cursor, overlay::Overlay, processor::Processor};

pub struct Duplication {
    device: ID3D11Device,
    duplication: IDXGIOutputDuplication,
    processor: Processor,
    cursor: Option<Cursor>,
    /// Draws the cursor. Without it the video processor has to.
    overlay: Option<Overlay>,
    /// Set until the first picture arrives.
    fresh: bool,
}

/// Gives the frame back in any case. Windows cannot compose the next frame
/// into this image while it is held. On a busy GPU, holding it until the next
/// tick loses frames.
struct Held<'a>(&'a IDXGIOutputDuplication);

impl Drop for Held<'_> {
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

    /// Fills surface `index` if the desktop changed, or as soon as it does
    /// within `wait`. A waiting thread costs nothing.
    pub fn grab(&mut self, index: usize, wait: Duration) -> Result<Grab, Error> {
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource: Option<IDXGIResource> = None;
        let wait = wait.as_millis() as u32;
        // SAFETY: both out pointers are valid.
        match unsafe { self.duplication.AcquireNextFrame(wait, &mut info, &mut resource) } {
            Ok(()) => {}
            Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(Grab::Unchanged),
            Err(e) => return Err(e.into()),
        }
        let _held = Held(&self.duplication);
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
        let Some(resource) = resource.filter(|_| changed) else { return Ok(Grab::Unchanged) };
        let desktop: ID3D11Texture2D = resource.cast()?;
        if info.LastPresentTime == 0 && !self.fresh && !self.usual(&desktop) {
            // The cursor shows up in its new place with the next picture.
            return Ok(Grab::Unchanged);
        }
        let desktop = self.processor.input(&desktop)?;
        let cursor = self.cursor.as_ref().and_then(Cursor::visible);
        match (cursor, &self.overlay) {
            (Some(shape), Some(overlay)) => {
                self.processor.convert(desktop, None, index)?;
                let (to, bounds) = self.processor.place(shape.area);
                overlay.draw(index, shape.view, to, bounds);
            }
            (Some(shape), None) => {
                let cursor = (self.processor.input(shape.texture)?, shape.area);
                self.processor.convert(desktop, Some(cursor), index)?;
            }
            (None, _) => self.processor.convert(desktop, None, index)?,
        }
        self.fresh = false;
        Ok(Grab::New { pictures: info.AccumulatedFrames })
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
