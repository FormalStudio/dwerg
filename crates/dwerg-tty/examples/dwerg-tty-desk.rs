//! The compositor on real displays with its test control socket, as `tests/vm` starts it in the virtual machine:
//! `dwerg-tty-desk <control socket> <wayland socket>`, and the shell's program with its arguments after that.
//! `dwerg-tty-desk would-light` only says which displays that would light, and needs no seat. With
//! `DWERG_TTY_TEST=kernel` its main thread is in one call of the kernel for over 200 ms whenever it was before others for
//! a second, with `loop` it is in its own code for that long, and with `lock` it waits for that long for a lock that
//! inherits its priority, whose owner does not rest. With `again` it does so once, and from then on it is busy
//! whenever it can get its priority back, and goes on for a while when it does. With `leaves` it leaves an open file to every program it
//! starts, as Mesa does with the render node of some GPUs.

use std::{
    cell::UnsafeCell,
    io::Write,
    os::fd::IntoRawFd,
    ptr::null_mut,
    sync::Barrier,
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

/// As NVIDIA's driver does when a thread of its own or of ours is busy in it.
fn lend() {
    struct Lock(UnsafeCell<libc::pthread_mutex_t>);
    // SAFETY: a mutex is there for more than one thread.
    unsafe impl Sync for Lock {}
    let lock = Lock(UnsafeCell::new(libc::PTHREAD_MUTEX_INITIALIZER));
    // SAFETY: the values outlive the calls, and nobody else has the mutex yet.
    unsafe {
        let mut kind = std::mem::zeroed();
        assert_eq!(libc::pthread_mutexattr_init(&mut kind), 0);
        assert_eq!(libc::pthread_mutexattr_setprotocol(&mut kind, libc::PTHREAD_PRIO_INHERIT), 0);
        assert_eq!(libc::pthread_mutex_init(lock.0.get(), &kind), 0);
    }
    let (lock, has_it) = (&lock, &Barrier::new(2));
    let locked = |during: &dyn Fn()| {
        // SAFETY: the mutex is there until both threads are done with it, and each gives it back itself.
        unsafe {
            assert_eq!(libc::pthread_mutex_lock(lock.0.get()), 0);
            during();
            assert_eq!(libc::pthread_mutex_unlock(lock.0.get()), 0);
        }
    };
    std::thread::scope(|scope| {
        scope.spawn(|| {
            locked(&|| {
                has_it.wait();
                spin();
            });
        });
        has_it.wait();
        locked(&|| {});
    });
}
