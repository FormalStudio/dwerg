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

use dwerg_anim::Time;
use dwerg_layout::{OutputId, View};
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
    waits: Option<Waiting>,
}

#[derive(Debug)]
struct Waiting {
    since: Time,
    timer: TimerId,
    display: bool,
    wallpaper: bool,
    panel: bool,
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
            let since = self.now();
            let timer = self.after(Duration::from_secs(1), |state| state.begin_session(true));
            self.ready.waits = Some(Waiting { since, timer, display: false, wallpaper: false, panel: false });
            self.look_for_desktop();
        }
    }

    /// The bar can have committed before the first presentation, or the desktop can still be waiting for it.
    pub(crate) fn look_for_desktop(&mut self) {
        let Some(mut wait) = self.ready.waits.take() else { return };
        let mut ready = true;
        for output in self.outputs.with_coming() {
            if self.is_off(output) {
                continue;
            }
            let display = self.outputs.is_new(output);
            let wallpaper = !self.has_wallpaper(output);
            let panel = self.wants_panel(output);
            wait.display |= display;
            wait.wallpaper |= wallpaper;
            wait.panel |= panel;
            ready &= !display && !wallpaper && !panel;
        }
        self.ready.waits = Some(wait);
        if ready {
            self.begin_session(false);
        }
    }

    fn wants_panel(&self, output: OutputId) -> bool {
        self.bar_belongs(output) && self.bar_is_there(output) && !self.shell_has(Role::Panel, output)
    }

    pub(crate) fn stop_waiting_for_login(&mut self) {
        self.ready.login = false;
        if let Some(wait) = self.ready.waits.take() {
            self.cancel(wait.timer);
        }
    }

    fn begin_session(&mut self, timed_out: bool) {
        let Some(wait) = &self.ready.waits else { return };
        tracing::info!(
            waited_ms = (self.now() - wait.since).as_millis(),
            display = wait.display,
            wallpaper = wait.wallpaper,
            panel = wait.panel,
            timed_out,
            "what the desktop waited for at login"
        );
        for output in self.outputs.ids() {
            if self.wants_panel(output) {
                self.panel_comes_late(output);
            }
        }
        // The initial pointer is at (0,0), directly inside the default hot corner.
        if self.pointer() == dwerg_layout::Point::default()
            && let Some(rect) = self.desktop.layout().primary_output().and_then(|id| self.outputs.rect(id))
        {
            self.set_pointer(rect.center());
            self.place_cursor();
        }
        self.enter_session();
        self.clock_goes();
        self.stop_waiting_for_login();
        self.show(if self.settings.overview.at_login { View::Windows } else { View::Desktop });
    }
}
