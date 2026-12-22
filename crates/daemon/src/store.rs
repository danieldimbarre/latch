//! The part of the buffer that lives on disk.

use std::{
    io,
    os::windows::{
        ffi::OsStrExt,
        fs::{FileExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Path, PathBuf},
};

use latch_core::ring::{BLOCK_SIZE, BlockStore};
use windows::Win32::{
    Foundation::HANDLE,
    Storage::FileSystem::{
        FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_NOT_CONTENT_INDEXED, FILE_ATTRIBUTE_TEMPORARY,
        FILE_FLAG_DELETE_ON_CLOSE, FILE_FLAG_NO_BUFFERING, FILE_IO_PRIORITY_HINT_INFO,
        FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FileIoPriorityHintInfo,
        IoPriorityHintLow, SetFileInformationByHandle,
    },
};

const PREFIX: &str = ".latch-buffer-";

/// One file with slots of [`BLOCK_SIZE`].
///
/// It bypasses the file cache: caching a recording would push out the files of
/// a running game, and nobody reads the data again unless a clip is saved.
/// Windows deletes the file with the last handle, even after a crash.
pub struct DiskStore {
    writer: std::fs::File,
    /// Reading a clip must not wait for the writer.
    reader: std::fs::File,
}

impl DiskStore {
    pub fn create(folder: &Path) -> io::Result<Self> {
        std::fs::create_dir_all(folder)?;
        remove_leftovers(folder);
        let path = folder.join(format!("{PREFIX}{}.tmp", std::process::id()));
        let share = (FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE).0;
        let writer = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            // DELETE is what `FILE_FLAG_DELETE_ON_CLOSE` needs.
            .access_mode(0x8000_0000 | 0x4000_0000 | 0x0001_0000)
            .share_mode(share)
            .attributes(
                (FILE_ATTRIBUTE_HIDDEN
                    | FILE_ATTRIBUTE_TEMPORARY
                    | FILE_ATTRIBUTE_NOT_CONTENT_INDEXED)
                    .0,
            )
            .custom_flags((FILE_FLAG_NO_BUFFERING | FILE_FLAG_DELETE_ON_CLOSE).0)
            .open(&path)?;
        let reader = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(share)
            .custom_flags(FILE_FLAG_NO_BUFFERING.0)
            .open(&path)?;
        // Loading a level matters more than writing the buffer.
        let hint = FILE_IO_PRIORITY_HINT_INFO { PriorityHint: IoPriorityHintLow };
        // SAFETY: the structure matches the information class.
        unsafe {
            let _ = SetFileInformationByHandle(
                HANDLE(writer.as_raw_handle()),
                FileIoPriorityHintInfo,
                (&raw const hint).cast(),
                size_of_val(&hint) as u32,
            );
        }
        Ok(Self { writer, reader })
    }
}

/// Files that survived a power failure. Those in use cannot be deleted.
fn remove_leftovers(folder: &Path) {
    let Ok(entries) = std::fs::read_dir(folder) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name.to_string_lossy().starts_with(PREFIX) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

fn offset(slot: u32) -> u64 {
    slot as u64 * BLOCK_SIZE as u64
}

impl BlockStore for DiskStore {
    fn write(&self, slot: u32, data: &[u8]) -> io::Result<()> {
        match self.writer.seek_write(data, offset(slot))? {
            n if n == data.len() => Ok(()),
            _ => Err(io::ErrorKind::WriteZero.into()),
        }
    }

    fn read(&self, slot: u32, data: &mut [u8]) -> io::Result<()> {
        match self.reader.seek_read(data, offset(slot))? {
            n if n == data.len() => Ok(()),
            _ => Err(io::ErrorKind::UnexpectedEof.into()),
        }
    }
}

/// Bytes a user may still write to the volume of `folder`.
pub fn free_space(folder: &Path) -> Option<u64> {
    use windows::{Win32::Storage::FileSystem::GetDiskFreeSpaceExW, core::PCWSTR};
    let mut existing: PathBuf = folder.into();
    while !existing.exists() {
        existing = existing.parent()?.into();
    }
    let path: Vec<u16> = existing.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0;
    // SAFETY: the path is terminated and the out pointer is valid.
    unsafe {
        GetDiskFreeSpaceExW(PCWSTR(path.as_ptr()), Some(&mut free), None, None).ok()?;
    }
    Some(free)
}

#[cfg(test)]
mod tests {
    use super::*;
    use latch_core::ring::PageBuf;

    #[test]
    fn blocks_survive_and_the_file_does_not() {
        let folder = std::env::temp_dir().join(format!("latch-store-{}", std::process::id()));
        let store = DiskStore::create(&folder).unwrap();
        let mut block = PageBuf::new();
        for slot in [0u32, 5, 2] {
            block.fill(slot as u8 + 1);
            store.write(slot, &block).unwrap();
        }
        for slot in [5u32, 0, 2] {
            store.read(slot, &mut block).unwrap();
            assert!(block.iter().all(|b| *b == slot as u8 + 1));
        }
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);
        drop(store);
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0);
        std::fs::remove_dir(&folder).unwrap();
    }

    #[test]
    fn free_space_works_for_folders_that_do_not_exist_yet() {
        assert!(free_space(&std::env::temp_dir().join("a/b/c")).unwrap() > 0);
    }
}
