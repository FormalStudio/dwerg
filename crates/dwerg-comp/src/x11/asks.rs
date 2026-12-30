//! What the desktop asks Xwayland, without waiting for the answer.
//!
//! x11rb can wait for a reply and cannot look whether it is there. So after each question the compositor changes a property of a
//! window of its own. Xwayland answers a client in order: once Smithay hands on the event of that change, the reply to the
//! question has been read from the same socket, and to take it waits for nothing. Smithay tells of properties of windows that
//! it knows, so this is one that takes more than input. It is never shown.
//!
//! Smithay tells the name of the property and no more. So the marks take turns with a few names, and the event of another
//! property, or of another mark than the next one, is none that anything waits for.
//!
//! An Xwayland that does not come to a mark is ended, and what waits is done then, in its order. That is the only way in which
//! something is given up: an answer that came after its question was given up could be taken for that to another.

use std::{collections::VecDeque, time::Duration};

use smithay::{
    reexports::x11rb::{
        connection::Connection as _,
        cookie::Cookie,
        errors::{ConnectionError, ReplyError, ReplyOrIdError},
        protocol::xproto::{Atom, AtomEnum, ConnectionExt as _, CreateWindowAux, EventMask, PropMode, WindowClass},
        rust_connection::RustConnection,
        wrapper::ConnectionExt as _,
        x11_utils::TryParse,
    },
    xwayland::xwm::WmWindowProperty,
};

use crate::State;

/// How many names the marks have.
const NAMES: u8 = 16;
/// Xwayland hangs when it has not come to the next mark after this many looks, this far apart. They are looks and no hour, so
/// that a desktop that stood still itself has read what came meanwhile.
const LOOKS: u32 = 10;
const LOOK: Duration = Duration::from_secs(1);
/// How much can wait at once. An app that opens thousands of windows at a time does not get there.
const MOST: usize = 16_384;

/// Is told whether Xwayland came to the mark, or has ended before that.
type Then = Box<dyn FnOnce(&mut State, bool)>;

struct Waiting {
    /// Counts all that ever waited.
    turn: u64,
    /// The name of its mark. None when that could not be sent.
    mark: Option<Atom>,
    then: Then,
}

/// What is to be done with the answers that are on their way, in the order in which they come.
pub(super) struct Asks {
    window: u32,
    names: Vec<Atom>,
    turns: u64,
    waiting: VecDeque<Waiting>,
    is_watched: bool,
}

impl Asks {
    /// It waits for the names.
    pub fn new(connection: &RustConnection, root: u32) -> Result<Self, ReplyOrIdError> {
        let name = |number: u8| connection.intern_atom(false, format!("_DWERG_ANSWERED_{number}").as_bytes());
        let names = (0..NAMES).map(name).collect::<Result<Vec<_>, _>>()?;
        let names = names.into_iter().map(|name| Ok(name.reply()?.atom)).collect::<Result<_, ReplyError>>()?;
        let window = connection.generate_id()?;
        let more = CreateWindowAux::new().override_redirect(1).event_mask(EventMask::PROPERTY_CHANGE);
        let kind = WindowClass::INPUT_OUTPUT;
        connection.create_window(0, window, root, 0, 0, 1, 1, 0, kind, 0, &more)?;
        Ok(Self { window, names, turns: 0, waiting: VecDeque::new(), is_watched: false })
    }

    pub fn is_its(&self, window: u32) -> bool {
        self.window == window
    }

    fn mark(&self, connection: &RustConnection) -> Result<Atom, ConnectionError> {
        let name = self.names[(self.turns % u64::from(NAMES)) as usize];
        connection.change_property32(PropMode::REPLACE, self.window, name, AtomEnum::CARDINAL, &[])?;
        connection.flush()?;
        Ok(name)
    }

    fn wait(&mut self, mark: Option<Atom>, then: Then) {
        self.waiting.push_back(Waiting { turn: self.turns, mark, then });
        self.turns += 1;
    }

    /// What waits for the mark with this name, if that is the next one.
    fn next(&mut self, name: Atom) -> Option<Then> {
        self.waiting.front()?.mark.filter(|of| *of == name)?;
        Some(self.waiting.pop_front()?.then)
    }

    /// What is still to be done when Xwayland has ended.
    pub fn take(&mut self) -> Vec<Then> {
        self.waiting.drain(..).map(|waiting| waiting.then).collect()
    }
}

impl State {
    /// Does something once Xwayland has done all that it was asked until now, or when it has ended before that.
    pub(crate) fn after_x11(&mut self, then: impl FnOnce(&mut Self) + 'static) {
        self.after_mark(move |state, _| then(state));
    }

    fn after_mark(&mut self, then: impl FnOnce(&mut Self, bool) + 'static) {
        let sent = self.in_x11(|state| {
            let manager = state.x11.manager()?;
            let is_full = manager.asks.waiting.len() >= MOST;
            Some(if is_full { None } else { manager.asks.mark(manager.wm.connection()).ok() })
        });
        let mark = sent.flatten().flatten();
        if mark.is_none() && self.x11.manager().is_some() {
            tracing::error!("Xwayland can be asked nothing more, so it is ended with all X11 apps");
            self.lose_x11();
        }
        // One that is lost is still there until the end of the turn. What waits is done after that, in its order.
        let Some(manager) = self.x11.server.as_mut().and_then(|server| server.manager.as_mut()) else {
            return then(self, false);
        };
        manager.asks.wait(mark, Box::new(then));
        self.watch_x11_answers();
    }

    /// Asks Xwayland for something. The answer is none when it has ended or knows nothing of that.
    pub(super) fn ask_x11<R: TryParse + 'static>(
        &mut self,
        ask: impl for<'a> FnOnce(&'a RustConnection, u32) -> Result<Cookie<'a, RustConnection, R>, ConnectionError>,
        then: impl FnOnce(&mut Self, Option<R>) + 'static,
    ) {
        let asked = self.in_x11(|state| {
            let manager = state.x11.manager()?;
            let cookie = ask(manager.wm.connection(), manager.root()).ok()?;
            let number = cookie.sequence_number();
            // It would throw the answer away.
            std::mem::forget(cookie);
            Some(number)
        });
        let asked = asked.flatten();
        self.after_mark(move |state, is_there| {
            // Without its mark nobody knows whether the answer is there.
            let answer = asked.filter(|_| is_there).and_then(|number| {
                let answer = state.in_x11(|state| {
                    let answer = Cookie::<_, R>::new(state.x11.manager()?.wm.connection(), number).reply();
                    answer.inspect_err(|error| tracing::debug!(%error, "X11 does not say")).ok()
                });
                answer.flatten()
            });
            then(state, answer);
        });
    }

    /// A property of the window with the marks has changed.
    pub(super) fn x11_answers(&mut self, property: &WmWindowProperty) {
        let WmWindowProperty::Other(name) = property else { return };
        let next = self.x11.manager().and_then(|manager| manager.asks.next(*name));
        if let Some(then) = next {
            then(self, true);
        }
        self.let_x11_clients_in();
    }

    /// Looks whether Xwayland comes to the marks, for as long as there are any.
    fn watch_x11_answers(&mut self) {
        let Some(server) = self.x11.server.as_mut() else { return };
        let number = server.number;
        let Some(asks) = server.manager.as_mut().map(|manager| &mut manager.asks) else { return };
        let Some(turn) = asks.waiting.front().map(|first| first.turn) else { return };
        if !std::mem::replace(&mut asks.is_watched, true) {
            self.look_at_x11_answers(number, turn, LOOKS);
        }
    }

    fn look_at_x11_answers(&mut self, server: u64, turn: u64, looks: u32) {
        self.in_real_time(LOOK, move |state| {
            if state.x11.server.as_ref().is_none_or(|now| now.number != server) {
                return;
            }
            let Some(manager) = state.x11.manager() else { return };
            match manager.asks.waiting.front().map(|first| first.turn) {
                None => manager.asks.is_watched = false,
                Some(now) if now != turn => state.look_at_x11_answers(server, now, LOOKS),
                Some(_) if looks > 1 => state.look_at_x11_answers(server, turn, looks - 1),
                Some(_) => {
                    tracing::error!("Xwayland gives no answers, so it is ended with all X11 apps");
                    state.lose_x11();
                }
            }
        });
    }

    /// Lets the first clients in when everything was told that they read as soon as they can connect.
    pub(super) fn let_x11_clients_in(&mut self) {
        let done = self.in_x11(|state| {
            let Some(manager) = state.x11.manager() else { return Ok(()) };
            if manager.is_open || !manager.asks.waiting.is_empty() {
                return Ok(());
            }
            manager.is_open = true;
            manager.wm.accept_clients()
        });
        if let Some(Err(error)) = done {
            tracing::error!(%error, "Xwayland takes no clients, so it is ended");
            self.lose_x11();
        }
    }
}
