//! Starting with Windows, through the `Run` key of the user.

use windows::{
    Win32::{
        Foundation::ERROR_FILE_NOT_FOUND,
        System::Registry::{
            HKEY_CURRENT_USER, REG_SZ, RRF_RT_ANY, RegDeleteKeyValueW, RegGetValueW,
            RegSetKeyValueW,
        },
    },
    core::{HSTRING, PCWSTR, Result, w},
};

const KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const NAME: PCWSTR = w!("Latch");

pub fn set(enabled: bool) -> Result<()> {
    write(KEY, enabled)
}

/// Adds the entry if it is missing. The removal of Latch deletes it and keeps the
/// configuration, which may still ask for it when Latch comes back. An entry that
/// is there stays as it is.
pub fn restore() -> Result<()> {
    if is_missing(KEY) { set(true) } else { Ok(()) }
}

fn is_missing(key: PCWSTR) -> bool {
    // SAFETY: only asks whether the value exists.
    let found = unsafe { RegGetValueW(HKEY_CURRENT_USER, key, NAME, RRF_RT_ANY, None, None, None) };
    found == ERROR_FILE_NOT_FOUND
}

fn write(key: PCWSTR, enabled: bool) -> Result<()> {
    // SAFETY: the value is a terminated string and its size includes the end.
    unsafe {
        if !enabled {
            return match RegDeleteKeyValueW(HKEY_CURRENT_USER, key, NAME) {
                e if e == ERROR_FILE_NOT_FOUND => Ok(()),
                e => e.ok(),
            };
        }
        let exe = std::env::current_exe().map_err(windows::core::Error::from)?;
        let command = HSTRING::from(format!("\"{}\"", exe.display()));
        let bytes = (command.len() as u32 + 1) * 2;
        let data = Some(command.as_ptr().cast());
        RegSetKeyValueW(HKEY_CURRENT_USER, key, NAME, REG_SZ.0, data, bytes).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Registry::RegDeleteTreeW;

    #[test]
    fn a_missing_entry_is_noticed() {
        let key = w!(r"Software\Latch test");
        assert!(is_missing(key));
        write(key, true).unwrap();
        assert!(!is_missing(key));
        write(key, false).unwrap();
        assert!(is_missing(key));
        // SAFETY: only this test uses the key.
        unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, key).ok().unwrap() };
    }
}
