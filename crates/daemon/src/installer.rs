//! What the installer needs: files can only be replaced or removed while
//! nothing runs from them.

use std::os::windows::io::AsRawHandle;

use latch_core::ipc::{self, Request};
use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE, LPARAM, WPARAM},
        System::{
            Pipes::GetNamedPipeServerProcessId,
            Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
        },
        UI::WindowsAndMessaging::{FindWindowW, GetWindowThreadProcessId, PostMessageW, WM_CLOSE},
    },
    core::Result,
};

/// How long the settings window may take to close.
const WINDOW_MS: u32 = 20_000;
/// The daemon finishes its clips first. One of several gigabytes takes about a
/// minute, and another one may be waiting.
const DAEMON_MS: u32 = 180_000;

/// Closes the settings window and the daemon, and waits for each of them to end.
pub fn close_everything() {
    // SAFETY: the window may vanish at any time, which only gives errors.
    unsafe {
        if let Ok(window) = FindWindowW(None, crate::app::SETTINGS_TITLE) {
            let mut id = 0;
            GetWindowThreadProcessId(window, Some(&mut id));
            let process = open(id);
            let _ = PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0));
            wait(process, WINDOW_MS);
        }
    }
    let pipe = std::fs::OpenOptions::new().read(true).write(true).open(ipc::pipe_name());
    let Ok(mut pipe) = pipe else { return };
    let mut id = 0;
    // SAFETY: the handle belongs to the open pipe.
    let process = unsafe {
        let _ = GetNamedPipeServerProcessId(HANDLE(pipe.as_raw_handle()), &mut id);
        open(id)
    };
    if ipc::send(&mut pipe, &Request::Quit).is_ok() {
        wait(process, DAEMON_MS);
    }
}

fn open(id: u32) -> Result<HANDLE> {
    // SAFETY: a process that is gone gives an error.
    unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, id) }
}

fn wait(process: Result<HANDLE>, limit_ms: u32) {
    let Ok(process) = process else { return };
    // SAFETY: the handle is open until it is closed here.
    unsafe {
        WaitForSingleObject(process, limit_ms);
        let _ = CloseHandle(process);
    }
}
