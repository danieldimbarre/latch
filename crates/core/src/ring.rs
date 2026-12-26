//! The replay ring.
//!
//! Encoded packets of every track are appended to one logical byte log that is
//! cut into 1 MiB blocks. A block lives either in RAM or in a slot of a
//! [`BlockStore`]. Because the log already has the byte layout of an MP4 `mdat`
//! box, saving a replay is a sequential copy of blocks plus a sample table.
//!
//! # Placement
//!
//! Spilling the *oldest* blocks once a RAM budget is full writes every block
//! to disk sooner or later and saves nothing. The hybrid mode instead decides
//! when a block is *sealed*: if the budget has room the block stays in RAM
//! until it expires, otherwise it goes straight to disk. With a budget that
//! holds a fraction `f` of the window, only `1 - f` of the stream is written.

use std::{
    alloc::{Layout, alloc, dealloc, handle_alloc_error},
    collections::VecDeque,
    io,
    ops::{Deref, DerefMut},
    ptr::NonNull,
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc,
    },
};

use crate::media::{Packet, TICKS_PER_SECOND};

pub const BLOCK_SIZE: usize = 1 << 20;

/// Most blocks that a clip reads and writes at once. Two such pieces are in
/// memory while a clip is saved. Larger ones are hardly faster, and a game that
/// reads from the same drive has to wait for them.
const PIECE: usize = 4;

/// Alignment that satisfies unbuffered I/O on every common drive.
pub const PAGE: usize = 4096;

/// Page aligned memory of one or more blocks, usable for unbuffered I/O.
pub struct PageBuf {
    start: NonNull<u8>,
    len: usize,
}

// SAFETY: `PageBuf` uniquely owns its allocation.
unsafe impl Send for PageBuf {}
unsafe impl Sync for PageBuf {}

impl PageBuf {
    pub fn new() -> Self {
        Self::blocks(1)
    }

    /// Room for `count` blocks, at least one.
    fn blocks(count: usize) -> Self {
        let len = count.max(1) * BLOCK_SIZE;
        let layout = Self::layout(len);
        // SAFETY: the layout is not zero sized.
        let start = unsafe { alloc(layout) };
        let Some(start) = NonNull::new(start) else { handle_alloc_error(layout) };
        // SAFETY: the memory is `len` bytes long. The zeros initialise every
        // byte, which `deref` relies on.
        unsafe { start.as_ptr().write_bytes(0, len) };
        Self { start, len }
    }

    fn layout(len: usize) -> Layout {
        Layout::from_size_align(len, PAGE).expect("a few blocks fit into memory")
    }
}

impl Default for PageBuf {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for PageBuf {
    fn drop(&mut self) {
        // SAFETY: allocated in `blocks` with the same layout.
        unsafe { dealloc(self.start.as_ptr(), Self::layout(self.len)) }
    }
}

impl Deref for PageBuf {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        // SAFETY: owned and initialised for `len` bytes.
        unsafe { std::slice::from_raw_parts(self.start.as_ptr(), self.len) }
    }
}

impl DerefMut for PageBuf {
    fn deref_mut(&mut self) -> &mut [u8] {
        // SAFETY: as above, and borrowed mutably.
        unsafe { std::slice::from_raw_parts_mut(self.start.as_ptr(), self.len) }
    }
}

/// How the name of a file with blocks starts.
pub const FILE_PREFIX: &str = ".latch-buffer-";

/// Fixed-size slots on a disk.
pub trait BlockStore: Send + Sync {
    /// Writes one whole block. `data` is page aligned and [`BLOCK_SIZE`] long.
    fn write(&self, slot: u32, data: &[u8]) -> io::Result<()>;
    /// Fills `data` from the slots that start at `slot`. It is page aligned and
    /// one or more whole blocks long.
    fn read(&self, slot: u32, data: &mut [u8]) -> io::Result<()>;
    /// Whether writes should stop giving way to other programs.
    fn hurry(&self, _now: bool) {}
}

/// Hands out store slots, lowest first so that the file grows in order.
#[derive(Default)]
struct Slots {
    free: Mutex<(std::collections::BTreeSet<u32>, u32)>,
}

impl Slots {
    fn take(&self) -> u32 {
        let mut state = self.free.lock().unwrap();
        state.0.pop_first().unwrap_or_else(|| {
            state.1 += 1;
            state.1 - 1
        })
    }

    fn give(&self, slot: u32) {
        self.free.lock().unwrap().0.insert(slot);
    }
}

struct DiskSlot {
    slot: u32,
    slots: Arc<Slots>,
}

impl Drop for DiskSlot {
    fn drop(&mut self) {
        self.slots.give(self.slot);
    }
}

enum Place {
    Ram(PageBuf),
    Disk(DiskSlot),
}

/// A sealed block. Snapshots keep it alive after the ring has dropped it.
pub struct Block {
    place: RwLock<Place>,
    /// Says the same as `place` without waiting for a clip that reads the block.
    in_ram: AtomicBool,
}

impl Block {
    fn in_ram(&self) -> bool {
        self.in_ram.load(Relaxed)
    }
}

/// A block that the policy wants on disk. Run [`SpillJob::run`] on an I/O
/// thread; until it succeeds the block simply stays in RAM.
pub struct SpillJob {
    block: Arc<Block>,
    slots: Arc<Slots>,
}

impl SpillJob {
    pub fn run(&self, store: &dyn BlockStore) -> io::Result<()> {
        // Apart from this job only the ring and snapshots hold the block. If
        // none of them does, it expired while queued and must not cost a write.
        if Arc::strong_count(&self.block) == 1 {
            return Ok(());
        }
        let disk = DiskSlot { slot: self.slots.take(), slots: self.slots.clone() };
        match &*self.block.place.read().unwrap() {
            Place::Ram(buf) => store.write(disk.slot, buf)?,
            Place::Disk(_) => return Ok(()),
        }
        *self.block.place.write().unwrap() = Place::Disk(disk);
        self.block.in_ram.store(false, Relaxed);
        Ok(())
    }
}

/// One packet in the log. Offsets and times are relative to its GOP to stay at
/// 16 bytes: twenty minutes with three audio tracks need about 240 000 of them.
#[derive(Clone, Copy, Debug)]
struct Entry {
    offset: u32,
    /// Bits 0..26 length, 26..31 track, 31 key frame.
    packed: u32,
    dts: i32,
    composition_offset: i32,
}

const LEN_BITS: u32 = 26;

/// If video is missing for longer than this, the replay starts again when it
/// comes back. A clip must not jump over time that was not recorded, and sound
/// without a picture is not kept.
pub const GAP: i64 = 5 * TICKS_PER_SECOND;
/// GOPs before the first one of a clip that can hold sound for it. A still
/// screen can give only two frames per second. The frames that the encoder holds
/// back then last longer than a whole GOP, and the sound of that time lies before
/// them in the log.
const LEAD: usize = 2;

#[derive(Clone, Debug)]
struct Gop {
    /// Position in the log of offset 0.
    base: u64,
    /// Decode time of the key frame.
    start: i64,
    entries: Vec<Entry>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Length of the replay window in seconds.
    pub seconds: u32,
    /// Limit for the whole log, checked at every key frame. The open GOP and the
    /// `LEAD + 1` before it stay in any case, even if they pass it.
    /// Constant-quality encoding has no bitrate limit, so without this a complex
    /// scene could fill the memory or disk.
    pub max_bytes: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    /// Length of the video that a save would contain, in ticks.
    pub ticks: i64,
    /// Length of everything that is held. A save may need the sound of a few
    /// seconds more.
    pub held: i64,
    pub bytes: u64,
    pub ram_bytes: u64,
    pub disk_bytes: u64,
    /// Bytes handed to the I/O thread since the start.
    pub spilled_bytes: u64,
}

pub struct Ring {
    limits: Limits,
    /// RAM that sealed blocks may occupy. 0 sends everything to disk.
    ram_budget: u64,
    has_store: bool,
    blocks: VecDeque<Arc<Block>>,
    /// Log index of `blocks[0]`.
    first_block: u64,
    /// The open block and its fill level.
    open: PageBuf,
    fill: usize,
    /// The last one grows. The others never change, so clips share them.
    gops: VecDeque<Arc<Gop>>,
    slots: Arc<Slots>,
    jobs: Vec<SpillJob>,
    /// Queued for disk but still in RAM; indices into the log.
    spilling: VecDeque<u64>,
    spilled_bytes: u64,
    last_dts: i64,
    clears: u32,
}

impl Ring {
    /// `ram_budget` is ignored without a store, because there is nowhere else
    /// to put the data.
    pub fn new(limits: Limits, ram_budget: u64, has_store: bool) -> Self {
        Self {
            limits,
            ram_budget,
            has_store,
            blocks: VecDeque::new(),
            first_block: 0,
            open: PageBuf::new(),
            fill: 0,
            gops: VecDeque::new(),
            slots: Arc::default(),
            jobs: Vec::new(),
            spilling: VecDeque::new(),
            spilled_bytes: 0,
            last_dts: 0,
            clears: 0,
        }
    }

    fn head(&self) -> u64 {
        (self.first_block + self.blocks.len() as u64) * BLOCK_SIZE as u64 + self.fill as u64
    }

    /// Appends a packet. Everything before the first video key frame is
    /// dropped, because a clip can only start at one.
    pub fn push(&mut self, packet: Packet<'_>) {
        debug_assert!(packet.data.len() < 1 << LEN_BITS && packet.track < 32);
        let key = packet.track == 0 && packet.key;
        if packet.dts - self.last_dts > GAP {
            // Until a key frame comes, the old replay can still be saved.
            if !key {
                return;
            }
            self.clear();
        }
        if key {
            // A clip that is about to be frozen can end before this key frame,
            // but not before the last one.
            self.evict(self.gops.back().map_or(packet.dts, |g| g.start));
            self.gops.push_back(Arc::new(Gop {
                base: self.head(),
                start: packet.dts,
                // Two seconds of 60 fps video and three audio tracks.
                entries: Vec::with_capacity(self.gops.back().map_or(420, |g| g.entries.len() + 8)),
            }));
        }
        let head = self.head();
        let Some(gop) = self.gops.back_mut() else { return };
        // Copies it if a clip that was just frozen still uses it.
        let gop = Arc::make_mut(gop);
        gop.entries.push(Entry {
            offset: (head - gop.base) as u32,
            packed: packet.data.len() as u32
                | (packet.track as u32) << LEN_BITS
                | (packet.key as u32) << 31,
            dts: (packet.dts - gop.start) as i32,
            composition_offset: packet.composition_offset,
        });
        if packet.track == 0 {
            self.last_dts = packet.dts;
        }
        self.append(packet.data);
    }

    fn append(&mut self, mut data: &[u8]) {
        while !data.is_empty() {
            let take = data.len().min(BLOCK_SIZE - self.fill);
            self.open[self.fill..self.fill + take].copy_from_slice(&data[..take]);
            self.fill += take;
            data = &data[take..];
            if self.fill == BLOCK_SIZE {
                self.seal();
            }
        }
    }

    fn seal(&mut self) {
        let full = std::mem::take(&mut self.open);
        self.fill = 0;
        let place = RwLock::new(Place::Ram(full));
        self.blocks.push_back(Arc::new(Block { place, in_ram: AtomicBool::new(true) }));
        if self.has_store {
            let kept = self.ram_bytes() - self.pending_bytes();
            if kept > self.ram_budget {
                self.spill(self.first_block + self.blocks.len() as u64 - 1);
            }
        }
    }

    fn spill(&mut self, index: u64) {
        let block = self.blocks[(index - self.first_block) as usize].clone();
        self.jobs.push(SpillJob { block, slots: self.slots.clone() });
        self.spilling.push_back(index);
        self.spilled_bytes += BLOCK_SIZE as u64;
    }

    /// Changes the limits. Smaller ones take effect with the next key frame.
    pub fn set_limits(&mut self, limits: Limits) {
        self.limits = limits;
    }

    pub fn limits(&self) -> Limits {
        self.limits
    }

    /// Changes the RAM budget. When it shrinks below what is held, the
    /// *newest* RAM blocks go to disk first: they would occupy RAM for longest,
    /// while the oldest are about to expire without ever being written.
    pub fn set_ram_budget(&mut self, bytes: u64) {
        self.ram_budget = bytes;
        if !self.has_store {
            return;
        }
        let mut excess =
            (self.ram_bytes() - self.pending_bytes()).saturating_sub(bytes) / BLOCK_SIZE as u64;
        for i in (0..self.blocks.len()).rev() {
            if excess == 0 {
                break;
            }
            let index = self.first_block + i as u64;
            if self.blocks[i].in_ram() && !self.spilling.contains(&index) {
                self.spill(index);
                excess -= 1;
            }
        }
    }

    /// Takes the blocks that should be written to disk.
    pub fn take_jobs(&mut self) -> Vec<SpillJob> {
        std::mem::take(&mut self.jobs)
    }

    /// Drops GOPs that no save needs that ends at `now` or later, and the oldest
    /// ones while the log is too large. `LEAD` GOPs before the first needed one
    /// stay, because they can hold its sound.
    fn evict(&mut self, now: i64) {
        let window = self.limits.seconds as i64 * TICKS_PER_SECOND;
        while self.gops.len() > LEAD + 1
            && (now - self.gops[LEAD + 1].start >= window
                || self.head() - self.gops[0].base > self.limits.max_bytes)
        {
            self.gops.pop_front();
        }
        let Some(first) = self.gops.front() else { return };
        let keep = first.base / BLOCK_SIZE as u64;
        while self.first_block < keep && !self.blocks.is_empty() {
            self.blocks.pop_front();
            self.first_block += 1;
        }
        let first_block = self.first_block;
        self.jobs.retain(|job| Arc::strong_count(&job.block) > 1);
        self.spilling.retain(|index| *index >= first_block);
    }

    fn ram_bytes(&self) -> u64 {
        self.blocks.iter().filter(|b| b.in_ram()).count() as u64 * BLOCK_SIZE as u64
    }

    fn pending_bytes(&mut self) -> u64 {
        let (first, blocks) = (self.first_block, &self.blocks);
        self.spilling.retain(|i| blocks.get((i - first) as usize).is_some_and(|b| b.in_ram()));
        self.spilling.len() as u64 * BLOCK_SIZE as u64
    }

    /// Forgets everything, for example when another encoder takes over.
    pub fn clear(&mut self) {
        self.clears += 1;
        self.first_block += self.blocks.len() as u64 + 1;
        self.fill = 0;
        self.blocks.clear();
        self.gops.clear();
        self.jobs.clear();
        self.spilling.clear();
    }

    pub fn usage(&self) -> Usage {
        let ram = self.ram_bytes();
        let window = self.limits.seconds as i64 * TICKS_PER_SECOND;
        let start = self.gops.front().map_or(self.last_dts, |g| g.start);
        let held = (self.last_dts - start).max(0);
        Usage {
            ticks: held.min(window),
            held,
            bytes: self.gops.front().map_or(0, |g| self.head() - g.base),
            ram_bytes: ram + BLOCK_SIZE as u64,
            disk_bytes: self.blocks.len() as u64 * BLOCK_SIZE as u64 - ram,
            spilled_bytes: self.spilled_bytes,
        }
    }

    /// How often everything was forgotten.
    pub fn clears(&self) -> u32 {
        self.clears
    }

    /// Decode time of the newest video packet.
    pub fn last_video_dts(&self) -> i64 {
        self.last_dts
    }

    /// Freezes the last `seconds` before `end`. The recording waits for this,
    /// so it only shares GOPs and sealed blocks and copies the open block.
    pub fn freeze(&self, end: i64, seconds: u32) -> Option<Frozen> {
        let from = end - seconds as i64 * TICKS_PER_SECOND;
        // The clip starts on the last key frame at or before the wanted time,
        // so it is not shorter than asked for. If the ring holds less, the clip
        // starts on the oldest key frame.
        let first = self.gops.partition_point(|g| g.start <= from).saturating_sub(1);
        let lead = first.min(LEAD);
        let gops: Vec<_> = self.gops.range(first - lead..).cloned().collect();
        let first_block = gops.first()?.base / BLOCK_SIZE as u64;
        let skip = (first_block - self.first_block) as usize;
        let blocks = self.blocks.range(skip..).cloned().collect();
        let tail = (self.fill > 0).then(|| {
            let mut copy = PageBuf::new();
            copy[..self.fill].copy_from_slice(&self.open[..self.fill]);
            copy
        });
        Some(Frozen { end, lead, gops, first_block, blocks, tail })
    }

    /// Both steps at once, for a ring that nothing records into.
    pub fn snapshot(&self, end: i64, seconds: u32) -> Option<Snapshot> {
        self.freeze(end, seconds)?.index()
    }
}

/// A frozen replay whose samples are not listed yet.
pub struct Frozen {
    end: i64,
    /// GOPs before the one that the clip starts with.
    lead: usize,
    gops: Vec<Arc<Gop>>,
    /// Log index of `blocks[0]`.
    first_block: u64,
    blocks: Vec<Arc<Block>>,
    tail: Option<PageBuf>,
}

impl Frozen {
    /// Lists the samples. The recording can go on meanwhile.
    pub fn index(self) -> Option<Snapshot> {
        let Self { end, lead, gops, first_block, mut blocks, tail } = self;
        let start = gops[lead].start;
        // Video is cut at GOPs; audio keeps two frames of lead-in so that the
        // decoder has settled when the clip starts.
        let audio = start - 2 * 1024 * crate::media::TICKS_PER_AUDIO_SAMPLE;
        let mut samples = Vec::with_capacity(gops.iter().map(|g| g.entries.len()).sum());
        for (i, gop) in gops.iter().enumerate() {
            for e in &gop.entries {
                let track = (e.packed >> LEN_BITS & 31) as u8;
                let dts = gop.start + e.dts as i64;
                let early = if track == 0 { i < lead } else { dts < audio };
                if early || dts > end {
                    continue;
                }
                samples.push(Sample {
                    position: gop.base + e.offset as u64,
                    len: e.packed & ((1 << LEN_BITS) - 1),
                    track,
                    key: e.packed >> 31 != 0,
                    dts,
                    composition_offset: e.composition_offset,
                });
            }
        }
        // The log only grows, so its first and last sample are the ends.
        let low = samples.first()?.position;
        let high = samples.last().map(|s| s.position + s.len as u64)?;
        let block = BLOCK_SIZE as u64;
        let (from_block, to_block) = (low / block, high.div_ceil(block));
        let sealed = first_block + blocks.len() as u64;
        blocks.truncate((to_block.min(sealed) - first_block) as usize);
        blocks.drain(..((from_block - first_block) as usize).min(blocks.len()));
        let tail = tail.filter(|_| to_block > sealed);
        Some(Snapshot { samples, start, base: from_block * block, end: high, blocks, tail })
    }
}

/// One sample of a frozen replay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sample {
    /// Position in the log.
    pub position: u64,
    pub len: u32,
    pub track: u8,
    pub key: bool,
    pub dts: i64,
    pub composition_offset: i32,
}

/// A frozen replay that does not need the ring.
pub struct Snapshot {
    /// In log order, which is decode order within each track.
    pub samples: Vec<Sample>,
    /// Decode time of the first video sample.
    pub start: i64,
    /// Log position of the first byte of the first block.
    pub base: u64,
    /// Log position just after the last byte.
    pub end: u64,
    blocks: Vec<Arc<Block>>,
    tail: Option<PageBuf>,
}

impl Snapshot {
    /// Bytes from the start of the first block to the end of the last sample.
    pub fn len(&self) -> u64 {
        self.end - self.base
    }

    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    /// Visits the log from [`Snapshot::base`] in page aligned pieces of one or
    /// more whole blocks. The last one may contain bytes after
    /// [`Snapshot::end`] that do not belong to the clip.
    ///
    /// The next piece is read while `f` works on the one before. A drive is
    /// faster with few large requests, and often the clip goes to the drive that
    /// holds the buffer.
    pub fn for_each_piece(
        &self,
        store: Option<&dyn BlockStore>,
        mut f: impl FnMut(&[u8]) -> io::Result<()>,
    ) -> io::Result<()> {
        let total = self.blocks.len() + usize::from(self.tail.is_some());
        let (give, spare) = mpsc::channel();
        let (full, ready) = mpsc::channel();
        for _ in 0..total.div_ceil(PIECE).min(2) {
            let _ = give.send(PageBuf::blocks(total.min(PIECE)));
        }
        std::thread::scope(move |scope| {
            scope.spawn(move || {
                let mut next = 0;
                while next < total {
                    // The other side is gone if `f` failed.
                    let Ok(mut piece) = spare.recv() else { return };
                    let read = self.fill(next, store, &mut piece);
                    next += read.as_ref().map_or(total, |blocks| *blocks);
                    let _ = full.send(read.map(|blocks| (piece, blocks)));
                }
            });
            // Leaving early drops `give`, which is what ends the thread above.
            let give = give;
            for piece in ready {
                let (piece, blocks) = piece?;
                f(&piece[..blocks * BLOCK_SIZE])?;
                let _ = give.send(piece);
            }
            Ok(())
        })
    }

    /// Copies blocks into `piece`, starting with number `first`, until it is
    /// full or nothing is left. Returns how many.
    fn fill(
        &self,
        first: usize,
        store: Option<&dyn BlockStore>,
        piece: &mut [u8],
    ) -> io::Result<usize> {
        let room = piece.len() / BLOCK_SIZE;
        let bytes = |at: usize, count: usize| at * BLOCK_SIZE..(at + count) * BLOCK_SIZE;
        // Neighbours on the disk, read at once: place in `piece`, slot, count.
        let mut runs: Vec<(usize, u32, usize)> = Vec::new();
        let mut filled = 0;
        for block in self.blocks.iter().skip(first).take(room) {
            match &*block.place.read().unwrap() {
                Place::Ram(buf) => piece[bytes(filled, 1)].copy_from_slice(buf),
                // This snapshot keeps the block, and the block keeps its slot,
                // so the read below does not need the lock.
                Place::Disk(disk) => match runs.last_mut() {
                    Some((at, slot, count))
                        if *at + *count == filled && *slot + *count as u32 == disk.slot =>
                    {
                        *count += 1;
                    }
                    _ => runs.push((filled, disk.slot, 1)),
                },
            }
            filled += 1;
        }
        for (at, slot, count) in runs {
            let store = store.ok_or_else(|| io::Error::other("block store is gone"))?;
            store.read(slot, &mut piece[bytes(at, count)])?;
        }
        if let Some(tail) = &self.tail
            && filled < room
        {
            piece[bytes(filled, 1)].copy_from_slice(tail);
            filled += 1;
        }
        Ok(filled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    #[derive(Default)]
    struct MemoryStore {
        slots: Mutex<Vec<Option<Vec<u8>>>>,
        written: AtomicU64,
        reads: AtomicU64,
    }

    impl BlockStore for MemoryStore {
        fn write(&self, slot: u32, data: &[u8]) -> io::Result<()> {
            assert_eq!(data.as_ptr() as usize % PAGE, 0);
            let mut slots = self.slots.lock().unwrap();
            if slots.len() <= slot as usize {
                slots.resize(slot as usize + 1, None);
            }
            slots[slot as usize] = Some(data.to_vec());
            self.written.fetch_add(data.len() as u64, Ordering::Relaxed);
            Ok(())
        }

        fn read(&self, slot: u32, data: &mut [u8]) -> io::Result<()> {
            assert_eq!(data.as_ptr() as usize % PAGE, 0);
            let slots = self.slots.lock().unwrap();
            for (block, slot) in
                data.as_chunks_mut::<BLOCK_SIZE>().0.iter_mut().zip(slot as usize..)
            {
                block.copy_from_slice(slots[slot].as_ref().unwrap());
            }
            self.reads.fetch_add(1, Ordering::Relaxed);
            Ok(())
        }
    }

    const FRAME: i64 = TICKS_PER_SECOND / 60;

    fn payload(frame: i64, len: usize) -> Vec<u8> {
        (0..len).map(|i| (frame as usize * 31 + i * 7) as u8).collect()
    }

    /// Pushes the frames of `range`, every 120th a key frame, and runs jobs.
    fn feed(ring: &mut Ring, store: Option<&MemoryStore>, range: std::ops::Range<i64>, len: usize) {
        for n in range {
            let data = payload(n, len);
            ring.push(Packet {
                track: 0,
                key: n % 120 == 0,
                dts: n * FRAME,
                composition_offset: 0,
                data: &data,
            });
            for job in ring.take_jobs() {
                job.run(store.unwrap()).unwrap();
            }
        }
    }

    fn contents(snapshot: &Snapshot, store: Option<&dyn BlockStore>) -> Vec<u8> {
        let mut all = Vec::new();
        snapshot
            .for_each_piece(store, |b| {
                all.extend_from_slice(b);
                Ok(())
            })
            .unwrap();
        all
    }

    fn check(snapshot: &Snapshot, store: Option<&dyn BlockStore>, len: usize) {
        let all = contents(snapshot, store);
        for s in snapshot.samples.iter().filter(|s| s.track == 0) {
            let at = (s.position - snapshot.base) as usize;
            assert_eq!(&all[at..at + s.len as usize], &payload(s.dts / FRAME, len)[..]);
        }
    }

    fn limits(seconds: u32) -> Limits {
        Limits { seconds, max_bytes: u64::MAX }
    }

    #[test]
    fn keeps_the_whole_window_and_no_more() {
        let mut ring = Ring::new(limits(20), 0, false);
        feed(&mut ring, None, 0..60 * 60, 20_000);
        let end = ring.last_video_dts();
        let snapshot = ring.snapshot(end, 20).unwrap();
        let ticks = end - snapshot.start;
        assert!(ticks >= 20 * TICKS_PER_SECOND, "clip is shorter than asked for");
        assert!(ticks <= 22 * TICKS_PER_SECOND, "clip is more than one GOP too long");
        assert!(snapshot.samples[0].key);
        assert!(ring.usage().bytes < 29 * 60 * 20_000);
        check(&snapshot, None, 20_000);
    }

    /// The samples are listed while the recording goes on.
    #[test]
    fn a_frozen_replay_does_not_change() {
        let len = 30_011;
        let store = MemoryStore::default();
        let mut ring = Ring::new(limits(10), 4 << 20, true);
        feed(&mut ring, Some(&store), 0..1000, len);
        let end = ring.last_video_dts();
        let wanted = ring.snapshot(end, 10).unwrap();
        let frozen = ring.freeze(end, 10).unwrap();
        // Fills the open GOP and block, then replaces everything.
        feed(&mut ring, Some(&store), 1000..4000, len);
        let clip = frozen.index().unwrap();
        assert_eq!(clip.samples, wanted.samples);
        assert_eq!((clip.start, clip.base, clip.end), (wanted.start, wanted.base, wanted.end));
        check(&clip, Some(&store), len);
    }

    #[test]
    fn every_mode_returns_the_same_bytes() {
        let len = 30_011;
        for budget in [0, 8 << 20, 1 << 40] {
            let store = MemoryStore::default();
            let mut ring = Ring::new(limits(10), budget, true);
            feed(&mut ring, Some(&store), 0..1800, len);
            let snapshot = ring.snapshot(ring.last_video_dts(), 10).unwrap();
            check(&snapshot, Some(&store), len);
        }
    }

    #[test]
    fn hybrid_writes_only_the_share_that_does_not_fit() {
        // 60 fps * 34952 B = 2 MiB/s, so a 64 s window needs 128 MiB.
        let run = |budget: u64| {
            let store = MemoryStore::default();
            let mut ring = Ring::new(limits(64), budget, true);
            feed(&mut ring, Some(&store), 0..60 * 600, 34_952);
            assert!(ring.usage().ram_bytes <= budget + 3 * BLOCK_SIZE as u64);
            store.written.load(Ordering::Relaxed) as f64
        };
        let disk = run(0);
        let half = run(66 << 20);
        assert!((half / disk - 0.5).abs() < 0.08, "wrote {:.2} of disk mode", half / disk);
        assert_eq!(run(1 << 40), 0.0);
    }

    #[test]
    fn pressure_moves_the_newest_blocks_out() {
        let store = MemoryStore::default();
        let mut ring = Ring::new(limits(30), 1 << 40, true);
        feed(&mut ring, Some(&store), 0..1800, 34_952);
        let before = ring.usage();
        ring.set_ram_budget(10 << 20);
        for job in ring.take_jobs() {
            job.run(&store).unwrap();
        }
        let after = ring.usage();
        assert!(after.ram_bytes <= 11 << 20);
        assert_eq!(after.ram_bytes + after.disk_bytes, before.ram_bytes + before.disk_bytes);
        assert!(ring.blocks.front().unwrap().in_ram() && !ring.blocks.back().unwrap().in_ram());
        check(&ring.snapshot(ring.last_video_dts(), 30).unwrap(), Some(&store), 34_952);
    }

    /// Writing a clip may take long. Meanwhile the capture asks the ring for its
    /// size and the buffer moves blocks to the disk, and neither must wait.
    #[test]
    fn a_slow_clip_blocks_neither_the_ring_nor_the_buffer() {
        let store = MemoryStore::default();
        let mut ring = Ring::new(limits(30), 0, true);
        let data = vec![7; BLOCK_SIZE];
        for n in 0..3 {
            let dts = n * TICKS_PER_SECOND;
            ring.push(Packet { track: 0, key: true, dts, composition_offset: 0, data: &data });
        }
        let job = ring.take_jobs().remove(0);
        let snapshot = ring.snapshot(ring.last_video_dts(), 30).unwrap();
        snapshot
            .for_each_piece(Some(&store), |piece| {
                assert!(piece[..3 * BLOCK_SIZE].iter().all(|b| *b == 7));
                assert_eq!(ring.usage().disk_bytes, 0);
                job.run(&store).unwrap();
                assert_eq!(ring.usage().disk_bytes, BLOCK_SIZE as u64);
                Ok(())
            })
            .unwrap();
        // The block that moved is still part of the clip.
        assert!(contents(&snapshot, Some(&store))[..3 * BLOCK_SIZE].iter().all(|b| *b == 7));
    }

    #[test]
    fn a_clip_is_read_in_large_pieces() {
        let store = MemoryStore::default();
        // A third of the log fits into memory, and the rest is on the disk in
        // whatever slots were free.
        let mut ring = Ring::new(limits(60), 40 << 20, true);
        feed(&mut ring, Some(&store), 0..9000, 34_952);
        let snapshot = ring.snapshot(ring.last_video_dts(), 60).unwrap();
        let disk = snapshot.blocks.iter().filter(|b| !b.in_ram()).count();
        assert!(disk > 2 * PIECE && disk < snapshot.blocks.len());
        check(&snapshot, Some(&store), 34_952);
        // All on the disk, one behind the other.
        let store = MemoryStore::default();
        let mut ring = Ring::new(limits(60), 0, true);
        feed(&mut ring, Some(&store), 0..3600, 34_952);
        let snapshot = ring.snapshot(ring.last_video_dts(), 60).unwrap();
        check(&snapshot, Some(&store), 34_952);
        let pieces = snapshot.blocks.len().div_ceil(PIECE) as u64;
        assert!(pieces > 2);
        assert_eq!(store.reads.load(Ordering::Relaxed), pieces);
    }

    #[test]
    fn a_failed_write_ends_the_reading() {
        let store = MemoryStore::default();
        let mut ring = Ring::new(limits(120), 0, true);
        feed(&mut ring, Some(&store), 0..7200, 34_952);
        let snapshot = ring.snapshot(ring.last_video_dts(), 120).unwrap();
        assert!(snapshot.blocks.len() > 6 * PIECE);
        let mut calls = 0;
        let result = snapshot.for_each_piece(Some(&store), |_| {
            calls += 1;
            if calls == 2 { Err(io::Error::other("full")) } else { Ok(()) }
        });
        assert_eq!(result.unwrap_err().to_string(), "full");
        assert_eq!(calls, 2);
        assert!(store.reads.load(Ordering::Relaxed) <= 4);
        // Without a store the blocks on the disk are lost.
        assert!(snapshot.for_each_piece(None, |_| Ok(())).is_err());
    }

    #[test]
    fn expired_blocks_never_reach_the_disk() {
        let store = MemoryStore::default();
        let mut ring = Ring::new(limits(4), 0, true);
        let mut late = Vec::new();
        for n in 0..3600 {
            let data = payload(n, 34_952);
            let key = n % 120 == 0;
            ring.push(Packet { track: 0, key, dts: n * FRAME, composition_offset: 0, data: &data });
            late.extend(ring.take_jobs());
        }
        for job in late {
            job.run(&store).unwrap();
        }
        // All frames together are 120 MB. The window and the GOPs around it are
        // 12 s of 2 MB each.
        assert!(store.written.load(Ordering::Relaxed) < 28 << 20);
    }

    #[test]
    fn snapshots_survive_eviction() {
        let store = MemoryStore::default();
        let mut ring = Ring::new(limits(5), 0, true);
        feed(&mut ring, Some(&store), 0..900, 34_952);
        let snapshot = ring.snapshot(ring.last_video_dts(), 5).unwrap();
        feed(&mut ring, Some(&store), 900..5400, 34_952);
        check(&snapshot, Some(&store), 34_952);
    }

    #[test]
    fn byte_cap_wins_over_the_window() {
        let mut ring = Ring::new(Limits { seconds: 600, max_bytes: 32 << 20 }, 0, false);
        feed(&mut ring, None, 0..6000, 34_952);
        assert!(ring.usage().bytes <= 40 << 20);
    }

    #[test]
    fn sound_without_a_picture_is_not_kept() {
        let mut ring = Ring::new(limits(600), 0, false);
        feed(&mut ring, None, 0..600, 900);
        let before = ring.usage().bytes;
        let sound = |ring: &mut Ring, seconds: std::ops::Range<i64>| {
            for n in seconds.start * 50..seconds.end * 50 {
                let dts = n * TICKS_PER_SECOND / 50;
                ring.push(Packet {
                    track: 1,
                    key: true,
                    dts,
                    composition_offset: 0,
                    data: &[1; 400],
                });
            }
        };
        // The monitor is gone for an hour, more than an index entry can express.
        sound(&mut ring, 10..3610);
        assert!(ring.usage().bytes < before + 6 * 50 * 400);
        assert_eq!(ring.usage().ticks, 599 * FRAME);
        let back = 3610 * 60;
        feed(&mut ring, None, back..back + 300, 900);
        let snapshot = ring.snapshot(ring.last_video_dts(), 600).unwrap();
        assert_eq!(snapshot.start, back * FRAME);
        check(&snapshot, None, 900);
    }

    /// Not every driver gives the key frame that it is asked for.
    #[test]
    fn a_clip_does_not_jump_over_a_standstill() {
        let mut ring = Ring::new(limits(600), 0, false);
        feed(&mut ring, None, 0..200, 900);
        let clip = |ring: &Ring| {
            let snapshot = ring.snapshot(ring.last_video_dts(), 600).unwrap();
            check(&snapshot, None, 900);
            (snapshot.start / FRAME, ring.last_video_dts() / FRAME)
        };
        // Two days later, and 70 frames before the next key frame.
        let back = 100_000 * 120 + 50;
        feed(&mut ring, None, back..back + 70, 900);
        assert_eq!(clip(&ring), (0, 199));
        feed(&mut ring, None, back + 70..back + 300, 900);
        assert_eq!(clip(&ring), (back + 70, back + 299));
    }

    #[test]
    fn a_still_screen_keeps_the_sound_of_the_first_second() {
        // Heartbeats of the recorder: on time, and as late as they can be.
        for frame in [TICKS_PER_SECOND / 2, TICKS_PER_SECOND * 58 / 100] {
            let mut ring = Ring::new(limits(8), 0, false);
            let tick = TICKS_PER_SECOND / 50;
            for now in (0..4000).map(|n| n * tick) {
                ring.push(Packet {
                    track: 1,
                    key: true,
                    dts: now - TICKS_PER_SECOND / 6,
                    composition_offset: 0,
                    data: &[1; 40],
                });
                // Five frames stay in the encoder.
                let i = now / frame - 5;
                if now / frame == (now - tick) / frame || i < 0 {
                    continue;
                }
                let (key, dts) = (i % 4 == 0, i * frame);
                ring.push(Packet { track: 0, key, dts, composition_offset: 0, data: &[0; 900] });
                // The hotkey can be pressed just before a key frame.
                for end in [dts - 1, dts].into_iter().filter(|_| i > 40) {
                    let clip = ring.snapshot(end, 8).unwrap();
                    assert!(end - clip.start >= 8 * TICKS_PER_SECOND);
                    let first = clip.samples.iter().find(|s| s.track == 1).unwrap().dts;
                    assert!(first <= clip.start, "sound starts {} late", first - clip.start);
                }
            }
        }
    }

    #[test]
    fn audio_that_arrived_before_the_key_frame_is_found() {
        let mut ring = Ring::new(limits(4), 0, false);
        for n in 0..1200i64 {
            // Audio runs 200 ms ahead of the video that was delayed by B-frames.
            let dts = n * FRAME;
            let audio = dts + TICKS_PER_SECOND / 5;
            ring.push(Packet {
                track: 1,
                key: true,
                dts: audio,
                composition_offset: 0,
                data: &[1; 40],
            });
            let key = n % 120 == 0;
            ring.push(Packet { track: 0, key, dts, composition_offset: 0, data: &[0; 900] });
        }
        let snapshot = ring.snapshot(ring.last_video_dts(), 4).unwrap();
        let first_audio = snapshot.samples.iter().find(|s| s.track == 1).unwrap().dts;
        assert!(
            first_audio <= snapshot.start,
            "audio starts {} late",
            first_audio - snapshot.start
        );
    }
}
