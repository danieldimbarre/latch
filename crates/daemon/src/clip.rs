//! Writes a frozen replay to disk.

use std::{
    fs, io,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
};

use latch_core::ring::{BlockStore, PAGE, PageBuf, Snapshot};
use windows::Win32::{
    Foundation::HANDLE,
    Storage::FileSystem::{
        FILE_ALLOCATION_INFO, FILE_END_OF_FILE_INFO, FILE_FLAG_NO_BUFFERING, FileAllocationInfo,
        FileEndOfFileInfo, SetFileInformationByHandle,
    },
    System::SystemInformation::GetLocalTime,
};

/// Writes `header` and the blocks of `snapshot` to `path`.
///
/// The data goes from the buffer to the disk without the file cache. The clip
/// gets its name only when it is complete.
pub fn write(
    path: &Path,
    header: &[u8],
    snapshot: &Snapshot,
    store: Option<&dyn BlockStore>,
) -> io::Result<()> {
    let partial = path.with_extension("mp4.partial");
    let result =
        write_all(&partial, header, snapshot, store).and_then(|()| fs::rename(&partial, path));
    if result.is_err() {
        let _ = fs::remove_file(&partial);
    }
    result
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
        .custom_flags(FILE_FLAG_NO_BUFFERING.0)
        .open(path)?;
    let handle = HANDLE(file.as_raw_handle());
    // Reserving the space first gives a contiguous file and an early error if
    // the disk is full.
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
    snapshot.for_each_block(store, |block| file.write_all(block))?;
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
    Ok(())
}

/// `<folder>\<name> 2026-01-31 23-59-59.mp4`, made unique if necessary.
pub fn new_path(folder: &Path, name: &str) -> PathBuf {
    // SAFETY: returns a plain structure.
    let t = unsafe { GetLocalTime() };
    let stem = format!(
        "{name} {:04}-{:02}-{:02} {:02}-{:02}-{:02}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    );
    let mut path = folder.join(format!("{stem}.mp4"));
    for n in 2.. {
        if !path.exists() {
            break;
        }
        path = folder.join(format!("{stem} ({n}).mp4"));
    }
    path
}

/// Turns a window title or program name into a valid file name.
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
        let path = new_path(&folder, "Test");
        let header = vec![7; 3 * PAGE];
        write(&path, &header, &snapshot, None).unwrap();
        let file = fs::read(&path).unwrap();
        assert_eq!(file.len(), header.len() + 300 * 9_999);
        assert!(file[..header.len()].iter().all(|b| *b == 7));
        for (n, frame) in file[header.len()..].chunks(9_999).enumerate() {
            assert!(frame.iter().all(|b| *b == n as u8), "frame {n}");
        }
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 1, "the partial file is gone");
        assert_ne!(new_path(&folder, "Test"), path);
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn names_are_safe() {
        assert_eq!(safe_name("Counter-Strike 2"), "Counter-Strike 2");
        assert_eq!(safe_name("a/b: c?  d."), "a b c d");
        assert_eq!(safe_name("***"), "Desktop");
        assert_eq!(safe_name("NUL"), "Desktop");
    }
}
