//! The main thread before every ordinary one, so that a busy machine misses no frame, and with a limit, so that a mistake
//! in it does not take the machine. The right to it comes from rtkit, which gives it to one thread. A right of the
//! program's own would also be one of every library that a user has it load.

use std::{io, thread};

use zbus::{Connection, proxy};

/// Below everything else that is realtime: the driver's thread that stamps the flips, and the sound.
const PRIORITY: u32 = 1;

#[proxy(
    interface = "org.freedesktop.RealtimeKit1",
    default_service = "org.freedesktop.RealtimeKit1",
    default_path = "/org/freedesktop/RealtimeKit1",
    gen_blocking = false
)]
trait RealtimeKit {
    /// Of the calling process.
    fn make_thread_realtime(&self, thread: u64, priority: u32) -> zbus::Result<()>;
    /// The highest hard limit that it accepts, in microseconds.
    #[zbus(property(emits_changed_signal = "false"), name = "RTTimeUSecMax")]
    fn longest(&self) -> zbus::Result<i64>;
}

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

/// Has the first thread of the process put before all ordinary ones, whenever rtkit gets to it. No thread or program
/// started by it has that. Without rtkit it stays an ordinary one.
pub fn raise() {
    let asks = thread::Builder::new().name("rtkit".into()).spawn(|| match async_io::block_on(ask()) {
        Ok(()) => tracing::info!("the main thread is before all ordinary ones"),
        Err(error) => ordinary(&error),
    });
    if let Err(error) = asks {
        ordinary(&error);
    }
}

fn ordinary(error: &dyn std::fmt::Display) {
    tracing::warn!(%error, "the main thread is an ordinary one, so a busy machine can make frames late");
}

async fn ask() -> Result<(), Box<dyn std::error::Error>> {
    let bus = Connection::system().await?;
    let rtkit = RealtimeKitProxy::new(&bus).await?;
    limit(rtkit.longest().await?.try_into()?)?;
    Ok(rtkit.make_thread_realtime(std::process::id().into(), PRIORITY).await?)
}

/// How long the thread may run without waiting for anything. The slowest frame there is takes a fifth of it. The kernel ends
/// the process at the hard limit, so the thread gives up at half of that.
fn limit(longest: libc::rlim_t) -> io::Result<()> {
    let done = |result: libc::c_int| if result == 0 { Ok(()) } else { Err(io::Error::last_os_error()) };
    let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: each call gets a pointer to a value that outlives it, and the handler is one that may run at any moment.
    unsafe {
        if libc::signal(libc::SIGXCPU, give_up as *const () as libc::sighandler_t) == libc::SIG_ERR {
            return Err(io::Error::last_os_error());
        }
        done(libc::getrlimit(libc::RLIMIT_RTTIME, &mut limit))?;
        limit.rlim_max = limit.rlim_max.min(longest);
        limit.rlim_cur = limit.rlim_max / 2;
        done(libc::setrlimit(libc::RLIMIT_RTTIME, &limit))
    }
}

/// Whether the first thread of the process is before the ordinary ones. It is not any more once the limit was reached.
pub fn is_raised() -> bool {
    // SAFETY: both only ask the kernel.
    unsafe { libc::sched_getscheduler(libc::getpid()) & !libc::SCHED_RESET_ON_FORK == libc::SCHED_RR }
}
