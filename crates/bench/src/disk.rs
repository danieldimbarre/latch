//! How fast the disk takes the replay.

use std::{
    io::Write,
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt},
    path::Path,
    time::Instant,
};

use latch_core::ring::{FILE_PREFIX, PageBuf};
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
    Some(Disk { write: written / seconds, free_mb: (free_space(folder)? + replay(folder)) >> 20 })
}

/// Bytes that a running Latch takes for its replay. A new recording starts with
/// a new file, so they are free for it.
fn replay(folder: &Path) -> u64 {
    let files = std::fs::read_dir(folder).into_iter().flatten().flatten();
    files
        .filter(|file| file.file_name().to_string_lossy().starts_with(FILE_PREFIX))
        // The size in the folder is an old one while the file is open.
        .filter_map(|file| std::fs::metadata(file.path()).ok())
        .map(|file| file.len())
        .sum()
}

fn free_space(folder: &Path) -> Option<u64> {
    let path: Vec<u16> = folder.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0;
    // SAFETY: the path is terminated and the out pointer is valid.
    unsafe { GetDiskFreeSpaceExW(PCWSTR(path.as_ptr()), Some(&mut free), None, None).ok()? };
    Some(free)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_running_replay_is_not_used_space() {
        let folder = std::env::temp_dir().join(format!("latch-disk-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("clip.mp4"), [1; 300]).unwrap();
        assert_eq!(replay(&folder), 0);
        // Still open, like that of a recording.
        let mut file = std::fs::File::create(folder.join(format!("{FILE_PREFIX}1.tmp"))).unwrap();
        file.write_all(&[1; 5000]).unwrap();
        assert_eq!(replay(&folder), 5000);
        drop(file);
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(replay(&folder), 0);
    }
}
