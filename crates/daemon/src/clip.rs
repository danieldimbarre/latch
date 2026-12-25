//! Writes a frozen replay to disk.

use std::{
    fs, io,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU32, Ordering::Relaxed},
};

use latch_core::ring::{BlockStore, PAGE, PageBuf, Snapshot};
use windows::{
    Win32::{
        Foundation::{ERROR_ALREADY_EXISTS, GENERIC_WRITE, HANDLE},
        Storage::FileSystem::{
            DELETE, FILE_ALLOCATION_INFO, FILE_DISPOSITION_INFO, FILE_END_OF_FILE_INFO,
            FILE_FLAG_NO_BUFFERING, FileAllocationInfo, FileDispositionInfo, FileEndOfFileInfo,
            MOVE_FILE_FLAGS, MoveFileExW, SetFileInformationByHandle,
        },
        System::SystemInformation::GetLocalTime,
    },
    core::HSTRING,
};

/// The file name, without its ending, of a clip that is saved now:
/// `<name> 2026-01-31 23-59-59`.
pub fn stem(name: &str) -> String {
    // SAFETY: returns a plain structure.
    let t = unsafe { GetLocalTime() };
    format!(
        "{name} {:04}-{:02}-{:02} {:02}-{:02}-{:02}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    )
}

/// Writes `header` and the blocks of `snapshot` to a new file in `folder`,
/// called `<stem>.mp4`, and returns its path.
///
/// The data goes from the buffer to the disk without the file cache. The clip
/// gets its name only when it is complete.
pub fn write(
    folder: &Path,
    stem: &str,
    header: &[u8],
    snapshot: &Snapshot,
    store: Option<&dyn BlockStore>,
) -> io::Result<PathBuf> {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    // Two clips of the same second must not share this file.
    let count = COUNT.fetch_add(1, Relaxed);
    let partial = folder.join(format!("{stem}.{}-{count}.partial", std::process::id()));
    write_all(&partial, header, snapshot, store)?;
    let result = publish(&partial, folder, stem);
    if result.is_err() {
        let _ = fs::remove_file(&partial);
    }
    result
}

/// Gives the finished file the first name that is free.
fn publish(partial: &Path, folder: &Path, stem: &str) -> io::Result<PathBuf> {
    let from = HSTRING::from(partial);
    for n in 1.. {
        let suffix = if n == 1 { String::new() } else { format!(" ({n})") };
        let path = folder.join(format!("{stem}{suffix}.mp4"));
        // Unlike `fs::rename` this never replaces a file.
        // SAFETY: both strings outlive the call.
        match unsafe { MoveFileExW(&from, &HSTRING::from(path.as_path()), MOVE_FILE_FLAGS(0)) } {
            Ok(()) => return Ok(path),
            Err(e) if e.code() == ERROR_ALREADY_EXISTS.to_hresult() => {}
            Err(e) => return Err(e.into()),
        }
    }
    unreachable!()
}

/// Sets whether Windows deletes the file when it is closed.
fn set_temporary(file: HANDLE, temporary: bool) -> windows::core::Result<()> {
    let info = FILE_DISPOSITION_INFO { DeleteFile: temporary.into() };
    // SAFETY: the structure matches the information class.
    unsafe {
        SetFileInformationByHandle(
            file,
            FileDispositionInfo,
            (&raw const info).cast(),
            size_of_val(&info) as u32,
        )
    }
}

fn write_all(
    path: &Path,
    header: &[u8],
    snapshot: &Snapshot,
    store: Option<&dyn BlockStore>,
) -> io::Result<()> {
    use io::Write;
    assert_eq!(header.len() % PAGE, 0);
    let total = header.len() as i64 + snapshot.len() as i64;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .access_mode(GENERIC_WRITE.0 | DELETE.0)
        .custom_flags(FILE_FLAG_NO_BUFFERING.0)
        .open(path)?;
    let handle = HANDLE(file.as_raw_handle());
    // An error or a crash leaves nothing behind.
    set_temporary(handle, true)?;
    // Reserving the space first keeps the file in large pieces and gives an
    // early error if the disk is full.
    let reserve = FILE_ALLOCATION_INFO { AllocationSize: total };
    // SAFETY: the structure matches the information class.
    unsafe {
        SetFileInformationByHandle(
            handle,
            FileAllocationInfo,
            (&raw const reserve).cast(),
            size_of_val(&reserve) as u32,
        )?;
    }
    let mut page = PageBuf::new();
    for part in header.chunks(page.len()) {
        page[..part.len()].copy_from_slice(part);
        file.write_all(&page[..part.len()])?;
    }
    snapshot.for_each_piece(store, |piece| file.write_all(piece))?;
    // The last block is written whole. Cut off what does not belong to the clip.
    let end = FILE_END_OF_FILE_INFO { EndOfFile: total };
    // SAFETY: as above.
    unsafe {
        SetFileInformationByHandle(
            handle,
            FileEndOfFileInfo,
            (&raw const end).cast(),
            size_of_val(&end) as u32,
        )?;
    }
    set_temporary(handle, false)?;
    Ok(())
}

/// Turns the name of a program into a valid name for a file or a folder.
pub fn safe_name(name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { ' ' } else { c })
        .take(80)
        .collect();
    let clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    let clean = clean.trim_end_matches(['.', ' ']);
    // Windows reserves these names regardless of the extension. The date that
    // follows makes them valid file names, but not valid folders.
    let reserved = ["con", "prn", "aux", "nul"].contains(&clean.to_lowercase().as_str());
    if clean.is_empty() || reserved { "Desktop".into() } else { clean.into() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use latch_core::{
        media::{Packet, TICKS_PER_SECOND},
        ring::{Limits, Ring},
    };

    #[test]
    fn files_hold_exactly_the_clip() {
        let mut ring = Ring::new(Limits { seconds: 60, max_bytes: u64::MAX }, 0, false);
        for n in 0..300i64 {
            let data = vec![n as u8; 9_999];
            ring.push(Packet {
                track: 0,
                key: n % 60 == 0,
                dts: n * TICKS_PER_SECOND / 60,
                composition_offset: 0,
                data: &data,
            });
        }
        let snapshot = ring.snapshot(ring.last_video_dts(), 60).unwrap();
        let folder = std::env::temp_dir().join(format!("latch-clip-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let header = vec![7; 3 * PAGE];
        let path = write(&folder, "Test", &header, &snapshot, None).unwrap();
        let file = fs::read(&path).unwrap();
        assert_eq!(file.len(), header.len() + 300 * 9_999);
        assert!(file[..header.len()].iter().all(|b| *b == 7));
        for (n, frame) in file[header.len()..].chunks(9_999).enumerate() {
            assert!(frame.iter().all(|b| *b == n as u8), "frame {n}");
        }
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 1, "the partial file is gone");
        // Several saves at once each get a file of their own.
        let paths: std::collections::HashSet<_> = std::thread::scope(|scope| {
            let save = || write(&folder, "Test", &header, &snapshot, None).unwrap();
            let threads: Vec<_> = (0..4).map(|_| scope.spawn(save)).collect();
            threads.into_iter().map(|t| t.join().unwrap()).collect()
        });
        assert_eq!(paths.len(), 4);
        assert!(paths.iter().all(|p| fs::read(p).unwrap() == file));
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 5);
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_failed_clip_leaves_nothing_behind() {
        struct Broken;
        impl BlockStore for Broken {
            fn write(&self, _: u32, _: &[u8]) -> io::Result<()> {
                Ok(())
            }
            fn read(&self, _: u32, _: &mut [u8]) -> io::Result<()> {
                Err(io::Error::other("the disk is gone"))
            }
        }
        let mut ring = Ring::new(Limits { seconds: 60, max_bytes: u64::MAX }, 0, true);
        let data = vec![1; 4 << 20];
        for n in 0..4 {
            let dts = n * TICKS_PER_SECOND;
            ring.push(Packet { track: 0, key: true, dts, composition_offset: 0, data: &data });
            for job in ring.take_jobs() {
                job.run(&Broken).unwrap();
            }
        }
        let snapshot = ring.snapshot(ring.last_video_dts(), 60).unwrap();
        let folder = std::env::temp_dir().join(format!("latch-broken-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        assert!(write(&folder, "Test", &[7; PAGE], &snapshot, Some(&Broken)).is_err());
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
        fs::remove_dir(&folder).unwrap();
    }

    #[test]
    fn names_are_safe() {
        assert_eq!(safe_name("Counter-Strike 2"), "Counter-Strike 2");
        assert_eq!(safe_name("a/b: c?  d."), "a b c d");
        assert_eq!(safe_name("***"), "Desktop");
        assert_eq!(safe_name("NUL"), "Desktop");
    }
}
