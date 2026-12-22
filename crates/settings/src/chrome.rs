//! The frame that Windows draws around the window: black, with nothing but the
//! three buttons. It stays a real title bar, so snapping, dragging, the system
//! menu and screen readers work as everywhere else.

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::{
    Foundation::{COLORREF, HWND},
    Graphics::Dwm::{
        DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWINDOWATTRIBUTE,
        DwmSetWindowAttribute,
    },
    UI::Controls::{
        SetWindowThemeAttribute, WTA_NONCLIENT, WTA_OPTIONS, WTNCA_NODRAWCAPTION, WTNCA_NODRAWICON,
    },
};

pub fn blacken(window: &impl HasWindowHandle, border: [u8; 3]) {
    let Ok(RawWindowHandle::Win32(handle)) = window.window_handle().map(|h| h.as_raw()) else {
        return;
    };
    let window = HWND(handle.hwnd.get() as *mut _);
    let set = |attribute: DWMWINDOWATTRIBUTE, value: u32| {
        // SAFETY: each of these attributes is four bytes long. Windows 10 does
        // not know the colours and refuses them.
        let _ = unsafe { DwmSetWindowAttribute(window, attribute, (&raw const value).cast(), 4) };
    };
    set(DWMWA_USE_IMMERSIVE_DARK_MODE, 1);
    set(DWMWA_CAPTION_COLOR, COLORREF(0).0);
    let [r, g, b] = border.map(u32::from);
    set(DWMWA_BORDER_COLOR, COLORREF(b << 16 | g << 8 | r).0);
    let hide = WTNCA_NODRAWCAPTION | WTNCA_NODRAWICON;
    let options = WTA_OPTIONS { dwFlags: hide, dwMask: hide };
    // SAFETY: the size belongs to the structure.
    let _ = unsafe {
        SetWindowThemeAttribute(
            window,
            WTA_NONCLIENT,
            (&raw const options).cast(),
            size_of::<WTA_OPTIONS>() as u32,
        )
    };
}
