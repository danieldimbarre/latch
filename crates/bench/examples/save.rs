//! How fast a drive saves a clip, and whether another order of reading and
//! writing would be faster.
//!
//!     cargo run --release -p latch-bench --example save -- <folder> [MB] [rounds]
//!
//! The folder decides which drive is measured. The files delete themselves.

use std::{
    fs::File,
    io::{self, Write},
    os::windows::{
        fs::{FileExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Path, PathBuf},
    sync::mpsc,
    thread::sleep,
    time::{Duration, Instant},
};

use latch_core::{
    media::{Packet, TICKS_PER_SECOND},
    ring::{BLOCK_SIZE, BlockStore, Limits, PAGE, Ring, Snapshot},
};
use windows::Win32::{
    Foundation::HANDLE,
    Storage::FileSystem::{
        FILE_ALLOCATION_INFO, FILE_FLAG_DELETE_ON_CLOSE, FILE_FLAG_NO_BUFFERING,
        FileAllocationInfo, SetFileInformationByHandle,
    },
};

/// Bytes per request, as in Latch.
const PIECE: usize = 4 * BLOCK_SIZE;
/// Time for the drive to empty its own cache between two copies.
const REST: Duration = Duration::from_secs(5);

#[derive(Clone, Copy)]
enum Order {
    /// The code that saves clips in Latch.
    Latch,
    /// The same order without the code of Latch. How far it is from the first
    /// row shows how much of a difference is noise.
    Overlap,
    /// This many pieces are read, then written.
    Turns(usize),
    /// The replay is in memory already. No other order can be faster.
    Memory,
}

const ORDERS: [(&str, Order); 5] = [
    ("Latch", Order::Latch),
    ("Same order, without the code of Latch", Order::Overlap),
    ("Turns of 8 MB", Order::Turns(2)),
    ("Turns of 64 MB", Order::Turns(16)),
    ("No reading, replay in memory", Order::Memory),
];

fn main() -> io::Result<()> {
    let mut args = std::env::args().skip(1);
    let Some(folder) = args.next().map(PathBuf::from) else {
        eprintln!("usage: save <folder> [MB, 512] [rounds, 2]");
        std::process::exit(2);
    };
    let mut number = |default: usize| args.next().and_then(|a| a.parse().ok()).unwrap_or(default);
    // Whole pieces, so that every order moves the same bytes.
    let bytes = (number(512) << 20).next_multiple_of(PIECE);
    let rounds = number(2).max(1);
    let total = bytes * (1 + ORDERS.len() * rounds);
    eprintln!("writes {:.1} GB to {}", total as f64 / 1e9, folder.display());

    let store = Store(create(&folder, "buffer", bytes)?);
    let (replay, wrote) = record(&store, bytes)?;

    let mut times = [const { Vec::new() }; ORDERS.len()];
    for round in 0..rounds {
        // There and back again, so that a drive that slows down is fair to all.
        for i in 0..ORDERS.len() {
            let i = if round % 2 == 0 { i } else { ORDERS.len() - 1 - i };
            sleep(REST);
            let clip = create(&folder, "clip", bytes)?;
            times[i].push(copy(ORDERS[i].1, &replay, &store, bytes, clip)?);
            eprintln!("{}: {:.2} s", ORDERS[i].0, times[i][round].as_secs_f64());
        }
    }

    let megabytes = bytes as f64 / 1e6;
    println!("| Copy of {megabytes:.0} MB | Mean | Speed | Against Latch | Every run |");
    println!("|---|---|---|---|---|");
    let mean = |runs: &[Duration]| runs.iter().sum::<Duration>().as_secs_f64() / rounds as f64;
    let latch = mean(&times[0]);
    for ((name, _), runs) in ORDERS.iter().zip(&times) {
        let seconds = mean(runs);
        let every: Vec<_> = runs.iter().map(|t| format!("{:.2}", t.as_secs_f64())).collect();
        println!(
            "| {name} | {seconds:.2} s | {:.0} MB/s | {:+.0} % | {} |",
            megabytes / seconds,
            (seconds / latch - 1.0) * 100.0,
            every.join(", ")
        );
    }
    println!("\nWriting the buffer: {:.0} MB/s", megabytes / wrote.as_secs_f64());
    Ok(())
}

/// The buffer file. Slot n holds block n, because nothing is dropped here.
struct Store(File);

impl BlockStore for Store {
    fn write(&self, slot: u32, data: &[u8]) -> io::Result<()> {
        self.0.seek_write(data, slot as u64 * BLOCK_SIZE as u64).map(drop)
    }

    fn read(&self, slot: u32, data: &mut [u8]) -> io::Result<()> {
        self.0.seek_read(data, slot as u64 * BLOCK_SIZE as u64).map(drop)
    }
}

/// A file that bypasses the cache of Windows and is deleted when it is closed.
fn create(folder: &Path, name: &str, bytes: usize) -> io::Result<File> {
    let file = File::options()
        .create_new(true)
        .write(true)
        // GENERIC_READ, GENERIC_WRITE and DELETE.
        .access_mode(0x8000_0000 | 0x4000_0000 | 0x0001_0000)
        .custom_flags((FILE_FLAG_NO_BUFFERING | FILE_FLAG_DELETE_ON_CLOSE).0)
        .open(folder.join(format!(".latch-benchmark-{name}-{}.tmp", std::process::id())))?;
    let info = FILE_ALLOCATION_INFO { AllocationSize: bytes as i64 };
    // SAFETY: the structure matches the information class.
    unsafe {
        SetFileInformationByHandle(
            HANDLE(file.as_raw_handle()),
            FileAllocationInfo,
            (&raw const info).cast(),
            size_of_val(&info) as u32,
        )?;
    }
    Ok(file)
}

/// Fills a ring whose blocks all go to the disk. Returns how long the disk took.
fn record(store: &Store, bytes: usize) -> io::Result<(Snapshot, Duration)> {
    const FRAME: usize = 64 << 10;
    let mut ring = Ring::new(Limits { seconds: u32::MAX, max_bytes: u64::MAX }, 0, true);
    let mut frame = vec![0u8; FRAME];
    let mut noise = 0x9e37_79b9_7f4a_7c15_u64;
    let mut wrote = Duration::ZERO;
    for n in 0..bytes / FRAME {
        // Some drives compress, so zeros would look faster than video.
        for bytes in frame.as_chunks_mut().0 {
            noise ^= noise << 13;
            noise ^= noise >> 7;
            noise ^= noise << 17;
            *bytes = noise.to_le_bytes();
        }
        let dts = n as i64 * TICKS_PER_SECOND / 60;
        let key = n % 120 == 0;
        ring.push(Packet { track: 0, key, dts, composition_offset: 0, data: &frame });
        for job in ring.take_jobs() {
            let start = Instant::now();
            job.run(store)?;
            wrote += start.elapsed();
        }
    }
    let end = ring.last_video_dts();
    let replay = ring.snapshot(end, u32::MAX);
    Ok((replay.ok_or_else(|| io::Error::other("the replay is empty"))?, wrote))
}

fn copy(
    order: Order,
    replay: &Snapshot,
    store: &Store,
    bytes: usize,
    mut clip: File,
) -> io::Result<Duration> {
    let pieces = bytes / PIECE;
    let read = |piece: usize, buf: &mut [u8]| store.read((piece * PIECE / BLOCK_SIZE) as u32, buf);
    match order {
        Order::Latch => {
            let start = Instant::now();
            replay.for_each_piece(Some(store), |piece| clip.write_all(piece))?;
            Ok(start.elapsed())
        }
        Order::Overlap => {
            let (give, spare) = mpsc::channel();
            let (full, ready) = mpsc::channel();
            for _ in 0..2 {
                let _ = give.send(Aligned::new(PIECE));
            }
            let start = Instant::now();
            std::thread::scope(|scope| {
                scope.spawn(move || {
                    for n in 0..pieces {
                        let Ok(mut piece): Result<Aligned, _> = spare.recv() else { return };
                        let result = read(n, piece.bytes());
                        let _ = full.send(result.map(|()| piece));
                    }
                });
                // Leaving early drops `give`, which is what ends the thread above.
                let give = give;
                for piece in ready {
                    let mut piece = piece?;
                    clip.write_all(piece.bytes())?;
                    let _ = give.send(piece);
                }
                Ok(start.elapsed())
            })
        }
        Order::Turns(count) => {
            let mut memory = Aligned::new(count * PIECE);
            let start = Instant::now();
            for first in (0..pieces).step_by(count) {
                let turn = &mut memory.bytes()[..count.min(pieces - first) * PIECE];
                for (n, piece) in turn.chunks_mut(PIECE).enumerate() {
                    read(first + n, piece)?;
                }
                for piece in turn.chunks(PIECE) {
                    clip.write_all(piece)?;
                }
            }
            Ok(start.elapsed())
        }
        Order::Memory => {
            let mut piece = Aligned::new(PIECE);
            read(0, piece.bytes())?;
            let start = Instant::now();
            for _ in 0..pieces {
                clip.write_all(piece.bytes())?;
            }
            Ok(start.elapsed())
        }
    }
}

/// Memory that starts on a page, which unbuffered files need.
struct Aligned {
    memory: Vec<u8>,
    len: usize,
}

impl Aligned {
    fn new(len: usize) -> Self {
        Self { memory: vec![0; len + PAGE], len }
    }

    fn bytes(&mut self) -> &mut [u8] {
        let skip = self.memory.as_ptr().align_offset(PAGE);
        &mut self.memory[skip..skip + self.len]
    }
}
