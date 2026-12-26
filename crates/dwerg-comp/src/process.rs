//! How the compositor runs as a process, and how it starts others.

use std::{
    fs::File,
    io::{self, Read},
    os::{fd::AsRawFd as _, unix::net::UnixStream},
    process::{Child, Command},
    str::FromStr,
    time::Duration,
};

use rustix::{
    io::FdFlags,
    param::clock_ticks_per_second,
    thread::disable_transparent_huge_pages,
    time::{ClockId, clock_gettime},
};

use crate::shell_process::gpu;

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

/// A number that the kernel has of a process, counted from its state.
fn stat<T: FromStr>(process: i32, at: usize) -> Option<T> {
    let stat = std::fs::read_to_string(format!("/proc/{process}/stat")).ok()?;
    // The name before it is in brackets and can have any letter in it.
    stat.rsplit_once(')')?.1.split_whitespace().nth(at)?.parse().ok()
}

/// Whether a process started at that time or later, as exact as the kernel says it.
pub(crate) fn started_since(process: i32, since: Duration) -> bool {
    let ticks = clock_ticks_per_second() as f64;
    stat::<f64>(process, 19).is_some_and(|started| (started + 1.) / ticks > since.as_secs_f64())
}

/// Whether a process was started by another one, or by one that was. A process whose parent has ended is of nobody.
pub(crate) fn descends(process: i32, from: i32) -> bool {
    let parents = std::iter::successors(stat(process, 1), |process| stat(*process, 1));
    // One that ends on the way can leave its number to another, so there is no end to be sure of.
    parents.take(100).take_while(|parent: &i32| *parent > 1).any(|parent| parent == from)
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

/// Starts a client with a connection of its own in `WAYLAND_SOCKET`, and gives the compositor's end of that. `display` is for
/// `WAYLAND_DISPLAY`: GPUI, which every one of them draws with, only looks for Wayland when it is there. X11 is not for them.
pub(crate) fn start_client(command: &mut Command, display: &str) -> io::Result<(Child, UnixStream)> {
    let (ours, theirs) = UnixStream::pair()?;
    // std makes both ends close on exec. The client's has to survive it, and no other process is started before it is closed
    // here again.
    rustix::io::fcntl_setfd(&theirs, FdFlags::empty())?;
    command.env("WAYLAND_DISPLAY", display).env("WAYLAND_SOCKET", theirs.as_raw_fd().to_string());
    command.env_remove("DISPLAY");
    Ok((start(command.envs(gpu::environment()))?, ours))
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
        assert!(descends(child, own) && !descends(own, child) && !descends(own, own));
        assert_eq!(variable(child, "DWERG_TEST").as_deref(), Some("a=b"));
        assert_eq!((variable(child, "DWERG"), variable(child, "DWERG_TEST_OTHER")), (None, None));
        drop(cat.stdin.take());
        cat.wait().unwrap();
    }
}
