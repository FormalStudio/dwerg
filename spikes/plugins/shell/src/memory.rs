use std::collections::BTreeSet;
use std::fs::{self, File};
use std::os::unix::fs::FileExt;
use std::time::Duration;

#[derive(Debug, Clone, Copy, Default)]
pub struct Memory {
    /// Proportional set size plus swap, the measure docs/VISION.md uses.
    pub pss: u64,
    /// Pages no other process shares: what stopping this one gives back.
    pub private: u64,
    /// `private` if the kernel had 16 KB pages, as Aurora Silicon's does.
    pub private_16k: u64,
    /// Page tables, which the other fields leave out.
    pub tables: u64,
}

impl std::ops::AddAssign for Memory {
    fn add_assign(&mut self, other: Self) {
        self.pss += other.pss;
        self.private += other.private;
        self.private_16k += other.private_16k;
        self.tables += other.tables;
    }
}

pub fn memory(pid: u32) -> Memory {
    let rollup = fs::read_to_string(format!("/proc/{pid}/smaps_rollup")).expect("smaps_rollup");
    let field = |name: &str| -> u64 {
        let line = rollup.lines().find(|line| line.starts_with(name)).expect(name);
        line.split_whitespace().nth(1).and_then(|kb| kb.parse::<u64>().ok()).expect("a number") * 1024
    };
    Memory {
        pss: field("Pss:") + field("SwapPss:"),
        private: field("Private_Clean:") + field("Private_Dirty:") + field("Swap:"),
        private_16k: blocks(pid) * 16 * 1024,
        tables: status(pid, "VmPTE:") * 1024,
    }
}

pub fn status(pid: u32, name: &str) -> u64 {
    let status = fs::read_to_string(format!("/proc/{pid}/status")).expect("status");
    let line = status.lines().find(|line| line.starts_with(name)).expect(name);
    line.split_whitespace().nth(1).and_then(|value| value.parse().ok()).expect("a number")
}

/// Counts the 16 KB blocks that hold at least one page mapped by this process alone.
fn blocks(pid: u32) -> u64 {
    const EXCLUSIVE: u64 = 1 << 56;
    const SWAPPED: u64 = 1 << 62;
    const PRESENT: u64 = 1 << 63;
    let pages = File::open(format!("/proc/{pid}/pagemap")).expect("pagemap");
    let maps = fs::read_to_string(format!("/proc/{pid}/maps")).expect("maps");
    let mut blocks = BTreeSet::new();
    for line in maps.lines().filter(|line| !line.contains("[v")) {
        let (start, end) = line.split(' ').next().and_then(|range| range.split_once('-')).expect("a range");
        let page = |address: &str| u64::from_str_radix(address, 16).expect("an address") / 4096;
        let (mut next, end) = (page(start), page(end));
        let mut entries = vec![0; 8 * 65536];
        // Wasmtime reserves gigabytes that no page backs. Reading their entries takes milliseconds.
        while next < end {
            let count = (end - next).min(65536) as usize;
            let read = pages.read_at(&mut entries[..count * 8], next * 8).expect("pagemap entries") / 8;
            if read == 0 {
                break;
            }
            for (index, entry) in entries[..read * 8].as_chunks().0.iter().enumerate() {
                let entry = u64::from_le_bytes(*entry);
                if entry & SWAPPED != 0 || entry & (PRESENT | EXCLUSIVE) == PRESENT | EXCLUSIVE {
                    blocks.insert((next + index as u64) / 4);
                }
            }
            next += read as u64;
        }
    }
    blocks.len() as u64
}

/// Processor time of every thread of a process, zero once it is gone.
pub fn cpu_time(pid: u32) -> Duration {
    let threads = fs::read_dir(format!("/proc/{pid}/task"));
    let nanoseconds = threads.into_iter().flatten().flatten().filter_map(|thread| {
        fs::read_to_string(thread.path().join("schedstat")).ok()?.split(' ').next()?.parse::<u64>().ok()
    });
    Duration::from_nanos(nanoseconds.sum())
}
