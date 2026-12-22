//! How fast the disk takes the replay.

use std::{
    io::Write,
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt},
    path::Path,
    time::Instant,
};

use latch_core::ring::PageBuf;
use windows::{
    Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_TEMPORARY, FILE_FLAG_DELETE_ON_CLOSE,
        FILE_FLAG_NO_BUFFERING, GetDiskFreeSpaceExW,
    },
    core::PCWSTR,
};

use crate::Disk;

/// Enough to leave the cache of a hard disk, too little to wear out an SSD.
const BLOCKS: usize = 96;

pub fn measure(folder: &Path) -> Option<Disk> {
    std::fs::create_dir_all(folder).ok()?;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        // DELETE is what `FILE_FLAG_DELETE_ON_CLOSE` needs.
        .access_mode(0x4000_0000 | 0x0001_0000)
        .attributes((FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_TEMPORARY).0)
        .custom_flags((FILE_FLAG_NO_BUFFERING | FILE_FLAG_DELETE_ON_CLOSE).0)
        .open(folder.join(format!(".latch-benchmark-{}.tmp", std::process::id())))
        .ok()?;
    let mut block = PageBuf::new();
    // Some drives compress, so zeros would look faster than video.
    let mut noise = 0x9e37_79b9_u32;
    for bytes in block.as_chunks_mut().0 {
        noise ^= noise << 13;
        noise ^= noise >> 17;
        noise ^= noise << 5;
        *bytes = noise.to_le_bytes();
    }
    let start = Instant::now();
    for _ in 0..BLOCKS {
        file.write_all(&block).ok()?;
    }
    let seconds = start.elapsed().as_secs_f32();
    let written = BLOCKS as f32 * block.len() as f32 / 1e6;
    Some(Disk { write: written / seconds, free_mb: free_space(folder)? >> 20 })
}

fn free_space(folder: &Path) -> Option<u64> {
    let path: Vec<u16> = folder.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0;
    // SAFETY: the path is terminated and the out pointer is valid.
    unsafe { GetDiskFreeSpaceExW(PCWSTR(path.as_ptr()), Some(&mut free), None, None).ok()? };
    Some(free)
}
