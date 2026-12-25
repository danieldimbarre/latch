//! Which program is active, and whether it covers the monitor that is recorded.

use std::{ffi::c_void, path::PathBuf};

use windows::{
    Win32::{
        Foundation::{CloseHandle, HWND, RECT},
        Graphics::{
            Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
            Gdi::{
                DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW, GetMonitorInfoW,
                MONITOR_DEFAULTTONEAREST, MONITORINFO, MONITORINFOEXW, MonitorFromWindow,
            },
        },
        Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW},
        System::Threading::{
            OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
            QueryFullProcessImageNameW,
        },
        UI::WindowsAndMessaging::{
            GetClassNameW, GetForegroundWindow, GetWindowThreadProcessId, IsZoomed,
            MONITORINFOF_PRIMARY,
        },
    },
    core::{HSTRING, PWSTR, w},
};

use crate::clip::safe_name;

/// Windows of the shell, which cover the monitor but are not a game.
const SHELL: [&str; 4] = ["Progman", "WorkerW", "Shell_TrayWnd", "XamlExplorerHostIslandWindow"];

fn class(window: HWND) -> String {
    let mut name = [0u16; 64];
    // SAFETY: the buffer length is known from the slice.
    let len = unsafe { GetClassNameW(window, &mut name) } as usize;
    String::from_utf16_lossy(&name[..len])
}

/// Whether a monitor of this name is connected and in use.
fn is_connected(name: &str) -> bool {
    let mut mode = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
    // SAFETY: the size of the structure is set, as the call requires.
    let found = unsafe {
        EnumDisplaySettingsW(&HSTRING::from(name), ENUM_CURRENT_SETTINGS, &mut mode).as_bool()
    };
    found && mode.dmPelsWidth > 0
}

/// Whether the monitor `name` is the one that is recorded when the configuration
/// asks for `wanted`: empty for the primary monitor, which also stands in for one
/// that is not connected.
fn is_recorded(name: &str, primary: bool, wanted: &str) -> bool {
    name == wanted || (primary && (wanted.is_empty() || !is_connected(wanted)))
}

/// Whether the active window covers the whole monitor that is recorded, taskbar
/// included. `wanted` is the monitor in the configuration.
pub fn is_fullscreen(wanted: &str) -> bool {
    // SAFETY: a window that disappears makes the calls fail, nothing else.
    unsafe {
        let window = GetForegroundWindow();
        if window.is_invalid() || SHELL.contains(&class(window).as_str()) {
            return false;
        }
        let mut area = RECT::default();
        let to: *mut c_void = (&raw mut area).cast();
        let size = size_of::<RECT>() as u32;
        if DwmGetWindowAttribute(window, DWMWA_EXTENDED_FRAME_BOUNDS, to, size).is_err() {
            return false;
        }
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        let monitor = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
        if !GetMonitorInfoW(monitor, (&raw mut info).cast::<MONITORINFO>()).as_bool() {
            return false;
        }
        let end = info.szDevice.iter().position(|c| *c == 0).unwrap_or(info.szDevice.len());
        let name = String::from_utf16_lossy(&info.szDevice[..end]);
        let primary = info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0;
        if !is_recorded(&name, primary, wanted) {
            return false;
        }
        let all = info.monitorInfo.rcMonitor;
        let covers = area.left <= all.left
            && area.top <= all.top
            && area.right >= all.right
            && area.bottom >= all.bottom;
        // A maximised window covers everything if the taskbar hides itself.
        covers && !IsZoomed(window).as_bool()
    }
}

/// A file name for the active program: its description or, if it has none, the
/// name of the executable.
pub fn program() -> String {
    let Some(path) = path() else { return "Desktop".into() };
    let stem = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    if stem.eq_ignore_ascii_case("explorer") {
        return "Desktop".into();
    }
    let name = description(&path).filter(|d| !d.trim().is_empty()).unwrap_or(stem);
    safe_name(&name)
}

fn path() -> Option<PathBuf> {
    let mut path = [0u16; 1024];
    let mut len = path.len() as u32;
    // SAFETY: the handle is closed and the buffer size is passed along.
    unsafe {
        let window = GetForegroundWindow();
        let mut pid = 0;
        GetWindowThreadProcessId(window, Some(&mut pid));
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let to = PWSTR(path.as_mut_ptr());
        let result = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, to, &mut len);
        let _ = CloseHandle(process);
        result.ok()?;
    }
    Some(String::from_utf16_lossy(&path[..len as usize]).into())
}

/// `FileDescription` from the version resource.
fn description(path: &std::path::Path) -> Option<String> {
    let path = HSTRING::from(path);
    // SAFETY: `data` outlives the pointers into it.
    unsafe {
        let size = GetFileVersionInfoSizeW(&path, None);
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        GetFileVersionInfoW(&path, None, size, data.as_mut_ptr().cast()).ok()?;
        let (mut found, mut len) = (std::ptr::null_mut(), 0);
        let table = w!(r"\VarFileInfo\Translation");
        VerQueryValueW(data.as_ptr().cast(), table, &mut found, &mut len).ok().ok()?;
        if len < 4 {
            return None;
        }
        let [language, codepage] = *found.cast::<[u16; 2]>();
        let key = format!(r"\StringFileInfo\{language:04x}{codepage:04x}\FileDescription");
        let key = HSTRING::from(key);
        VerQueryValueW(data.as_ptr().cast(), &key, &mut found, &mut len).ok().ok()?;
        let text = std::slice::from_raw_parts(found.cast::<u16>(), len as usize);
        Some(String::from_utf16_lossy(text).trim_end_matches('\0').to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_recorded_monitor_counts() {
        let (one, two, missing) = (r"\\.\DISPLAY1", r"\\.\DISPLAY2", r"\\.\DISPLAY99");
        assert!(is_recorded(one, true, "") && !is_recorded(two, false, ""));
        assert!(is_recorded(two, false, two) && !is_recorded(two, false, one));
        // The primary monitor replaces one that is missing, but no other.
        assert!(is_recorded(one, true, missing) && !is_recorded(two, false, missing));
        for monitor in latch_capture::monitors().unwrap_or_default() {
            assert!(!is_recorded("the primary one", true, &monitor.id), "{}", monitor.id);
        }
    }

    #[test]
    fn reads_the_description_of_a_system_program() {
        let path = std::path::Path::new(r"C:\Windows\System32\cmd.exe");
        assert!(description(path).unwrap().contains("Windows"));
        assert_eq!(description(std::path::Path::new(r"C:\missing.exe")), None);
    }
}
