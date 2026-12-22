//! Starting with Windows, through the `Run` key of the user.

use windows::{
    Win32::{
        Foundation::ERROR_FILE_NOT_FOUND,
        System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegDeleteKeyValueW, RegSetKeyValueW},
    },
    core::{HSTRING, PCWSTR, Result, w},
};

const KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const NAME: PCWSTR = w!("Latch");

pub fn set(enabled: bool) -> Result<()> {
    // SAFETY: the value is a terminated string and its size includes the end.
    unsafe {
        if !enabled {
            return match RegDeleteKeyValueW(HKEY_CURRENT_USER, KEY, NAME) {
                e if e == ERROR_FILE_NOT_FOUND => Ok(()),
                e => e.ok(),
            };
        }
        let exe = std::env::current_exe().map_err(windows::core::Error::from)?;
        let command = HSTRING::from(format!("\"{}\"", exe.display()));
        let bytes = (command.len() as u32 + 1) * 2;
        let data = Some(command.as_ptr().cast());
        RegSetKeyValueW(HKEY_CURRENT_USER, KEY, NAME, REG_SZ.0, data, bytes).ok()
    }
}
