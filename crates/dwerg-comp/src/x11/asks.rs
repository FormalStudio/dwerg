//! What the desktop asks Xwayland, without waiting for the answer.
//!
//! x11rb can wait for a reply and cannot look whether it is there. So after each question the compositor changes a property of a
//! window of its own. Xwayland answers a client in order: once Smithay hands on the event of that change, the reply to the
//! question has been read from the same socket, and to take it waits for nothing. Smithay tells of properties of windows that
//! it knows, so this is one that takes more than input. It is never shown.

use std::collections::VecDeque;

use smithay::reexports::x11rb::{
    connection::Connection as _,
    cookie::Cookie,
    errors::{ConnectionError, ReplyOrIdError},
    protocol::xproto::{Atom, AtomEnum, ConnectionExt as _, CreateWindowAux, EventMask, PropMode, WindowClass},
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
    x11_utils::TryParse,
};

use crate::State;

type Then = Box<dyn FnOnce(&mut State)>;

/// What is to be done with the answers that are on their way, in the order in which they come.
pub(super) struct Asks {
    window: u32,
    mark: Atom,
    waiting: VecDeque<Then>,
}

impl Asks {
    pub fn new(connection: &RustConnection, root: u32, mark: Atom) -> Result<Self, ReplyOrIdError> {
        let window = connection.generate_id()?;
        let more = CreateWindowAux::new().override_redirect(1).event_mask(EventMask::PROPERTY_CHANGE);
        let kind = WindowClass::INPUT_OUTPUT;
        connection.create_window(0, window, root, 0, 0, 1, 1, 0, kind, 0, &more)?;
        Ok(Self { window, mark, waiting: VecDeque::new() })
    }

    pub fn is_its(&self, window: u32) -> bool {
        self.window == window
    }

    fn mark(&self, connection: &RustConnection) -> Result<(), ConnectionError> {
        connection.change_property32(PropMode::REPLACE, self.window, self.mark, AtomEnum::CARDINAL, &[])?;
        connection.flush()
    }

    /// What is still to be done when Xwayland has ended.
    pub fn take(&mut self) -> VecDeque<Then> {
        std::mem::take(&mut self.waiting)
    }
}

impl State {
    /// Does something once Xwayland has done all that it was asked until now, or when it has ended before that.
    pub(crate) fn after_x11(&mut self, then: impl FnOnce(&mut Self) + 'static) {
        let sent = self.in_x11(|state| {
            let manager = state.x11.manager()?;
            manager.asks.mark(manager.wm.connection()).ok()
        });
        match self.x11.manager().filter(|_| sent.flatten().is_some()) {
            Some(manager) => manager.asks.waiting.push_back(Box::new(then)),
            None => then(self),
        }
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
        let Some(number) = asked.flatten() else { return then(self, None) };
        self.after_x11(move |state| {
            let answer = state.in_x11(|state| {
                let answer = Cookie::<_, R>::new(state.x11.manager()?.wm.connection(), number).reply();
                answer.inspect_err(|error| tracing::debug!(%error, "X11 does not say")).ok()
            });
            then(state, answer.flatten());
        });
    }

    /// Xwayland has come to the next mark.
    pub(super) fn x11_answers(&mut self) {
        let then = self.x11.manager().and_then(|manager| manager.asks.waiting.pop_front());
        if let Some(then) = then {
            then(self);
        }
        self.let_x11_clients_in();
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
