//! Whether apps still answer. One is asked when the user does something with a window of its own, and never otherwise, so an
//! app that nobody uses is not woken.

use std::time::Duration;

use dwerg_layout::{Change, WindowId};
use rustix::process::{Signal, pidfd_send_signal};
use smithay::{
    reexports::wayland_server::{
        Resource,
        backend::{ClientId, DisconnectReason},
    },
    utils::SERIAL_COUNTER,
    wayland::shell::xdg::ShellClient,
};

use crate::{State, TimerId, state::ClientState};

/// How long an app has to answer.
const ANSWERS: Duration = Duration::from_secs(5);
/// How long one that has answered is left alone.
const RESTS: Duration = Duration::from_secs(1);

/// An app that was asked, and the window it was about.
pub(super) struct Asked {
    client: ClientId,
    app: ShellClient,
    window: WindowId,
    since: Since,
}

enum Since {
    Waits(TimerId),
    Answered(TimerId),
    Hangs,
}

impl State {
    /// The user did something with a window.
    pub(crate) fn app_was_used(&mut self, window: WindowId) {
        let client = self.xdg.surface(window).and_then(Resource::client).map(|client| client.id());
        let Some((app, client)) = self.xdg.client(window).zip(client) else { return };
        if self.wm.asked_for_life.iter().any(|asked| asked.client == client) {
            return;
        }
        if app.send_ping(SERIAL_COUNTER.next_serial()).is_ok() {
            let since = Since::Waits(self.give_up_later(client.clone()));
            self.wm.asked_for_life.push(Asked { client, app, window, since });
        }
    }

    fn give_up_later(&mut self, client: ClientId) -> TimerId {
        self.after(ANSWERS, move |state| {
            if let Some(asked) = state.wm.asked_for_life.iter_mut().find(|asked| asked.client == client) {
                asked.since = Since::Hangs;
                let window = asked.window;
                state.tell_shell(&[Change::Window(window)]);
            }
        })
    }

    pub(crate) fn app_answers(&mut self, app: &ShellClient) {
        let Some(at) = self.wm.asked_for_life.iter().position(|asked| asked.app == *app) else { return };
        let of = self.wm.asked_for_life[at].client.clone();
        let rests = self.after(RESTS, move |state| state.wm.asked_for_life.retain(|asked| asked.client != of));
        let asked = &mut self.wm.asked_for_life[at];
        let window = asked.window;
        match std::mem::replace(&mut asked.since, Since::Answered(rests)) {
            Since::Waits(timer) | Since::Answered(timer) => self.cancel(timer),
            Since::Hangs => self.tell_shell(&[Change::Window(window)]),
        }
    }

    /// Whether a window's app has stopped to answer.
    pub(crate) fn hangs(&self, window: WindowId) -> bool {
        self.wm.asked_for_life.iter().any(|asked| asked.window == window && matches!(asked.since, Since::Hangs))
    }

    /// The user gives the app more time.
    pub(crate) fn wait_for_window(&mut self, window: WindowId) {
        let hangs = |asked: &Asked| asked.window == window && matches!(asked.since, Since::Hangs);
        let Some(at) = self.wm.asked_for_life.iter().position(hangs) else { return };
        // It still has the question before it.
        let timer = self.give_up_later(self.wm.asked_for_life[at].client.clone());
        self.wm.asked_for_life[at].since = Since::Waits(timer);
        self.tell_shell(&[Change::Window(window)]);
    }

    /// The user has given up on the app of a window.
    pub(crate) fn end_window(&mut self, window: WindowId) {
        let client = self.xdg.surface(window).and_then(Resource::client);
        let Some(client) = client.filter(|_| self.hangs(window)) else { return };
        let process = client.get_data::<ClientState>().and_then(|data| data.process.as_ref());
        match process.map(|process| pidfd_send_signal(process, Signal::KILL)) {
            Some(Ok(())) => {}
            Some(Err(error)) => tracing::warn!(%error, "an app that hangs could not be killed"),
            None => tracing::warn!("nobody knows the process of an app that hangs"),
        }
        // One that waits for a disk ends when that lets it, and its windows go now.
        self.display.backend_handle().kill_client(client.id(), DisconnectReason::ConnectionClosed);
    }

    /// Asks a window to close.
    pub(crate) fn close_window(&mut self, window: WindowId) {
        self.xdg.close(window);
        self.app_was_used(window);
    }

    /// A window is gone.
    pub(crate) fn forget_asked(&mut self, window: WindowId) {
        while let Some(at) = self.wm.asked_for_life.iter().position(|asked| asked.window == window) {
            match self.wm.asked_for_life.swap_remove(at).since {
                Since::Waits(timer) | Since::Answered(timer) => self.cancel(timer),
                Since::Hangs => {}
            }
        }
    }
}
