//! How the compositor runs as a process, and how it starts others.

use std::{
    fs::File,
    io::{self, Read},
    os::{
        fd::{AsRawFd as _, RawFd},
        unix::{net::UnixStream, process::CommandExt as _},
    },
    process::{Child, ChildStdin, ChildStdout, Command, ExitStatus},
    str::FromStr,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use rustix::{
    io::FdFlags,
    param::clock_ticks_per_second,
    process::{Signal, getppid, set_parent_process_death_signal},
    thread::disable_transparent_huge_pages,
    time::{ClockId, clock_gettime},
};

use crate::shell_process::gpu;

/// Has the kernel give this process pages of 4 KB only. Where it gives huge ones to everybody, each of the renderer's
/// threads takes some of 2 MB, which is more than twice the memory all in all.
pub(crate) fn use_small_pages() -> io::Result<()> {
    Ok(disable_transparent_huge_pages(true)?)
}

/// Ends this process with the one that started it, which can have ended already.
pub(crate) fn end_with_parent() -> io::Result<()> {
    set_parent_process_death_signal(Some(Signal::TERM))?;
    if getppid().is_none_or(|parent| parent.is_init()) { Err(io::ErrorKind::BrokenPipe.into()) } else { Ok(()) }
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

/// The process that started one, the one that started that, and so on. A process whose parent has ended is of nobody.
fn parents(process: i32) -> impl Iterator<Item = i32> {
    let parents = std::iter::successors(stat(process, 1), |process| stat(*process, 1));
    // One that ends on the way can leave its number to another, so there is no end to be sure of.
    parents.take(100).take_while(|parent| *parent > 1)
}

/// Whether a process was started by another one, or by one that was.
pub(crate) fn descends(process: i32, from: i32) -> bool {
    parents(process).any(|parent| parent == from)
}

/// Whether one process that `counts` started both, or what did. This one never does, nor what it was started by: all apps
/// can be of those.
pub(crate) fn have_one_origin(process: i32, other: i32, counts: impl Fn(i32) -> bool) -> bool {
    let own = std::process::id().cast_signed();
    let session: Vec<_> = std::iter::once(own).chain(parents(own)).collect();
    let origins = |process| parents(process).take_while(|parent| !session.contains(parent));
    let others: Vec<_> = origins(other).collect();
    origins(process).any(|parent| others.contains(&parent) && counts(parent))
}

/// A program that one thread waits for and another one can end. That closes what the first one reads from.
pub(crate) struct Process(Mutex<Option<Child>>);

impl Process {
    pub fn stop(&self) {
        if let Some(child) = self.0.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
            let _ = child.kill();
        }
    }
}

/// The side of the thread that waits. The program does not outlive this.
pub(crate) struct Reap {
    pub process: Arc<Process>,
}

impl Reap {
    pub fn new(child: Child) -> Self {
        Self { process: Arc::new(Process(Mutex::new(Some(child)))) }
    }

    pub fn input(&self) -> io::Result<ChildStdin> {
        self.takes(|child| child.stdin.take())
    }

    pub fn output(&self) -> io::Result<ChildStdout> {
        self.takes(|child| child.stdout.take())
    }

    fn takes<T>(&self, what: impl FnOnce(&mut Child) -> Option<T>) -> io::Result<T> {
        let mut child = self.process.0.lock().unwrap_or_else(PoisonError::into_inner);
        child.as_mut().and_then(what).ok_or(io::ErrorKind::BrokenPipe.into())
    }

    /// For one that has closed its output, since nobody can stop it any more.
    pub fn wait(self) -> io::Result<ExitStatus> {
        let child = self.process.0.lock().unwrap_or_else(PoisonError::into_inner).take();
        child.ok_or(io::ErrorKind::BrokenPipe)?.wait()
    }
}

impl Drop for Reap {
    fn drop(&mut self) {
        let child = self.process.0.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some(mut child) = child {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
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
pub fn start(command: &mut Command) -> io::Result<Child> {
    start_with(command, None)
}

#[allow(clippy::disallowed_methods, reason = "this is the one place")]
fn start_with(command: &mut Command, given: Option<RawFd>) -> io::Result<Child> {
    if OPENING.load(Ordering::Relaxed) > 0 {
        keep_files_from(command, given);
    }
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
    Ok((start_with(command.envs(gpu::environment()), Some(theirs.as_raw_fd()))?, ours))
}

/// Does something that starts a program, with the pages the system gives to everybody: a program inherits how its parent
/// has them when it is started. For [`start`], and for a library that starts one by itself, as Smithay does with Xwayland.
pub fn as_the_system_has_it<T>(start: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    disable_transparent_huge_pages(false)?;
    let started = start();
    use_small_pages()?;
    started
}

/// Mesa opens the render node a second time and leaves that file to every program that is started here, the shell and all apps,
/// with the compositor's own pictures in it.
pub fn keep_files_from_programs() {
    if let Err(error) = keep_files() {
        tracing::warn!(%error, "programs that are started get files of the GPU");
    }
}

/// No program that is started from now on has a file that is open here, but for those it is given.
fn keep_files() -> io::Result<()> {
    if all_are_kept() { Ok(()) } else { each_file_is_kept() }
}

/// The same where the kernel or a filter of its calls refuses to do it at once.
fn each_file_is_kept() -> io::Result<()> {
    for entry in std::fs::read_dir("/proc/self/fd")? {
        let file = entry?.file_name().to_str().and_then(|name| name.parse().ok()).filter(|file| *file > 2);
        // SAFETY: it closes nothing.
        if file.is_some_and(|file: libc::c_int| unsafe { libc::fcntl(file, libc::F_SETFD, libc::FD_CLOEXEC) } != 0) {
            let error = io::Error::last_os_error();
            // Another thread can have closed it since the list was read.
            if error.raw_os_error() != Some(libc::EBADF) {
                return Err(error);
            }
        }
    }
    Ok(())
}

/// Says whether the kernel did it at once.
fn all_are_kept() -> bool {
    // SAFETY: it closes nothing.
    unsafe { libc::close_range(3, libc::c_uint::MAX, libc::CLOSE_RANGE_CLOEXEC as libc::c_int) == 0 }
}

/// How many GPUs a thread is opening now.
static OPENING: AtomicUsize = AtomicUsize::new(0);

/// A thread begins to open a GPU. Until [`gpu_is_open`] any file here can be one that Mesa leaves to programs. Both are for the
/// main thread, which starts all programs.
pub fn gpu_opens() {
    OPENING.fetch_add(1, Ordering::Relaxed);
}

/// That thread is done, whether it could open it or not.
pub fn gpu_is_open() {
    keep_files_from_programs();
    OPENING.fetch_sub(1, Ordering::Relaxed);
}

/// Has a program let go of all files but its first three and the one it is given, whatever other threads open meanwhile. Only
/// while they do, since the process is copied for it.
fn keep_files_from(command: &mut Command, given: Option<RawFd>) {
    let keep = move || {
        if !all_are_kept() {
            let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
            // SAFETY: it writes to the limit alone.
            unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &raw mut limit) };
            for file in 3..limit.rlim_cur.min(1 << 20) as RawFd {
                // SAFETY: it closes nothing, and fails where no file is open.
                unsafe { libc::fcntl(file, libc::F_SETFD, libc::FD_CLOEXEC) };
            }
        }
        // SAFETY: the file is open in the parent for as long as this runs.
        match given.map(|file| unsafe { libc::fcntl(file, libc::F_SETFD, 0) }) {
            Some(-1) => Err(io::Error::last_os_error()),
            _ => Ok(()),
        }
    };
    // SAFETY: it makes system calls only, and neither allocates nor locks.
    unsafe { command.pre_exec(keep) };
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]
mod tests {
    use std::{
        io::{BufRead, Write},
        process::Stdio,
    };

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

    #[test]
    fn two_processes_of_one_program_have_one_origin_and_two_programs_have_none() {
        let starts = || {
            let mut command = Command::new("sh");
            // What runs beside a shell reads nothing unless it is told to.
            command.args(["-c", "exec 3<&0; cat <&3 & echo $!; cat <&3 & echo $!; wait"]);
            let mut program = start(command.stdin(Stdio::piped()).stdout(Stdio::piped())).unwrap();
            let mut said = io::BufReader::new(program.stdout.take().unwrap()).lines();
            let children = [(); 2].map(|()| said.next().unwrap().unwrap().parse::<i32>().unwrap());
            (program, children)
        };
        let ((mut one, [first, second]), (mut other, [third, _])) = (starts(), starts());
        let from = one.id() as i32;
        assert!(have_one_origin(first, second, |origin| origin == from));
        assert!(!have_one_origin(first, second, |_| false));
        assert!(!have_one_origin(first, third, |_| true), "this process started both");
        for program in [&mut one, &mut other] {
            drop(program.stdin.take());
            program.wait().unwrap();
        }
    }

    #[test]
    fn programs_get_no_file_where_the_kernel_does_not_do_it_at_once() {
        let file = File::open("/dev/null").unwrap();
        rustix::io::fcntl_setfd(&file, FdFlags::empty()).unwrap();
        each_file_is_kept().unwrap();
        assert_eq!(rustix::io::fcntl_getfd(&file).unwrap(), FdFlags::CLOEXEC);
    }

    #[test]
    fn a_program_that_starts_while_a_gpu_opens_has_only_the_file_it_is_given() {
        gpu_opens();
        let left = File::open("/dev/null").unwrap();
        rustix::io::fcntl_setfd(&left, FdFlags::empty()).unwrap();
        let mut command = Command::new("sh");
        command.args(["-c", "for file in /proc/$$/fd/*; do readlink $file; done; echo; echo $WAYLAND_SOCKET"]);
        let (child, _ours) =
            start_client(command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()), "wayland-0")
                .unwrap();
        let said = String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap();
        let sockets = said.lines().filter(|file| file.starts_with("socket:")).count();
        // The first one is what it reads from.
        let nulls = said.lines().filter(|file| *file == "/dev/null").count();
        assert_eq!((sockets, nulls), (1, 1), "{said}");
        gpu_is_open();
        assert_eq!(rustix::io::fcntl_getfd(&left).unwrap(), FdFlags::CLOEXEC);
    }
}
