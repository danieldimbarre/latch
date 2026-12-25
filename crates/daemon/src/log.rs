//! A small log file. A program without a console cannot show its errors.

use std::{
    fmt,
    fs::{File, OpenOptions},
    io::Write,
    path::Path,
    sync::{Mutex, OnceLock},
};

use windows::Win32::System::SystemInformation::GetLocalTime;

static FILE: OnceLock<Mutex<File>> = OnceLock::new();

/// A file with more bytes than this is emptied when the daemon starts.
const LIMIT: u64 = 256 << 10;

pub fn open(path: &Path) {
    let large = std::fs::metadata(path).is_ok_and(|m| m.len() > LIMIT);
    let mut options = OpenOptions::new();
    options.create(true).append(!large).write(true).truncate(large);
    if let Ok(file) = options.open(path) {
        let _ = FILE.set(Mutex::new(file));
    }
}

pub fn write(line: fmt::Arguments<'_>) {
    // SAFETY: returns a plain structure.
    let t = unsafe { GetLocalTime() };
    let stamp = format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    );
    if cfg!(debug_assertions) {
        eprintln!("{stamp} {line}");
    }
    if let Some(file) = FILE.get() {
        let _ = writeln!(file.lock().unwrap(), "{stamp} {line}");
    }
}

#[macro_export]
macro_rules! log {
    ($($arg:tt)*) => { $crate::log::write(format_args!($($arg)*)) };
}
