//! What running programs cost: processor time, memory and threads.
//!
//!     cargo run --release -p latch-bench --example usage -- [seconds] latch obs64
//!
//! Processor time comes from the cycle counter of each process. The times that
//! Windows keeps are too coarse for programs this small.

use std::time::{Duration, Instant};

use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE},
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
                TH32CS_SNAPPROCESS,
            },
            ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
            Threading::{GetCurrentThread, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
            WindowsProgramming::{QueryProcessCycleTime, QueryThreadCycleTime},
        },
    },
    core::Result,
};

struct Process {
    name: String,
    handle: HANDLE,
    threads: u32,
}

impl Process {
    fn cycles(&self) -> u64 {
        let mut cycles = 0;
        // SAFETY: the handle is open and the out pointer is valid.
        let _ = unsafe { QueryProcessCycleTime(self.handle, &mut cycles) };
        cycles
    }

    /// Bytes in memory right now.
    fn memory(&self) -> usize {
        let mut memory = PROCESS_MEMORY_COUNTERS::default();
        let size = size_of_val(&memory) as u32;
        // SAFETY: the handle is open and the size is the one of the structure.
        let _ = unsafe { K32GetProcessMemoryInfo(self.handle, &mut memory, size) };
        memory.WorkingSetSize
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        // SAFETY: opened in `running` and closed once.
        let _ = unsafe { CloseHandle(self.handle) };
    }
}

fn main() -> Result<()> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let seconds = args.first().and_then(|a| a.parse().ok());
    if seconds.is_some() {
        args.remove(0);
    }
    if args.is_empty() {
        args.push("latch".into());
    }
    let processes = running(&args)?;
    let clock = cycles_per_second();
    let before: Vec<_> = processes.iter().map(Process::cycles).collect();
    let start = Instant::now();
    std::thread::sleep(Duration::from_secs(seconds.unwrap_or(30)));
    let elapsed = start.elapsed().as_secs_f64();
    println!("| Program | Share of one core | Mc/s | Memory | Threads |");
    println!("|---|---|---|---|---|");
    for name in &args {
        let mut sum = (0.0, 0, 0);
        for (process, before) in processes.iter().zip(&before).filter(|(p, _)| p.name == *name) {
            sum.0 += (process.cycles() - before) as f64 / elapsed;
            sum.1 += process.memory();
            sum.2 += process.threads;
        }
        if sum.2 == 0 {
            println!("| {name} | not running | | | |");
            continue;
        }
        println!(
            "| {name} | {:.1} % | {:.0} | {} MB | {} |",
            sum.0 / clock * 100.0,
            sum.0 / 1e6,
            sum.1 >> 20,
            sum.2
        );
    }
    Ok(())
}

/// Every process with one of these names, written without `.exe`.
fn running(names: &[String]) -> Result<Vec<Process>> {
    let mut found = Vec::new();
    // SAFETY: the entry knows its size, and every handle is closed once.
    unsafe {
        let list = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)?;
        let mut entry =
            PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(list, &mut entry).is_ok();
        while more {
            let len = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(0);
            let file = String::from_utf16_lossy(&entry.szExeFile[..len]).to_lowercase();
            let name = file.trim_end_matches(".exe");
            if let Some(name) = names.iter().find(|n| n.to_lowercase() == name)
                && let Ok(handle) =
                    OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, entry.th32ProcessID)
            {
                found.push(Process { name: name.clone(), handle, threads: entry.cntThreads });
            }
            more = Process32NextW(list, &mut entry).is_ok();
        }
        let _ = CloseHandle(list);
    }
    Ok(found)
}

/// Speed of the cycle counter, from a loop that keeps one core busy.
fn cycles_per_second() -> f64 {
    let thread = || {
        let mut cycles = 0;
        // SAFETY: the out pointer is valid.
        let _ = unsafe { QueryThreadCycleTime(GetCurrentThread(), &mut cycles) };
        cycles
    };
    let (start, before) = (Instant::now(), thread());
    while start.elapsed() < Duration::from_millis(100) {
        std::hint::spin_loop();
    }
    (thread() - before) as f64 / start.elapsed().as_secs_f64()
}
