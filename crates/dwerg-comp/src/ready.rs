//! Telling systemd that the desktop is there, with which the session's other programs start and the login screen goes.

use std::{
    ffi::OsString,
    io,
    os::{
        linux::net::SocketAddrExt,
        unix::{ffi::OsStrExt, net::SocketAddr, net::UnixDatagram},
    },
    time::Duration,
};

use dwerg_layout::View;
use dwerg_protocol::server::dwerg_shell_v1::Role;

use crate::{State, TimerId};

/// When a display should have been found, if there is one.
const FOUND: Duration = Duration::from_secs(5);
/// Ten years in microseconds: without a display the session waits for one, and nothing is wrong.
const WAIT: &[u8] = b"EXTEND_TIMEOUT_USEC=315360000000000";

/// Where the word goes until it is said.
#[derive(Debug, Default)]
pub(crate) struct Ready {
    to: Option<OsString>,
    /// This process is the main one of a unit.
    is_session: bool,
    login: bool,
    waits: Option<TimerId>,
}

impl Ready {
    /// Of the unit this process is the main one of, if it is one.
    pub fn of_this_unit() -> Self {
        let to = std::env::var_os("NOTIFY_SOCKET");
        Self { is_session: to.is_some(), login: to.is_some(), to, waits: None }
    }

    /// Whether this is the user's desktop, and not one in a window of it or in a test.
    pub fn is_session(&self) -> bool {
        self.is_session
    }

    pub(crate) fn at_login(&self) -> bool {
        self.login
    }

    fn say(&self, word: &[u8]) {
        if let Some(Err(error)) = self.to.as_ref().map(|to| say(to, word)) {
            tracing::warn!(%error, "systemd was not told how far the desktop is");
        }
    }
}

fn say(to: &OsString, word: &[u8]) -> io::Result<()> {
    let address = match to.as_bytes() {
        [b'@', name @ ..] => SocketAddr::from_abstract_name(name)?,
        _ => SocketAddr::from_pathname(to)?,
    };
    UnixDatagram::unbound()?.send_to_addr(word, &address).map(drop)
}

impl State {
    /// Has systemd wait as well when there is no display.
    pub(crate) fn be_ready_soon(&mut self) {
        if self.ready.to.is_none() {
            return;
        }
        self.after(FOUND, |state| {
            if state.outputs.ids().is_empty() {
                state.ready.say(WAIT);
            }
        });
    }

    /// Says it once, at the first frame that was seen.
    pub(crate) fn is_ready(&mut self) {
        if self.ready.to.is_none() {
            return;
        }
        self.ready.say(b"READY=1");
        self.ready.to = None;
        if self.ready.login {
            self.ready.waits = Some(self.after(Duration::from_secs(1), Self::begin_session));
            self.look_for_desktop();
        }
    }

    /// The bar can have committed before the first presentation, or the desktop can still be waiting for it.
    pub(crate) fn look_for_desktop(&mut self) {
        if self.ready.waits.is_none() {
            return;
        }
        let ready = |id| {
            self.is_off(id)
                || !self.outputs.is_new(id)
                    && self.has_wallpaper(id)
                    && (!self.bar_belongs(id) || self.shell_has(Role::Panel, id))
        };
        if self.outputs.with_coming().into_iter().all(ready) {
            self.begin_session();
        }
    }

    pub(crate) fn stop_waiting_for_login(&mut self) {
        self.ready.login = false;
        if let Some(timer) = self.ready.waits.take() {
            self.cancel(timer);
        }
    }

    fn begin_session(&mut self) {
        if !self.ready.login {
            return;
        }
        for output in self.outputs.ids() {
            if self.bar_belongs(output) && !self.shell_has(Role::Panel, output) {
                self.panel_comes_late(output);
            }
        }
        self.enter_session();
        self.stop_waiting_for_login();
        if self.settings.overview.at_login {
            self.show(View::Windows);
        }
    }
}
