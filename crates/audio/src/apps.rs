//! Finds the processes behind application names.

use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0},
        Media::Audio::*,
        System::{
            Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx},
            Diagnostics::ToolHelp::*,
            ProcessStatus::K32EnumProcesses,
            Threading::{
                OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
                PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW, WaitForSingleObject,
            },
        },
    },
    core::{Interface, PWSTR},
};

/// A running process. While the handle is open its id cannot be reused.
pub struct Process {
    pub pid: u32,
    handle: HANDLE,
}

impl Process {
    /// Finds the root of the process tree that runs `name`. Browsers and chat
    /// programs play sound in a child process, which is part of that tree.
    pub fn find(name: &str) -> Option<Self> {
        let all = snapshot();
        let matches = |pid: u32| all.iter().any(|p| p.0 == pid && p.2.eq_ignore_ascii_case(name));
        let pid = all.iter().find(|p| matches(p.0) && !matches(p.1))?.0;
        // SAFETY: the handle is closed on drop.
        let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid).ok()? };
        Some(Self { pid, handle })
    }

    pub fn is_running(&self) -> bool {
        // SAFETY: the handle is open.
        unsafe { WaitForSingleObject(self.handle, 0) != WAIT_OBJECT_0 }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        // SAFETY: closed exactly once.
        let _ = unsafe { CloseHandle(self.handle) };
    }
}

/// Id, parent id and executable name of every process.
fn snapshot() -> Vec<(u32, u32, String)> {
    let mut all = Vec::new();
    // SAFETY: the structure has its size set, as the API requires.
    unsafe {
        let Ok(list) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return all };
        let mut entry =
            PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(list, &mut entry).is_ok();
        while more {
            let len = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(0);
            let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
            all.push((entry.th32ProcessID, entry.th32ParentProcessID, name));
            more = Process32NextW(list, &mut entry).is_ok();
        }
        let _ = CloseHandle(list);
    }
    all
}

/// Notices when processes started or ended. Listing ids is far cheaper than a
/// snapshot, so this decides whether a search is worth it.
#[derive(Default)]
pub struct Watch(Vec<u32>);

impl Watch {
    pub fn changed(&mut self) -> bool {
        let mut ids = vec![0u32; self.0.len().max(256) * 2];
        let mut bytes = 0;
        // SAFETY: the size of the buffer is passed along.
        let ok = unsafe {
            K32EnumProcesses(ids.as_mut_ptr(), size_of_val(&ids[..]) as u32, &mut bytes).as_bool()
        };
        ids.truncate(bytes as usize / 4);
        let changed = !ok || ids != self.0;
        self.0 = ids;
        changed
    }
}

/// Executables with an audio session, for the settings window.
pub fn playing() -> std::result::Result<Vec<String>, crate::Error> {
    // SAFETY: COM objects are released before the function returns.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device = devices.GetDefaultAudioEndpoint(eRender, eConsole)?;
        let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None)?;
        let sessions = manager.GetSessionEnumerator()?;
        let mut names = Vec::new();
        for i in 0..sessions.GetCount()? {
            let session: IAudioSessionControl2 = sessions.GetSession(i)?.cast()?;
            let Ok(pid) = session.GetProcessId() else { continue };
            names.extend(name(pid));
        }
        names.sort_by_key(|n| n.to_lowercase());
        names.dedup();
        Ok(names)
    }
}

/// File name of the executable of a process.
fn name(pid: u32) -> Option<String> {
    let mut path = [0u16; 1024];
    let mut len = path.len() as u32;
    // SAFETY: the handle is closed below and the buffer size is passed along.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let to = PWSTR(path.as_mut_ptr());
        let result = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, to, &mut len);
        let _ = CloseHandle(process);
        result.ok()?;
    }
    String::from_utf16_lossy(&path[..len as usize]).rsplit('\\').next().map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_root_of_this_test() {
        let exe = std::env::current_exe().unwrap();
        let found = Process::find(exe.file_name().unwrap().to_str().unwrap()).unwrap();
        assert_eq!(found.pid, std::process::id());
        assert!(found.is_running());
        assert!(Process::find("this-does-not-exist.exe").is_none());
    }

    #[test]
    fn ended_processes_are_noticed() {
        let mut child = std::process::Command::new("cmd")
            .args(["/c", "pause"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        // SAFETY: the child is running, so its id is valid.
        let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, child.id()).unwrap() };
        let process = Process { pid: child.id(), handle };
        assert!(process.is_running());
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(!process.is_running());
    }
}
