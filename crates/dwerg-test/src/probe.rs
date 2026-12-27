//! What a process costs, read from `/proc`.

use std::{
    collections::BTreeMap,
    fs,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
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

/// The processes that a process started.
pub fn children(pid: u32) -> Vec<u32> {
    let threads = fs::read_dir(format!("/proc/{pid}/task")).into_iter().flatten().flatten();
    // A thread may end between the reads.
    let of = |thread: fs::DirEntry| fs::read_to_string(thread.path().join("children")).unwrap_or_default();
    threads
        .flat_map(|thread| of(thread).split_whitespace().map(|pid| pid.parse().unwrap()).collect::<Vec<_>>())
        .collect()
}

/// The state of each thread of a process, by the letter that the kernel has for it. None once the process is gone.
pub fn states(pid: u32) -> Vec<char> {
    let threads = fs::read_dir(format!("/proc/{pid}/task")).into_iter().flatten().flatten();
    // The name before it can have a bracket in it as well.
    let state = |stat: String| stat.rsplit_once(") ")?.1.chars().next();
    threads.filter_map(|thread| state(fs::read_to_string(thread.path().join("stat")).ok()?)).collect()
}

/// Every thread that a test's result can depend on, with its state and how often it was given a processor: those of this
/// process but for the one that asks, and those of each process it started, and of those they started.
fn everybody() -> BTreeMap<String, (char, String)> {
    let me = fs::read_link("/proc/thread-self").unwrap();
    let mut pids = vec![std::process::id()];
    let mut all = BTreeMap::new();
    while let Some(pid) = pids.pop() {
        pids.extend(children(pid));
        for thread in fs::read_dir(format!("/proc/{pid}/task")).into_iter().flatten().flatten() {
            if thread.path().ends_with(&me) {
                continue;
            }
            let read = |file: &str| fs::read_to_string(thread.path().join(file)).ok();
            // The count first: one that was woken after it is seen by its state, or by the count of the next look.
            let (Some(ran), Some(stat)) = (read("schedstat"), read("stat")) else { continue };
            let (name, rest) = stat.rsplit_once(") ").unwrap();
            let times = ran.split_whitespace().nth(2).unwrap().to_owned();
            all.insert(name.to_owned(), (rest.chars().next().unwrap(), times));
        }
    }
    all
}

/// Waits until everything has been said and done: no thread of this process but the caller's runs, and none of any process
/// it started. Each waits for something that only the caller, or time, can bring.
///
/// Who sends something to another thread runs until that one is awake. So when all sleep in two looks and none ran in
/// between, all slept at one moment, and nothing was on its way.
pub fn settle(patience: Duration) {
    let begin = Instant::now();
    let mut before = everybody();
    loop {
        let now = everybody();
        let awake = |state: char| matches!(state, 'R' | 'D');
        if now == before && !now.values().any(|(state, _)| awake(*state)) {
            return;
        }
        if begin.elapsed() > patience {
            let busy = now.iter().filter(|(thread, now)| awake(now.0) || before.get(*thread) != Some(now));
            panic!("these threads never rest (number, name, state, times): {:#?}", busy.collect::<Vec<_>>());
        }
        before = now;
        std::thread::sleep(Duration::from_micros(100));
    }
}

/// Whether the kernel gives a process pages of 2 MB, where it does so at all.
pub fn has_huge_pages(pid: u32) -> bool {
    let status = fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    let line = status.lines().find_map(|line| line.strip_prefix("THP_enabled:")).expect("a kernel without THP_enabled");
    line.trim() == "1"
}

/// How long rest is measured, since the budgets are for this long: a slower timer is not seen in less.
const REST: Duration = Duration::from_secs(20);

/// How many seconds have to be quiet before that. A window of GPUI gives its buffers back ten seconds after it last drew.
const QUIET: u32 = 11;

/// The threads of some processes that ran in 20 seconds in which the test did nothing, with how often they were given a
/// processor. One that never let go of it counts once. Empty when all were at rest.
///
/// Waits first for [`QUIET`] seconds without any of it, for 40 at most, since what was done before ends in its own time.
pub fn wakeups(pids: &[u32]) -> BTreeMap<String, u64> {
    wakeups_after(pids, REST, QUIET, Duration::from_secs(40), || true)
}

/// The same for a shell whose clock shows the minutes and draws when one begins. The 20 seconds lie within one minute.
pub fn wakeups_within_a_minute(pids: &[u32]) -> BTreeMap<String, u64> {
    let is_first = std::cell::Cell::new(true);
    let has_room = || {
        if is_first.take() {
            let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64 % 60_000;
            std::thread::sleep(Duration::from_millis(60_001 - now));
        }
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() % 60;
        // In the first second the clock may not have drawn yet.
        (1..58 - REST.as_secs()).contains(&now)
    };
    // It can become quiet when there is no room any more, and does again after the clock has drawn.
    wakeups_after(pids, REST, QUIET, Duration::from_secs(100), has_room)
}

fn wakeups_after(
    pids: &[u32],
    during: Duration,
    quiet: u32,
    patience: Duration,
    may_begin: impl Fn() -> bool,
) -> BTreeMap<String, u64> {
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
    let mut seconds = 0;
    while (seconds < quiet || !may_begin()) && begin.elapsed() < patience {
        seconds = if ran(Duration::from_secs(1)).is_empty() { seconds + 1 } else { 0 };
    }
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
        ran_in(script, Duration::from_secs(2), Duration::from_secs(1))
    }

    fn ran_in(script: &str, during: Duration, patience: Duration) -> u64 {
        let mut child = Command::new("bash").args(["-c", script]).spawn().unwrap();
        let woken = wakeups_after(&[child.id()], during, 1, patience, || true);
        child.kill().unwrap();
        child.wait().unwrap();
        woken.values().sum()
    }

    /// One that computes, one that answers in its own time, and a process.
    #[test]
    fn nothing_is_settled_while_a_thread_or_a_process_runs() {
        let (say, hear) = std::sync::mpsc::channel::<()>();
        let (answer, answers) = std::sync::mpsc::channel();
        let compute = |ms| {
            let begin = Instant::now();
            while begin.elapsed() < Duration::from_millis(ms) {}
        };
        let answering = std::thread::spawn(move || {
            while hear.recv().is_ok() {
                compute(100);
                answer.send(()).unwrap();
            }
        });
        for _ in 0..3 {
            say.send(()).unwrap();
            settle(Duration::from_secs(20));
            answers.try_recv().expect("it had not answered");
        }
        drop(say);
        answering.join().unwrap();

        let file = tempfile::NamedTempFile::new().unwrap();
        let script =
            format!("(for i in {{1..20000}}; do :; done; echo done > {}; exec sleep 60)", file.path().display());
        let mut child = Command::new("bash").args(["-c", &script]).spawn().unwrap();
        settle(Duration::from_secs(20));
        assert_eq!(fs::read_to_string(file.path()).unwrap(), "done\n");
        for grandchild in children(child.id()) {
            Command::new("kill").arg(grandchild.to_string()).status().unwrap();
        }
        child.kill().unwrap();
        child.wait().unwrap();
    }

    #[test]
    #[should_panic(expected = "these threads never rest")]
    fn a_thread_that_never_rests_is_named() {
        std::thread::spawn(|| {
            loop {
                std::hint::spin_loop();
            }
        });
        settle(Duration::from_millis(300));
    }

    #[test]
    fn a_process_that_never_sleeps_is_not_at_rest() {
        assert!(ran("while :; do :; done") > 0);
    }

    #[test]
    fn a_process_that_waits_is_at_rest() {
        // It has to have started, which is no rest.
        assert_eq!(ran_in("exec sleep 60", Duration::from_secs(2), Duration::from_secs(20)), 0);
    }

    #[test]
    fn one_wakeup_a_second_is_seen() {
        assert!(ran("exec 3<> <(:); while :; do read -t 0.9 -u 3; done") > 0);
    }

    #[test]
    fn a_timer_of_ten_seconds_is_seen_at_rest() {
        assert!(ran_in("exec 3<> <(:); while :; do read -t 10 -u 3; done", REST, Duration::from_secs(1)) > 0);
    }
}
