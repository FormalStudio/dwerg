//! The main thread before every ordinary one, so that a busy machine misses no frame, and with a limit, so that a mistake
//! in it does not take the machine.

use std::{io, time::Duration};

/// Below everything else that is realtime: the driver's thread that stamps the flips, and the sound.
const PRIORITY: libc::c_int = 1;

/// How long the thread may run without waiting for anything. The slowest frame there is takes a tenth of it.
const LIMIT: Duration = Duration::from_millis(200);

/// Runs on the main thread, to which the kernel gives a signal for the whole process first. No child has it after `exec`.
extern "C" fn give_up(_: libc::c_int) {
    let ordinary = libc::sched_param { sched_priority: 0 };
    let said = b"the main thread did not come to rest, and is not before others any more\n";
    // SAFETY: both only call the kernel, which a signal handler may. The flag stays, since taking it off needs a right that
    // this process does not have.
    unsafe {
        libc::sched_setscheduler(libc::getpid(), libc::SCHED_OTHER | libc::SCHED_RESET_ON_FORK, &ordinary);
        libc::write(libc::STDERR_FILENO, said.as_ptr().cast(), said.len());
    }
}

/// Puts the calling thread, which has to be the first of the process, before all ordinary ones, if the login allows it. No
/// thread or program started by it has that.
pub fn raise() -> io::Result<()> {
    let done = |result: libc::c_int| if result == 0 { Ok(()) } else { Err(io::Error::last_os_error()) };
    let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    let first = libc::sched_param { sched_priority: PRIORITY };
    // SAFETY: each call gets a pointer to a value that outlives it, and the handler is one that may run at any moment.
    unsafe {
        done(libc::getrlimit(libc::RLIMIT_RTTIME, &mut limit))?;
        limit.rlim_cur = limit.rlim_max.min(LIMIT.as_micros() as libc::rlim_t);
        done(libc::setrlimit(libc::RLIMIT_RTTIME, &limit))?;
        if libc::signal(libc::SIGXCPU, give_up as *const () as libc::sighandler_t) == libc::SIG_ERR {
            return Err(io::Error::last_os_error());
        }
        done(libc::sched_setscheduler(0, libc::SCHED_RR | libc::SCHED_RESET_ON_FORK, &first))?;
        // A program whose file gives it a right belongs to the administrator in /proc, and so does its core dump.
        done(libc::prctl(libc::PR_SET_DUMPABLE, 1))
    }
}

/// Whether the first thread of the process still is before the ordinary ones. It is not when [`LIMIT`] was reached since.
pub fn is_raised() -> bool {
    // SAFETY: both only ask the kernel.
    unsafe { libc::sched_getscheduler(libc::getpid()) & !libc::SCHED_RESET_ON_FORK == libc::SCHED_RR }
}
