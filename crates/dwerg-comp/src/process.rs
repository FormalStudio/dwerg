//! How the compositor runs as a process, and how it starts others.

use std::{
    io,
    process::{Child, Command},
    str::FromStr,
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

/// What the kernel says of a process, from its parent on.
fn stat<T: FromStr>(process: i32, field: usize) -> Option<T> {
    let stat = std::fs::read_to_string(format!("/proc/{process}/stat")).ok()?;
    // The name before it is in brackets and can have any letter in it.
    stat.rsplit_once(')')?.1.split_whitespace().nth(1 + field)?.parse().ok()
}

/// Whether a process started at that time or later, as exact as the kernel says it.
pub(crate) fn started_since(process: i32, since: Duration) -> bool {
    let ticks = clock_ticks_per_second() as f64;
    stat::<f64>(process, 18).is_some_and(|started| (started + 1.) / ticks > since.as_secs_f64())
}

/// Whether a process is another one or was started by it, over however many between. One whose parent has ended belongs to
/// nobody any more.
pub(crate) fn descends(process: i32, from: i32) -> bool {
    let parent = |process: &i32| stat(*process, 0);
    from > 1 && std::iter::successors(Some(process), parent).take(64).any(|process| process == from)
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
    use std::{
        io::{BufRead, BufReader},
        process::Stdio,
    };

    use super::*;

    #[test]
    fn a_process_descends_from_whatever_started_it() {
        const LATER: Duration = Duration::from_millis(50);
        std::thread::sleep(LATER);
        let before = since_boot();
        let mut command = Command::new("sh");
        command.args(["-c", "sleep 60 & echo $!; read _; kill $!"]).stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut shell = start(&mut command).unwrap();
        let mut line = String::new();
        BufReader::new(shell.stdout.take().unwrap()).read_line(&mut line).unwrap();
        let [own, child, grandchild] = [std::process::id() as i32, shell.id() as i32, line.trim().parse().unwrap()];
        assert!(descends(own, own) && descends(child, own) && descends(grandchild, own));
        assert!(!descends(own, child) && !descends(child, grandchild) && !descends(grandchild, 1));
        assert!(
            started_since(child, before) && !started_since(own, before) && !started_since(child, since_boot() + LATER)
        );
        drop(shell.stdin.take());
        shell.wait().unwrap();
    }
}
