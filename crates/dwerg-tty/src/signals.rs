//! Ending when asked to, so that the displays go back to who had them before.

use std::{
    io,
    os::fd::{AsRawFd, OwnedFd},
    sync::atomic::{AtomicI32, Ordering},
};

use dwerg_comp::State;
use rustix::event::{EventfdFlags, eventfd};
use smithay::reexports::calloop::{Interest, LoopHandle, Mode, PostAction, generic::Generic};

/// What wakes the event loop. A signal handler can only do so much, and writing to a descriptor is among it.
static WAKE: AtomicI32 = AtomicI32::new(-1);

extern "C" fn wake(_: libc::c_int) {
    let one = 1u64.to_ne_bytes();
    // SAFETY: `write` may be called in a signal handler, and the descriptor stays open for as long as the process lives.
    unsafe { libc::write(WAKE.load(Ordering::Relaxed), one.as_ptr().cast(), one.len()) };
}

/// Ends the event loop on SIGTERM and SIGINT.
pub fn stop_on(handle: &LoopHandle<'static, State>) -> io::Result<()> {
    let ours = eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK)?;
    let theirs: OwnedFd = ours.try_clone()?;
    WAKE.store(theirs.as_raw_fd(), Ordering::Relaxed);
    std::mem::forget(theirs);
    handle
        .insert_source(Generic::new(ours, Interest::READ, Mode::Level), |_, _, state| {
            state.stop();
            Ok(PostAction::Remove)
        })
        .map_err(|error| io::Error::other(error.to_string()))?;
    for signal in [libc::SIGTERM, libc::SIGINT] {
        // SAFETY: the handler calls nothing but `write`. `exec` puts the default back, so no child has it.
        let old = unsafe { libc::signal(signal, wake as *const () as libc::sighandler_t) };
        if old == libc::SIG_ERR {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}
