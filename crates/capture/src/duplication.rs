//! DXGI desktop duplication.

use std::time::{Duration, Instant};

use windows::{
    Win32::Graphics::{
        Direct3D11::{D3D11_TEXTURE2D_DESC, ID3D11Device, ID3D11Texture2D},
        Dxgi::{
            Common::{
                DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_MODE_ROTATION_ROTATE90,
                DXGI_MODE_ROTATION_ROTATE180, DXGI_MODE_ROTATION_ROTATE270,
            },
            DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO, IDXGIOutput5, IDXGIOutputDuplication,
            IDXGIResource,
        },
    },
    core::Interface,
};

use crate::{
    Error, Target,
    cursor::Cursor,
    overlay::Overlay,
    processor::{Processor, turned},
};

pub struct Duplication {
    device: ID3D11Device,
    duplication: IDXGIOutputDuplication,
    /// Quarter turns until the picture stands upright.
    turns: i32,
    processor: Processor,
    /// Makes a processor for pictures of another size.
    adapt: Box<dyn Fn((u32, u32)) -> windows::core::Result<Processor>>,
    cursor: Option<Cursor>,
    /// Draws the cursor. Without it the video processor has to.
    overlay: Option<Overlay>,
    /// Whether the first picture has arrived.
    started: bool,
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
    /// When it came, as a value of the performance counter. It may have been found
    /// a little later.
    pub time: i64,
    _held: Held,
}

struct Held(IDXGIOutputDuplication);

impl Drop for Held {
    fn drop(&mut self) {
        // SAFETY: a frame was acquired.
        let _ = unsafe { self.0.ReleaseFrame() };
    }
}

/// Asks Windows for the pictures of a monitor. Then by how many quarter turns
/// they have to be turned.
fn open(target: &Target) -> Result<(IDXGIOutputDuplication, i32), Error> {
    // SAFETY: the output belongs to the adapter of the device.
    let duplication = unsafe {
        let output: IDXGIOutput5 = target.output.cast()?;
        // Asking for eight bit makes Windows convert HDR desktops.
        output.DuplicateOutput1(&target.device, 0, &[DXGI_FORMAT_B8G8R8A8_UNORM])?
    };
    // The picture of a rotated monitor arrives as the panel scans it, but the
    // cursor in the coordinates of the desktop.
    let turns = match unsafe { duplication.GetDesc() }.Rotation {
        DXGI_MODE_ROTATION_ROTATE90 => 1,
        DXGI_MODE_ROTATION_ROTATE180 => 2,
        DXGI_MODE_ROTATION_ROTATE270 => 3,
        _ => 0,
    };
    Ok((duplication, turns))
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
        let (duplication, turns) = open(target)?;
        let (device, context) = (target.device.clone(), target.context.clone());
        let overlay = if cursor { Overlay::new(&device, &context, surfaces).ok() } else { None };
        let surfaces = surfaces.to_vec();
        let adapt = Box::new(move |raw| {
            Processor::new(&device, &context, raw, turns, to, stretch, &surfaces)
        });
        Ok(Self {
            device: target.device.clone(),
            duplication,
            turns,
            processor: adapt(turned((target.monitor.width, target.monitor.height), turns))?,
            adapt,
            cursor: cursor.then(|| Cursor::new(overlay.is_some())),
            overlay,
            started: false,
        })
    }

    /// Begins once more, so that Windows hands over the picture on the screen
    /// again. The rest stays: opening the video processor takes about ten
    /// milliseconds, and a driver may forget something every time.
    pub fn again(self, target: &Target) -> Result<Self, Error> {
        // There can only be one at a time.
        drop(self.duplication);
        let (duplication, turns) = open(target)?;
        if turns != self.turns {
            return Err(Error::Interrupted);
        }
        let cursor = self.cursor.map(|_| Cursor::new(self.overlay.is_some()));
        Ok(Self { duplication, cursor, started: false, ..self })
    }

    /// Whether the first picture has arrived. That takes about two frames, even if
    /// nothing moves on the screen.
    pub fn started(&self) -> bool {
        self.started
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
    ///
    /// Windows also wakes it when the mouse moves a cursor that nobody can see,
    /// and that can happen a thousand times per second. So it looks again four
    /// times per `frame` of the recording and not at once.
    pub fn next(&mut self, wait: Duration, frame: Duration) -> Result<Option<Picture<'_>>, Error> {
        let found = keep_looking(wait, frame / 4, |rest| self.look(rest))?;
        Ok(found.map(|(desktop, info, held)| Picture {
            source: self,
            desktop,
            count: info.AccumulatedFrames,
            time: match info.LastPresentTime {
                0 => info.LastMouseUpdateTime,
                time => time,
            },
            _held: held,
        }))
    }

    /// What Windows reports next, or nothing if that does not change the picture.
    fn look(
        &mut self,
        wait: Duration,
    ) -> Result<Option<(ID3D11Texture2D, DXGI_OUTDUPL_FRAME_INFO, Held)>, Error> {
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
        let new = info.LastPresentTime != 0;
        let mut changed = new;
        if let Some(cursor) = &mut self.cursor
            && info.LastMouseUpdateTime != 0
        {
            let before = cursor.visible().is_some();
            cursor.moved(&info.PointerPosition);
            if info.PointerShapeBufferSize > 0 {
                cursor.load(&self.device, &self.duplication, info.PointerShapeBufferSize)?;
            }
            // A new capture begins with the cursor on a black picture.
            changed |= self.started && (before || cursor.visible().is_some());
        }
        let Some(resource) = resource.filter(|_| changed) else { return Ok(None) };
        let desktop: ID3D11Texture2D = resource.cast()?;
        if new {
            let (size, _) = kind(&desktop);
            if size != self.processor.raw {
                // The mode has changed after the size of the monitor was read.
                self.processor = (self.adapt)(size)?;
            }
        } else if !self.usual(&desktop) {
            // The cursor shows up in its new place with the next picture.
            return Ok(None);
        }
        self.started = true;
        Ok(Some((desktop, info, held)))
    }

    /// Whether this is the kind of texture that was asked for. Some drivers
    /// hand over something else when only the cursor moved.
    fn usual(&self, desktop: &ID3D11Texture2D) -> bool {
        kind(desktop) == (self.processor.raw, DXGI_FORMAT_B8G8R8A8_UNORM)
    }
}

/// Calls `look` with the time that is left until it finds something or `wait` is
/// over. Makes a `pause` whenever it comes back early with nothing.
fn keep_looking<T>(
    wait: Duration,
    pause: Duration,
    mut look: impl FnMut(Duration) -> Result<Option<T>, Error>,
) -> Result<Option<T>, Error> {
    let start = Instant::now();
    loop {
        if let Some(found) = look(wait.saturating_sub(start.elapsed()))? {
            return Ok(Some(found));
        }
        let rest = wait.saturating_sub(start.elapsed());
        if rest < Duration::from_millis(1) {
            return Ok(None);
        }
        std::thread::sleep(rest.min(pause));
    }
}

/// Size and format of a texture.
fn kind(texture: &ID3D11Texture2D) -> ((u32, u32), DXGI_FORMAT) {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: the out pointer is valid.
    unsafe { texture.GetDesc(&mut desc) };
    ((desc.Width, desc.Height), desc.Format)
}

impl Picture<'_> {
    /// The picture itself, if nothing has to be done to it before it is encoded
    /// in the format of the screen.
    pub fn plain(&self) -> Option<&ID3D11Texture2D> {
        let cursor = self.source.cursor.as_ref().and_then(Cursor::visible);
        let same = self.source.processor.same && self.source.usual(&self.desktop);
        (same && cursor.is_none()).then_some(&self.desktop)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::processor::tests::{BGRA, TARGET, pixel, texture};

    /// The mouse moves all the time, and nobody can see its cursor.
    #[test]
    fn a_hidden_cursor_does_not_end_the_wait() {
        let ask = |wait: u64, picture_at: Duration| {
            let (start, mut looks) = (Instant::now(), 0);
            let found = keep_looking(Duration::from_millis(wait), Duration::from_millis(4), |_| {
                looks += 1;
                Ok((start.elapsed() >= picture_at).then_some(()))
            });
            (found.unwrap().is_some(), looks, start.elapsed())
        };
        let (found, looks, _) = ask(100, Duration::from_millis(30));
        assert!(found && (2..15).contains(&looks), "{looks}");
        let (found, looks, time) = ask(100, Duration::MAX);
        assert!(!found && (2..40).contains(&looks), "{looks}");
        assert!(time >= Duration::from_millis(98), "{time:?}");
        let (found, looks, _) = ask(0, Duration::MAX);
        assert!(!found && looks == 1);
    }

    /// A new capture first hands over a black texture. And a game may change the
    /// mode right after the size of the monitor was read.
    #[test]
    #[ignore = "needs a desktop that is not black"]
    fn the_first_picture_is_the_screen() {
        for wrong in [false, true] {
            let mut target = Target::open("").unwrap();
            let size = (target.monitor.width, target.monitor.height);
            if wrong {
                (target.monitor.width, target.monitor.height) = (1100, 1080);
            }
            let surface = texture(&target.device, size, BGRA, TARGET, None).unwrap();
            let surfaces = std::slice::from_ref(&surface);
            let begun = Instant::now();
            let mut capture = Duplication::new(&target, size, false, surfaces, true).unwrap();
            for more in [true, false] {
                let opened = Instant::now();
                assert!(!capture.started());
                loop {
                    assert!(opened.elapsed() < Duration::from_secs(2), "no picture");
                    let (wait, frame) = (Duration::from_millis(100), Duration::from_millis(16));
                    if let Some(picture) = capture.next(wait, frame).unwrap() {
                        assert!(picture.source.processor.same);
                        picture.convert(0).unwrap();
                        break;
                    }
                }
                println!("the first picture took {:.1?}", opened.elapsed());
                assert!(capture.started());
                let points = (0..64).map(|i| {
                    let at = |size: u32, n: u32| (size / 16 + size / 8 * n) as usize;
                    pixel(&target, &surface, at(size.0, i % 8), at(size.1, i / 8))
                });
                assert!(points.into_iter().any(|p| p != [0; 3]), "a black picture");
                if more {
                    let black = [0; 4].repeat((size.0 * size.1) as usize);
                    unsafe {
                        let black = black.as_ptr().cast();
                        target.context.UpdateSubresource(&surface, 0, None, black, size.0 * 4, 0);
                    }
                    let start = Instant::now();
                    capture = capture.again(&target).unwrap();
                    println!("again after {:.1?}", start.elapsed());
                }
            }
            println!("both took {:.1?}", begun.elapsed());
        }
    }
}
