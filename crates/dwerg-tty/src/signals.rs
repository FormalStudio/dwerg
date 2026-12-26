//! Ending when asked to, so that the displays go back to who had them before, and saying what they did.

use std::{
    io,
    os::fd::{AsRawFd, OwnedFd},
    sync::atomic::{AtomicBool, AtomicI32, Ordering},
};

use dwerg_comp::State;
use rustix::event::{EventfdFlags, eventfd};
use smithay::reexports::calloop::{Interest, LoopHandle, Mode, PostAction, generic::Generic};

/// What wakes the event loop to end it, and to write the report. A signal handler can only do so much, and writing to a
/// descriptor is among it.
static INTERRUPT: AtomicI32 = AtomicI32::new(-1);
static END: AtomicI32 = AtomicI32::new(-1);
static TELL: AtomicI32 = AtomicI32::new(-1);

/// Whether the report was asked for, which it can be before there is an event loop.
static ASKED: AtomicBool = AtomicBool::new(false);

extern "C" fn wake(signal: libc::c_int) {
    if signal == REPORT {
        ASKED.store(true, Ordering::SeqCst);
        write(&TELL);
    } else if signal == libc::SIGINT {
        write(&INTERRUPT);
    } else {
        write(&END);
    }
}

fn write(to: &AtomicI32) {
    let one = 1u64.to_ne_bytes();
    // SAFETY: `write` may be called in a signal handler, and the descriptor stays open for as long as the process lives.
    // Before there is one this does nothing.
    unsafe { libc::write(to.load(Ordering::SeqCst), one.as_ptr().cast(), one.len()) };
}

/// Has the compositor write its report.
const REPORT: libc::c_int = libc::SIGUSR1;

/// Keeps the signal for the report until [`listen`], as it would end the process before that. For the first line of a
/// program.
pub fn hold() -> io::Result<()> {
    handle_with_wake(REPORT)
}

/// Leaves the session on SIGTERM, stops on SIGINT.
pub fn listen_for_exit(handle: &LoopHandle<'static, State>) -> io::Result<()> {
    on(handle, &[libc::SIGTERM], &END, State::terminate)?;
    on(handle, &[libc::SIGINT], &INTERRUPT, |state| state.stop())
}

/// Answers SIGUSR1 even from before the event loop.
pub fn listen(handle: &LoopHandle<'static, State>, tell: fn(&mut State)) -> io::Result<()> {
    listen_for_exit(handle)?;
    on(handle, &[REPORT], &TELL, tell)?;
    if ASKED.load(Ordering::SeqCst) {
        write(&TELL);
    }
    Ok(())
}

fn handle_with_wake(signal: libc::c_int) -> io::Result<()> {
    // SAFETY: the handler calls nothing but `write`. `exec` puts the default back, so no child has it.
    let old = unsafe { libc::signal(signal, wake as *const () as libc::sighandler_t) };
    if old == libc::SIG_ERR { Err(io::Error::last_os_error()) } else { Ok(()) }
}

fn on(
    handle: &LoopHandle<'static, State>,
    signals: &[libc::c_int],
    to: &'static AtomicI32,
    act: fn(&mut State),
) -> io::Result<()> {
    let ours = eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK)?;
    let theirs: OwnedFd = ours.try_clone()?;
    to.store(theirs.as_raw_fd(), Ordering::SeqCst);
    std::mem::forget(theirs);
    handle
        .insert_source(Generic::new(ours, Interest::READ, Mode::Level), move |_, ours, state| {
            let _ = rustix::io::read(&*ours, &mut [0; 8]);
            act(state);
            Ok(PostAction::Continue)
        })
        .map_err(|error| io::Error::other(error.to_string()))?;
    signals.iter().try_for_each(|signal| handle_with_wake(*signal))
}
