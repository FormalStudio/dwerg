//! What a process costs, read from `/proc`.

use std::{collections::BTreeMap, fs, time::Duration};

/// How often each thread of a process went to sleep so far. A thread that sleeps and is woken once counts one.
pub fn sleeps(pid: u32) -> BTreeMap<String, u64> {
    let mut all = BTreeMap::new();
    for thread in fs::read_dir(format!("/proc/{pid}/task")).unwrap().flatten() {
        // A thread may end between the two reads.
        let Ok(status) = fs::read_to_string(thread.path().join("status")) else { continue };
        let field = |name: &str| status.lines().find_map(|line| line.strip_prefix(name)).map(str::trim);
        let count = field("voluntary_ctxt_switches:").and_then(|n| n.parse().ok()).unwrap_or(0);
        let name = field("Name:").unwrap_or_default();
        all.insert(format!("{} ({name})", thread.file_name().to_string_lossy()), count);
    }
    all
}

/// The threads of some processes that woke up while the test did nothing, with how often. Empty when all were at rest.
pub fn wakeups(pids: &[u32], during: Duration) -> BTreeMap<String, u64> {
    let read = || pids.iter().flat_map(|pid| sleeps(*pid)).collect::<BTreeMap<_, _>>();
    let before = read();
    std::thread::sleep(during);
    let mut woken = read();
    woken.retain(|thread, count| {
        *count -= before.get(thread).copied().unwrap_or(0).min(*count);
        *count > 0
    });
    woken
}

/// A process's own memory in MB: `Anonymous` and `SwapPss` of `smaps_rollup`. The libraries it shares, the software
/// renderer's among them, are not in it.
pub fn memory(pid: u32) -> f64 {
    let smaps = fs::read_to_string(format!("/proc/{pid}/smaps_rollup")).unwrap();
    let kilobytes = |name: &str| {
        let line = smaps.lines().find_map(|line| line.strip_prefix(name)).unwrap_or("0 kB");
        line.trim().trim_end_matches(" kB").parse::<f64>().unwrap()
    };
    (kilobytes("Anonymous:") + kilobytes("SwapPss:")) / 1024.
}
