//! Ending when asked to, so that the displays go back to who had them before, and saying what they did.

use std::{
    io,
    os::fd::{AsRawFd, OwnedFd},
    sync::atomic::{AtomicI32, Ordering},
};

use dwerg_comp::State;
use rustix::event::{EventfdFlags, eventfd};
use smithay::reexports::calloop::{Interest, LoopHandle, Mode, PostAction, generic::Generic};

/// What wakes the event loop to end it, and to write the report. A signal handler can only do so much, and writing to a
/// descriptor is among it.
static END: AtomicI32 = AtomicI32::new(-1);
static TELL: AtomicI32 = AtomicI32::new(-1);

extern "C" fn wake(signal: libc::c_int) {
    let one = 1u64.to_ne_bytes();
    let to = if signal == libc::SIGUSR1 { &TELL } else { &END };
    // SAFETY: `write` may be called in a signal handler, and the descriptor stays open for as long as the process lives.
    unsafe { libc::write(to.load(Ordering::Relaxed), one.as_ptr().cast(), one.len()) };
}

/// Ends the event loop on SIGTERM and SIGINT, and calls this on SIGUSR1.
pub fn listen(handle: &LoopHandle<'static, State>, tell: fn(&mut State)) -> io::Result<()> {
    on(handle, &[libc::SIGTERM, libc::SIGINT], &END, |state| state.stop())?;
    on(handle, &[libc::SIGUSR1], &TELL, tell)
}

fn on(
    handle: &LoopHandle<'static, State>,
    signals: &[libc::c_int],
    to: &'static AtomicI32,
    act: fn(&mut State),
) -> io::Result<()> {
    let ours = eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK)?;
    let theirs: OwnedFd = ours.try_clone()?;
    to.store(theirs.as_raw_fd(), Ordering::Relaxed);
    std::mem::forget(theirs);
    handle
        .insert_source(Generic::new(ours, Interest::READ, Mode::Level), move |_, ours, state| {
            let _ = rustix::io::read(&*ours, &mut [0; 8]);
            act(state);
            Ok(PostAction::Continue)
        })
        .map_err(|error| io::Error::other(error.to_string()))?;
    for &signal in signals {
        // SAFETY: the handler calls nothing but `write`. `exec` puts the default back, so no child has it.
        let old = unsafe { libc::signal(signal, wake as *const () as libc::sighandler_t) };
        if old == libc::SIG_ERR {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}
