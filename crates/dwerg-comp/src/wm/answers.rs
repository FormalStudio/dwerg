//! Whether apps still answer. One is asked when the user does something with a window of its own, and never otherwise, so an
//! app that nobody uses is not woken.

use std::{collections::BTreeSet, io, os::fd::OwnedFd, time::Duration};

use dwerg_layout::{Change, WindowId};
use rustix::process::{Signal, pidfd_send_signal};
use smithay::{
    reexports::wayland_server::{
        Resource,
        backend::{ClientId, DisconnectReason},
    },
    utils::SERIAL_COUNTER,
    wayland::shell::{PingError, xdg::ShellClient},
};

use crate::{State, TimerId, access::is_own, state::ClientState};

/// How long an app has to answer.
const ANSWERS: Duration = Duration::from_secs(5);
/// How long one that has answered is left alone.
const RESTS: Duration = Duration::from_secs(1);

/// Who is asked: a client of Wayland, or a window of X11, where each has to answer for itself.
#[derive(Clone, PartialEq, Eq)]
enum App {
    Wayland(ClientId),
    X11(u32),
}

/// An app that was asked.
pub(super) struct Asked {
    app: App,
    /// What a client of Wayland is asked through.
    shell: Option<ShellClient>,
    /// Those of its windows that the user did something with since. While it is left alone, those since its answer.
    windows: BTreeSet<WindowId>,
    since: Since,
}

enum Since {
    Waits(TimerId),
    /// Until then it is left alone.
    Answered(TimerId),
    Hangs,
}

/// Ends a process at once, but not the compositor's own.
fn kill(process: &OwnedFd) -> io::Result<()> {
    if is_own(process) {
        return Err(io::Error::other("it is the compositor"));
    }
    Ok(pidfd_send_signal(process, Signal::KILL)?)
}

fn end_process(process: Option<&OwnedFd>) {
    match process.map(kill) {
        Some(Ok(())) => {}
        Some(Err(error)) => tracing::warn!(%error, "an app that hangs could not be killed"),
        None => tracing::warn!("nobody knows the process of an app that hangs"),
    }
}

impl State {
    /// The user did something with a window.
    pub(crate) fn app_was_used(&mut self, window: WindowId) {
        self.expect_answer(window, false);
    }

    /// It was given something, and has to take it.
    pub(crate) fn app_owes_answer(&mut self, window: WindowId) {
        self.expect_answer(window, true);
    }

    /// Asks the app of a window, or does so when it was left alone long enough.
    fn expect_answer(&mut self, window: WindowId, at_once: bool) {
        let shell = self.xdg.client(window);
        let client = self.xdg.surface(window).and_then(Resource::client).filter(|_| shell.is_some());
        let wayland = client.map(|client| App::Wayland(client.id()));
        let Some(app) = self.xdg.x11_window(window).map(App::X11).or(wayland) else { return };
        let Some(at) = self.asked(&app) else { return self.ask_app(app, shell, BTreeSet::from([window])) };
        let asked = &mut self.wm.asked_for_life[at];
        let is_new = asked.windows.insert(window);
        match asked.since {
            Since::Hangs if is_new => self.tell_shell(&[Change::Window(window)]),
            Since::Answered(_) if at_once => self.ask_again(at),
            _ => {}
        }
    }

    fn asked(&self, app: &App) -> Option<usize> {
        self.wm.asked_for_life.iter().position(|asked| asked.app == *app)
    }

    fn ask_app(&mut self, app: App, shell: Option<ShellClient>, windows: BTreeSet<WindowId>) {
        let is_asked = match app {
            // It can still owe the answer to a question about a window that is gone.
            App::Wayland(_) => shell.as_ref().is_some_and(|shell| {
                matches!(shell.send_ping(SERIAL_COUNTER.next_serial()), Ok(()) | Err(PingError::PingAlreadyPending(_)))
            }),
            App::X11(window) => self.ask_x11_window(window),
        };
        if is_asked {
            let since = Since::Waits(self.give_up_later(app.clone()));
            self.wm.asked_for_life.push(Asked { app, shell, windows, since });
        }
    }

    /// An app that has answered is asked about what was used since, if anything was.
    fn ask_again(&mut self, at: usize) {
        let Asked { app, shell, windows, since } = self.wm.asked_for_life.swap_remove(at);
        if let Since::Answered(timer) = since {
            self.cancel(timer);
        }
        if !windows.is_empty() {
            self.ask_app(app, shell, windows);
        }
    }

    fn give_up_later(&mut self, app: App) -> TimerId {
        self.after(ANSWERS, move |state| {
            if let Some(at) = state.asked(&app) {
                let asked = &mut state.wm.asked_for_life[at];
                asked.since = Since::Hangs;
                let windows = asked.windows.clone();
                state.tell_hanging(windows);
            }
        })
    }

    /// They hang, or do not any more.
    fn tell_hanging(&mut self, windows: BTreeSet<WindowId>) {
        self.tell_shell(&windows.into_iter().map(Change::Window).collect::<Vec<_>>());
    }

    pub(crate) fn app_answers(&mut self, shell: &ShellClient) {
        let is_it = |asked: &Asked| asked.shell.as_ref() == Some(shell);
        if let Some(at) = self.wm.asked_for_life.iter().position(is_it) {
            self.has_answered(at);
        }
    }

    pub(crate) fn x11_window_answers(&mut self, window: u32) {
        if let Some(at) = self.asked(&App::X11(window)) {
            self.has_answered(at);
        }
    }

    fn has_answered(&mut self, at: usize) {
        let of = self.wm.asked_for_life[at].app.clone();
        let rests = self.after(RESTS, move |state| {
            if let Some(at) = state.asked(&of) {
                state.ask_again(at);
            }
        });
        let asked = &mut self.wm.asked_for_life[at];
        let windows = std::mem::take(&mut asked.windows);
        match std::mem::replace(&mut asked.since, Since::Answered(rests)) {
            Since::Waits(timer) | Since::Answered(timer) => self.cancel(timer),
            Since::Hangs => self.tell_hanging(windows),
        }
    }

    /// Whether a window's app has stopped to answer.
    pub(crate) fn hangs(&self, window: WindowId) -> bool {
        self.wm
            .asked_for_life
            .iter()
            .any(|asked| asked.windows.contains(&window) && matches!(asked.since, Since::Hangs))
    }

    /// The user gives the app more time.
    pub(crate) fn wait_for_window(&mut self, window: WindowId) {
        let hangs = |asked: &Asked| asked.windows.contains(&window) && matches!(asked.since, Since::Hangs);
        let Some(at) = self.wm.asked_for_life.iter().position(hangs) else { return };
        // It still has the question before it.
        let timer = self.give_up_later(self.wm.asked_for_life[at].app.clone());
        let asked = &mut self.wm.asked_for_life[at];
        asked.since = Since::Waits(timer);
        let windows = asked.windows.clone();
        self.tell_hanging(windows);
    }

    /// The user has given up on the app of a window.
    pub(crate) fn end_window(&mut self, window: WindowId) {
        if !self.hangs(window) {
            return;
        }
        if let Some(window) = self.xdg.x11_window(window) {
            // Its connection is Xwayland's affair, which is that of every other X11 app too. It goes first: once the process has
            // ended, another app can get the window's number.
            let process = self.end_x11_client(window);
            return end_process(process.as_ref());
        }
        let Some(client) = self.xdg.surface(window).and_then(Resource::client) else { return };
        end_process(client.get_data::<ClientState>().and_then(|data| data.process.as_ref()));
        // One that waits for a disk ends when that lets it, and its windows go now. Not in the middle of a request, which can
        // be one of its own.
        let id = client.id();
        self.handle.insert_idle(move |state| {
            state.display.backend_handle().kill_client(id, DisconnectReason::ConnectionClosed);
        });
    }

    /// Asks a window to close.
    pub(crate) fn close_window(&mut self, window: WindowId) {
        self.xdg.close(window);
        self.close_x11_window(window);
        self.expect_answer(window, true);
    }

    /// A window is gone.
    pub(crate) fn forget_asked(&mut self, window: WindowId) {
        let Some(at) = self.wm.asked_for_life.iter().position(|asked| asked.windows.contains(&window)) else { return };
        let asked = &mut self.wm.asked_for_life[at];
        asked.windows.remove(&window);
        if asked.windows.is_empty()
            && let Since::Waits(_) | Since::Hangs = asked.since
            && let Since::Waits(timer) = self.wm.asked_for_life.swap_remove(at).since
        {
            self.cancel(timer);
        }
    }
}

#[cfg(test)]
mod tests {
    use rustix::process::{PidfdFlags, getpid, pidfd_open};

    use super::*;

    #[test]
    fn the_compositor_does_not_end_itself() {
        let own = pidfd_open(getpid(), PidfdFlags::empty()).unwrap();
        assert!(kill(&own).is_err());
    }
}
