//! How the compositor runs as a process, and how it starts others.

use std::{
    fs::File,
    io::{self, Read},
    process::{Child, Command},
    time::Duration,
};

use rustix::{
    param::clock_ticks_per_second,
    thread::disable_transparent_huge_pages,
    time::{ClockId, clock_gettime},
};

/// Has the kernel give this process pages of 4 KB only. Where it gives huge ones to everybody, each of the renderer's
/// threads takes some of 2 MB, which is more than twice the memory all in all.
pub(crate) fn use_small_pages() -> io::Result<()> {
    Ok(disable_transparent_huge_pages(true)?)
}

/// The clock that says when a process started.
pub(crate) fn since_boot() -> Duration {
    let now = clock_gettime(ClockId::Boottime);
    Duration::new(now.tv_sec as u64, now.tv_nsec as u32)
}

/// Whether a process started at that time or later, as exact as the kernel says it.
pub(crate) fn started_since(process: i32, since: Duration) -> bool {
    let started = || {
        let stat = std::fs::read_to_string(format!("/proc/{process}/stat")).ok()?;
        // The name before it is in brackets and can have any letter in it.
        stat.rsplit_once(')')?.1.split_whitespace().nth(19)?.parse::<f64>().ok()
    };
    let ticks = clock_ticks_per_second() as f64;
    started().is_some_and(|started| (started + 1.) / ticks > since.as_secs_f64())
}

/// How much of the environment of a process is looked through. An app says itself how long it is.
const ENVIRONMENT: u64 = 1 << 20;

/// A variable of the environment that a process was started with.
pub(crate) fn variable(process: i32, name: &str) -> Option<String> {
    let mut all = Vec::new();
    File::open(format!("/proc/{process}/environ")).ok()?.take(ENVIRONMENT).read_to_end(&mut all).ok()?;
    let value = |one: &[u8]| String::from_utf8(one.strip_prefix(name.as_bytes())?.strip_prefix(b"=")?.to_vec()).ok();
    all.split(|byte| *byte == 0).find_map(value)
}

/// Starts a program. Every program is started here, which the `clippy.toml` of each crate that is in the compositor's
/// process sees to.
#[allow(clippy::disallowed_methods, reason = "this is the one place")]
pub fn start(command: &mut Command) -> io::Result<Child> {
    as_the_system_has_it(|| command.spawn())
}

/// Does something that starts a program, with the pages the system gives to everybody: a program inherits how its parent
/// has them when it is started. For [`start`], and for a library that starts one by itself, as Smithay does with Xwayland.
pub fn as_the_system_has_it<T>(start: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    disable_transparent_huge_pages(false)?;
    let started = start();
    use_small_pages()?;
    started
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]
mod tests {
    use std::{io::Write, process::Stdio};

    use super::*;

    #[test]
    fn a_process_says_when_it_was_started_and_with_what() {
        const LATER: Duration = Duration::from_millis(50);
        std::thread::sleep(LATER);
        let before = since_boot();
        let mut command = Command::new("cat");
        command.env("DWERG_TEST", "a=b").stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut cat = start(&mut command).unwrap();
        // Its environment is there once it runs, which is a moment after it was started.
        cat.stdin.as_mut().unwrap().write_all(b"x").unwrap();
        cat.stdout.as_mut().unwrap().read_exact(&mut [0]).unwrap();
        let [own, child] = [std::process::id(), cat.id()].map(|id| id as i32);
        assert!(
            started_since(child, before) && !started_since(own, before) && !started_since(child, since_boot() + LATER)
        );
        assert_eq!(variable(child, "DWERG_TEST").as_deref(), Some("a=b"));
        assert_eq!((variable(child, "DWERG"), variable(child, "DWERG_TEST_OTHER")), (None, None));
        drop(cat.stdin.take());
        cat.wait().unwrap();
    }
}
