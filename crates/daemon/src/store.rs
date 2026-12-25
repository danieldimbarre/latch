//! The part of the buffer that lives on disk.

use std::{
    io,
    os::windows::{
        ffi::OsStrExt,
        fs::{FileExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering::Relaxed},
};

use crate::log;
use latch_core::ring::{BLOCK_SIZE, BlockStore};
use windows::Win32::{
    Foundation::HANDLE,
    Storage::FileSystem::{
        FILE_ALLOCATION_INFO, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_NOT_CONTENT_INDEXED,
        FILE_ATTRIBUTE_TEMPORARY, FILE_FLAG_DELETE_ON_CLOSE, FILE_FLAG_NO_BUFFERING,
        FILE_IO_PRIORITY_HINT_INFO, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        FileAllocationInfo, FileIoPriorityHintInfo, IoPriorityHintLow, IoPriorityHintNormal,
        PRIORITY_HINT, SetFileInformationByHandle,
    },
};

const PREFIX: &str = ".latch-buffer-";
/// Disk space is reserved in steps of this size. The file stays in large pieces
/// although other programs write too, and the file system has less to log.
const STEP: u64 = 256 << 20;

/// One file with slots of [`BLOCK_SIZE`].
///
/// It bypasses the file cache: caching a recording would push out the files of
/// a running game, and nobody reads the data again unless a clip is saved.
/// Windows deletes the file with the last handle, even after a crash.
pub struct DiskStore {
    writer: std::fs::File,
    /// Reading a clip must not wait for the writer.
    reader: std::fs::File,
    reserved: AtomicU64,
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
        let store = Self { writer, reader, reserved: AtomicU64::new(0) };
        // Loading a level matters more than writing the buffer.
        if let Err(e) = store.prioritise(IoPriorityHintLow) {
            log!("the buffer competes with games for the disk: {e}");
        }
        Ok(store)
    }

    fn prioritise(&self, hint: PRIORITY_HINT) -> windows::core::Result<()> {
        /// Windows wants eight byte alignment, which the plain type lacks.
        #[repr(C, align(8))]
        struct Aligned(FILE_IO_PRIORITY_HINT_INFO);
        let hint = Aligned(FILE_IO_PRIORITY_HINT_INFO { PriorityHint: hint });
        // SAFETY: the structure matches the information class.
        unsafe {
            SetFileInformationByHandle(
                HANDLE(self.writer.as_raw_handle()),
                FileIoPriorityHintInfo,
                (&raw const hint).cast(),
                size_of::<FILE_IO_PRIORITY_HINT_INFO>() as u32,
            )
        }
    }

    /// Makes room for the file to grow to `end`. If this fails the write will
    /// report why.
    fn reserve(&self, end: u64) {
        if end <= self.reserved.load(Relaxed) {
            return;
        }
        let size = end.next_multiple_of(STEP);
        let info = FILE_ALLOCATION_INFO { AllocationSize: size as i64 };
        // SAFETY: the structure matches the information class.
        let _ = unsafe {
            SetFileInformationByHandle(
                HANDLE(self.writer.as_raw_handle()),
                FileAllocationInfo,
                (&raw const info).cast(),
                size_of_val(&info) as u32,
            )
        };
        self.reserved.store(size, Relaxed);
    }
}

/// Deletes files that a power failure left behind. One that is still in use
/// keeps working until it is closed.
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
        self.reserve(offset(slot + 1));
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

    fn hurry(&self, now: bool) {
        let _ = self.prioritise(if now { IoPriorityHintNormal } else { IoPriorityHintLow });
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
        store.prioritise(IoPriorityHintNormal).unwrap();
        store.prioritise(IoPriorityHintLow).unwrap();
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
