//! `xdg_activation_v1`: an app that asks for the front. It gets there when the user asked for it, which a token shows, and
//! otherwise it asks for attention.

use std::{collections::BTreeSet, time::Duration};

use dwerg_layout::{Change, Command, View, WindowId};
use smithay::{
    reexports::wayland_server::{DisplayHandle, Resource, backend::ClientId, protocol::wl_surface::WlSurface},
    utils::Serial,
    wayland::xdg_activation::{XdgActivationHandler, XdgActivationState, XdgActivationToken, XdgActivationTokenData},
};

use crate::{State, access::Kind, state::ClientState};

/// How long a token is good for.
const KEPT: Duration = Duration::from_secs(60);

/// How many tokens a client can have. An older one of its own goes for each one more.
const MOST: usize = 16;

pub(super) struct Activation {
    state: XdgActivationState,
    /// The windows that ask for attention.
    asking: BTreeSet<WindowId>,
}

impl Activation {
    pub fn new(display: &DisplayHandle) -> Self {
        Self { state: XdgActivationState::new::<State>(display), asking: BTreeSet::new() }
    }
}

/// What a token of a client that the user had just used knows: the last press there was.
struct Wish(Option<Serial>);

impl State {
    /// Whether a window asks for attention.
    pub(crate) fn asks(&self, window: WindowId) -> bool {
        self.protocols.activation.asking.contains(&window)
    }

    /// A window has the focus, or is gone, and asks for nothing any more. Says whether it did.
    pub(crate) fn stop_asking(&mut self, window: WindowId) -> bool {
        self.protocols.activation.asking.remove(&window)
    }

    /// Whether the user did something in a client last, and the serial it gives is of that.
    fn was_used(&self, client: &ClientId, serial: Option<Serial>) -> bool {
        let data = self.display.backend_handle().get_client_data(client.clone()).ok();
        // The shell can give any window the focus, so its word is enough.
        let kind = data.as_ref().and_then(|data| data.downcast_ref::<ClientState>()).map(|data| &data.kind);
        let used = self.pressed().filter(|pressed| pressed.client.as_ref() == Some(client));
        kind == Some(&Kind::Shell)
            || used.zip(serial).is_some_and(|(pressed, serial)| serial.is_no_older_than(&pressed.first))
    }

    /// Whether the one that asked for a token may still give the focus away: it has the keyboard, or the user has used
    /// nothing else since.
    fn may_give(&self, data: &XdgActivationTokenData) -> bool {
        let of = data.client_id.as_ref();
        let focus = self.keyboard_focus().and_then(|surface| surface.client()).map(|client| client.id());
        let pressed = self.pressed();
        let still = |wish: &Wish| {
            pressed.map(|pressed| pressed.last) == wish.0
                || pressed.is_some_and(|pressed| pressed.client.as_ref() == of)
        };
        focus.as_ref().is_some_and(|focus| Some(focus) == of) || data.user_data.get::<Wish>().is_some_and(still)
    }
}

impl XdgActivationHandler for State {
    fn activation_state(&mut self) -> &mut XdgActivationState {
        &mut self.protocols.activation.state
    }

    fn token_created(&mut self, _: XdgActivationToken, data: XdgActivationTokenData) -> bool {
        let serial = data.serial.as_ref().map(|(serial, _)| *serial);
        if data.client_id.as_ref().is_some_and(|client| self.was_used(client, serial)) {
            let last = self.pressed().map(|pressed| pressed.last);
            data.user_data.insert_if_missing_threadsafe(|| Wish(last));
        }
        let state = &mut self.protocols.activation.state;
        state.retain_tokens(|_, known| known.timestamp.elapsed() < KEPT);
        let own = state.tokens().filter(|(_, known)| known.client_id == data.client_id);
        let mut own: Vec<_> = own.map(|(token, known)| (known.timestamp, token.clone())).collect();
        own.sort_by_key(|(made, _)| *made);
        for (_, token) in own.iter().rev().skip(MOST - 1) {
            state.remove_token(token);
        }
        true
    }

    fn request_activation(&mut self, token: XdgActivationToken, data: XdgActivationTokenData, surface: WlSurface) {
        // One without a picture yet is not known to the layout, and gets the focus when it opens.
        let window = self.xdg.window(&surface).filter(|id| self.desktop.layout().window(*id).is_some());
        let Some(window) = window else { return };
        if self.may_give(&data) {
            self.protocols.activation.state.remove_token(&token);
            self.show(View::Desktop);
            self.apply(Command::ActivateWindow(window));
        } else if self.desktop.layout().focus() != Some(window) && self.protocols.activation.asking.insert(window) {
            self.tell_shell(&[Change::Window(window)]);
        }
    }
}
