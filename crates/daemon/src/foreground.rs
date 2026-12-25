//! Which program is active, and whether it covers the monitor that is recorded.

use std::path::PathBuf;

use windows::{
    Win32::{
        Foundation::{CloseHandle, HWND, LPARAM, RECT},
        Graphics::{
            Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
            Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW},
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
    core::{BOOL, HSTRING, PWSTR, w},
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

struct Monitor {
    name: String,
    primary: bool,
    area: RECT,
}

/// The monitors that make up the desktop.
fn monitors() -> Vec<Monitor> {
    unsafe extern "system" fn add(monitor: HMONITOR, _: HDC, _: *mut RECT, to: LPARAM) -> BOOL {
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(monitor, (&raw mut info).cast()).as_bool() {
            let end = info.szDevice.iter().position(|c| *c == 0).unwrap_or(info.szDevice.len());
            (*(to.0 as *mut Vec<Monitor>)).push(Monitor {
                name: String::from_utf16_lossy(&info.szDevice[..end]),
                primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
                area: info.monitorInfo.rcMonitor,
            });
        }
        true.into()
    }
    let mut found = Vec::new();
    // SAFETY: Windows calls the function only until this call returns.
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(add), LPARAM(&raw mut found as isize));
    }
    found
}

/// Whether a window covers the whole monitor called `wanted`. The primary monitor
/// takes the place of one that is not connected, and is meant by an empty name.
fn covers(window: RECT, wanted: &str, monitors: &[Monitor]) -> bool {
    let named = monitors.iter().find(|m| m.name == wanted);
    named.or_else(|| monitors.iter().find(|m| m.primary)).is_some_and(|m| {
        window.left <= m.area.left
            && window.top <= m.area.top
            && window.right >= m.area.right
            && window.bottom >= m.area.bottom
    })
}

/// Whether the active window covers the whole monitor that is recorded, taskbar
/// included. `wanted` is the monitor in the configuration.
pub fn is_fullscreen(wanted: &str) -> bool {
    let mut area = RECT::default();
    // SAFETY: a window that disappears makes the calls fail, nothing else.
    unsafe {
        let window = GetForegroundWindow();
        // A maximised window covers everything if the taskbar hides itself.
        if window.is_invalid()
            || IsZoomed(window).as_bool()
            || SHELL.contains(&class(window).as_str())
        {
            return false;
        }
        let (to, size) = ((&raw mut area).cast(), size_of::<RECT>() as u32);
        if DwmGetWindowAttribute(window, DWMWA_EXTENDED_FRAME_BOUNDS, to, size).is_err() {
            return false;
        }
    }
    covers(area, wanted, &monitors())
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
        let area = |left, top, width, height| RECT {
            left,
            top,
            right: left + width,
            bottom: top + height,
        };
        let monitor = |name: &str, primary, area| Monitor { name: name.into(), primary, area };
        let (one, two) = (area(0, 0, 1920, 1080), area(1920, 0, 2560, 1440));
        let all = [monitor("two", false, two), monitor("one", true, one)];
        for (window, on_one, on_two) in [
            (one, true, false),
            (two, false, true),
            (area(0, 0, 4480, 1440), true, true),
            (area(0, 0, 1920, 1040), false, false),
        ] {
            assert_eq!(covers(window, "one", &all), on_one);
            assert_eq!(covers(window, "two", &all), on_two);
            // The primary monitor.
            assert_eq!(covers(window, "", &all), on_one);
            assert_eq!(covers(window, "not connected", &all), on_one);
        }
        assert!(!covers(one, "", &[]));
    }

    #[test]
    fn knows_the_monitors_by_the_names_in_the_configuration() {
        let found = monitors();
        for monitor in latch_capture::monitors().unwrap_or_default() {
            let same = found.iter().find(|m| m.name == monitor.id).expect(&monitor.id);
            assert_eq!(same.primary, monitor.primary);
            assert!(covers(same.area, &monitor.id, &found));
        }
    }

    #[test]
    fn reads_the_description_of_a_system_program() {
        let path = std::path::Path::new(r"C:\Windows\System32\cmd.exe");
        assert!(description(path).unwrap().contains("Windows"));
        assert_eq!(description(std::path::Path::new(r"C:\missing.exe")), None);
    }
}
