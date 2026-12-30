//! The compositor on real displays with its test control socket, as `tests/vm` starts it in the virtual machine:
//! `dwerg-tty-desk <control socket> <wayland socket>`, and the shell's program with its arguments after that.
//! `dwerg-tty-desk would-light` only says which displays that would light, and needs no seat. With
//! `DWERG_TTY_TEST=kernel` its main thread is in one call of the kernel for over 200 ms whenever it was before others for
//! a second, with `loop` it is in its own code for that long, and with `lock` it waits for that long for a lock that
//! inherits its priority, whose owner rests for a moment and then no more. With `again` it does so once, and from then on it is busy
//! whenever it can get its priority back, and goes on for a while when it does. With `leaves` it leaves an open file to every program it
//! starts, as Mesa does with the render node of some GPUs.

use std::{
    cell::UnsafeCell,
    io::Write,
    mem::MaybeUninit,
    os::fd::IntoRawFd,
    ptr::null_mut,
    sync::{Barrier, LazyLock},
    thread::JoinHandle,
    time::{Duration, Instant},
};

use dwerg_bus::Places;
use dwerg_comp::{Compositor, Options, backend::BackendError};
use rustix::{
    fs::{Mode, OFlags},
    mm::{Advice, MapFlags, ProtFlags, madvise, mmap_anonymous, munmap},
};
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use tracing_subscriber::{EnvFilter, filter::LevelFilter};

/// Longer than the kernel lets a realtime thread go on.
const STALL: Duration = Duration::from_millis(200);

fn main() -> Result<(), Box<dyn std::error::Error>> {
    if dwerg_comp::idle::effect_process()? || dwerg_comp::seat::layout_process()? {
        return Ok(());
    }
    dwerg_tty::hold_signals()?;
    let filter = EnvFilter::builder().with_default_directive(LevelFilter::INFO.into()).from_env_lossy();
    tracing_subscriber::fmt().with_env_filter(filter).with_writer(std::io::stderr).with_ansi(false).init();
    let mut arguments = std::env::args_os().skip(1);
    let mut next = || arguments.next().ok_or("too few arguments");
    let control = next()?;
    // Alone, so that a build without this has too few arguments and ends as well.
    if control == "would-light" {
        let card = std::env::var_os("DWERG_GPU").ok_or("DWERG_GPU names no card")?;
        let names = dwerg_tty::would_light(card.as_ref())?;
        return Ok(std::io::stdout().write_all((names.join("\n") + "\n").as_bytes())?);
    }
    let control = control.into();
    let socket = next()?.to_string_lossy().into_owned();
    let shell = arguments.collect();
    let options = Options { socket: Some(socket), control: Some(control), pointer: true, shell, ..Default::default() };
    let test = std::env::var("DWERG_TTY_TEST").unwrap_or_default();
    if test == "leaves" {
        let _ = rustix::fs::open("/dev/zero", OFlags::RDONLY, Mode::empty())?.into_raw_fd();
    }
    let stalls: Option<fn()> = match test.as_str() {
        "kernel" => Some(fill),
        "loop" => Some(spin),
        "lock" => Some(lend),
        _ => None,
    };
    let mut compositor = Compositor::new(options, |handle| {
        if test == "again" {
            let timer = Timer::from_duration(Duration::from_secs(1));
            handle.insert_source(timer, busy()).map_err(|error| BackendError::Unavailable(error.to_string()))?;
        }
        if let Some(stall) = stalls {
            let mut before = false;
            let look = move |_, _: &mut (), _: &mut _| {
                let now = dwerg_tty::is_raised();
                if before && now {
                    stall();
                }
                before = now;
                TimeoutAction::ToDuration(Duration::from_secs(1))
            };
            let timer = Timer::from_duration(Duration::from_secs(1));
            handle.insert_source(timer, look).map_err(|error| BackendError::Unavailable(error.to_string()))?;
        }
        dwerg_tty::open(handle)
    })?;
    let session = std::env::var("XDG_SESSION_ID").ok();
    compositor.connect_bus(|teller| dwerg_bus::start(Places { session, ..Places::default() }, teller))?;
    compositor.run()?;
    Ok(())
}

fn busy<S>() -> impl FnMut(Instant, &mut (), &mut S) -> TimeoutAction {
    let mut had_it = false;
    move |_, (), _| {
        let raised = dwerg_tty::is_raised;
        if !had_it {
            had_it = raised();
            if had_it {
                spin();
            }
            return TimeoutAction::ToDuration(Duration::from_secs(1));
        }
        let begin = Instant::now();
        while !raised() && begin.elapsed() < Duration::from_millis(60) {}
        let begin = Instant::now();
        while raised() && begin.elapsed() < Duration::from_millis(95) {}
        // Long enough for the watcher to see it at rest.
        TimeoutAction::ToDuration(Duration::from_millis(25))
    }
}

/// The kernel looks at its limits, and tells of them, only on the way out of the call.
fn fill() {
    // Each page of it is the one empty page there is, so this takes 64 MB, for the tables.
    const SIZE: usize = 32 << 30;
    let begin = Instant::now();
    // SAFETY: the memory is new, and nothing else knows of it.
    let done = unsafe {
        mmap_anonymous(null_mut(), SIZE, ProtFlags::READ, MapFlags::PRIVATE | MapFlags::NORESERVE).and_then(|memory| {
            // Fails in a kernel that has no huge pages.
            let _ = madvise(memory, SIZE, Advice::LinuxNoHugepage);
            madvise(memory, SIZE, Advice::LinuxPopulateRead)?;
            let took = begin.elapsed();
            munmap(memory, SIZE)?;
            Ok(took)
        })
    };
    assert!(done.is_ok_and(|took| took > STALL), "it was not in the kernel for so long: {done:?}");
    tracing::info!("the kernel took {done:?}");
}

fn spin() {
    let begin = Instant::now();
    while begin.elapsed() < STALL * 2 {}
}

/// A lock whose owner gets the priority of whoever waits for it.
struct Lock(Box<UnsafeCell<MaybeUninit<libc::pthread_mutex_t>>>);

// SAFETY: a mutex is there for more than one thread.
unsafe impl Sync for Lock {}
// SAFETY: it is not locked when it moves, and stays at its place in memory.
unsafe impl Send for Lock {}

impl Lock {
    fn new() -> Self {
        let lock = Box::new(UnsafeCell::new(MaybeUninit::uninit()));
        let mut kind = MaybeUninit::uninit();
        // SAFETY: the values outlive the calls, and nobody else has the mutex yet.
        unsafe {
            assert_eq!(libc::pthread_mutexattr_init(kind.as_mut_ptr()), 0);
            assert_eq!(libc::pthread_mutexattr_setprotocol(kind.as_mut_ptr(), libc::PTHREAD_PRIO_INHERIT), 0);
            assert_eq!(libc::pthread_mutex_init(lock.get().cast(), kind.as_ptr()), 0);
            assert_eq!(libc::pthread_mutexattr_destroy(kind.as_mut_ptr()), 0);
        }
        Self(lock)
    }

    fn during(&self, held: impl FnOnce()) {
        // SAFETY: the mutex was made, and the thread that locks it gives it back.
        unsafe {
            assert_eq!(libc::pthread_mutex_lock(self.0.get().cast()), 0);
            held();
            assert_eq!(libc::pthread_mutex_unlock(self.0.get().cast()), 0);
        }
    }
}

/// As NVIDIA's driver does when another thread is busy in it. It is the same thread each time.
fn lend() {
    static LOCK: LazyLock<Lock> = LazyLock::new(Lock::new);
    static BOTH: Barrier = Barrier::new(2);
    static WORKER: LazyLock<JoinHandle<()>> = LazyLock::new(|| {
        std::thread::spawn(|| {
            loop {
                BOTH.wait();
                LOCK.during(|| {
                    BOTH.wait();
                    // Whoever waits for the lock of a thread that runs may spin for it, and surely sleeps only when that one is
                    // off its processor, as on a busy machine.
                    std::thread::sleep(STALL / 4);
                    spin();
                });
            }
        })
    });
    assert!(!WORKER.is_finished());
    BOTH.wait();
    BOTH.wait();
    LOCK.during(|| {});
}
