//! What a process costs, read from `/proc`.

use std::{
    collections::BTreeMap,
    fs,
    time::{Duration, Instant},
};

/// What a thread has done so far.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Ran {
    /// Times it was given a processor.
    times: u64,
    /// Nanoseconds it had one.
    time: u64,
}

fn threads(pids: &[u32]) -> BTreeMap<String, Ran> {
    let mut all = BTreeMap::new();
    for thread in pids.iter().flat_map(|pid| fs::read_dir(format!("/proc/{pid}/task")).unwrap().flatten()) {
        // A thread may end between the reads.
        let read = |file: &str| fs::read_to_string(thread.path().join(file)).ok();
        let (Some(name), Some(ran)) = (read("comm"), read("schedstat")) else { continue };
        let mut ran = ran.split_whitespace().map(|number| number.parse().unwrap());
        let (time, times) = (ran.next().unwrap(), ran.nth(1).unwrap());
        all.insert(format!("{} ({})", thread.file_name().to_string_lossy(), name.trim()), Ran { times, time });
    }
    assert!(!all.is_empty(), "nothing in /proc says what the processes {pids:?} did");
    all
}

/// How long rest is measured, since the budgets are for this long: a slower timer is not seen in less.
const REST: Duration = Duration::from_secs(20);

/// The threads of some processes that ran in 20 seconds in which the test did nothing, with how often they were given a
/// processor. One that never let go of it counts once. Empty when all were at rest.
///
/// Waits first for a second without any of it, for 20 at most, since what was done before ends in its own time.
pub fn wakeups(pids: &[u32]) -> BTreeMap<String, u64> {
    wakeups_after(pids, REST, Duration::from_secs(20))
}

fn wakeups_after(pids: &[u32], during: Duration, patience: Duration) -> BTreeMap<String, u64> {
    let ran = |during| {
        let before = threads(pids);
        std::thread::sleep(during);
        let ran = |(thread, now): (String, Ran)| {
            let before = before.get(&thread).copied().unwrap_or_default();
            (now != before).then(|| (thread, (now.times - before.times).max(1)))
        };
        threads(pids).into_iter().filter_map(ran).collect::<BTreeMap<_, _>>()
    };
    let begin = Instant::now();
    while !ran(Duration::from_secs(1)).is_empty() && begin.elapsed() < patience {}
    ran(during)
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

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;

    fn ran(script: &str) -> u64 {
        ran_in(script, Duration::from_secs(2))
    }

    fn ran_in(script: &str, during: Duration) -> u64 {
        let mut child = Command::new("bash").args(["-c", script]).spawn().unwrap();
        let woken = wakeups_after(&[child.id()], during, Duration::from_secs(1));
        child.kill().unwrap();
        child.wait().unwrap();
        woken.values().sum()
    }

    #[test]
    fn a_process_that_never_sleeps_is_not_at_rest() {
        assert!(ran("while :; do :; done") > 0);
    }

    #[test]
    fn a_process_that_waits_is_at_rest() {
        assert_eq!(ran("exec sleep 60"), 0);
    }

    #[test]
    fn one_wakeup_a_second_is_seen() {
        assert!(ran("exec 3<> <(:); while :; do read -t 0.9 -u 3; done") > 0);
    }

    #[test]
    fn a_timer_of_ten_seconds_is_seen_at_rest() {
        assert!(ran_in("exec 3<> <(:); while :; do read -t 10 -u 3; done", REST) > 0);
    }
}
