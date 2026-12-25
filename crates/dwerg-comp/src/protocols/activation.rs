//! `xdg_activation_v1`: an app that asks for the front. It gets there when the user asked for it, which a token shows, and
//! otherwise it asks for attention.

use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

use dwerg_anim::Time;
use dwerg_layout::{Change, Command, View, WindowId};
use smithay::{
    reexports::wayland_server::{Client, DisplayHandle, Resource, backend::ClientId, protocol::wl_surface::WlSurface},
    utils::Serial,
    wayland::xdg_activation::{XdgActivationHandler, XdgActivationState, XdgActivationToken, XdgActivationTokenData},
};

use crate::{State, access::Kind, process, state::ClientState};

/// How long a token is good for.
const KEPT: Duration = Duration::from_secs(60);

/// How many tokens a client can have. An older one of its own goes for each one more.
const MOST: usize = 16;

pub(super) struct Activation {
    state: XdgActivationState,
    /// The windows that ask for attention.
    asking: BTreeSet<WindowId>,
    /// Windows without a picture yet that were given a token.
    opening: BTreeMap<WindowId, XdgActivationTokenData>,
}

impl Activation {
    pub fn new(display: &DisplayHandle) -> Self {
        Self { state: XdgActivationState::new::<State>(display), asking: BTreeSet::new(), opening: BTreeMap::new() }
    }
}

/// What is known of a token.
struct Wish {
    made: Time,
    /// The last press there was, when the user had just used the client that asked.
    after: Option<Option<Serial>>,
}

impl State {
    /// Whether a window asks for attention.
    pub(crate) fn asks(&self, window: WindowId) -> bool {
        self.protocols.activation.asking.contains(&window)
    }

    /// A window has the focus, or is gone, and asks for nothing any more. Says whether it did.
    pub(crate) fn stop_asking(&mut self, window: WindowId) -> bool {
        self.protocols.activation.opening.remove(&window);
        self.protocols.activation.asking.remove(&window)
    }

    /// Whether a window that opens gets the focus: a token shows that the user asked for it, or it is of the app in use, or of
    /// a program that was started from there by the last press, like one that is typed into a terminal. One that ran before
    /// that press waits for no word of the user. One that takes the focus from nobody gets it as well.
    pub(crate) fn may_open_in_front(&mut self, window: WindowId) -> bool {
        let token = self.protocols.activation.opening.remove(&window);
        if token.is_some_and(|token| self.may_give(&token)) {
            return true;
        }
        let client = self.xdg.surface(window).and_then(Resource::client);
        let focus = self.keyboard_focus().and_then(|surface| surface.client());
        let (Some(client), Some(focus)) = (client, focus) else { return true };
        let last = self.pressed();
        if client == focus || last.is_some_and(|last| last.client == Some(client.id())) {
            return true;
        }
        let process = |of: &Client| of.get_credentials(&self.display).ok().map(|peer| peer.pid);
        let by = last.map_or(Duration::ZERO, |last| last.at);
        let started = |(new, from)| process::started_since(new, by) && process::descends(new, from);
        process(&client).zip(process(&focus)).is_some_and(started)
    }

    /// A window opened behind what is used, and says that it is there.
    pub(crate) fn ask_for_attention(&mut self, window: WindowId) {
        if self.desktop.layout().focus() != Some(window) && self.protocols.activation.asking.insert(window) {
            self.tell_shell(&[Change::Window(window)]);
        }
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

    /// A token for a program that a key starts, good until the user does something else.
    pub(crate) fn token_of_a_key(&mut self) -> String {
        let data = XdgActivationTokenData::default();
        let wish = Wish { made: self.now(), after: Some(self.pressed().map(|pressed| pressed.last)) };
        data.user_data.insert_if_missing_threadsafe(|| wish);
        let (token, _) = self.protocols.activation.state.create_external_token(data);
        token.as_str().to_owned()
    }

    /// Whether the one that asked for a token may still give the focus away: it has the keyboard, or the user has used
    /// nothing else since.
    fn may_give(&self, data: &XdgActivationTokenData) -> bool {
        let Some(wish) = data.user_data.get::<Wish>().filter(|wish| self.now() < wish.made + KEPT) else {
            return false;
        };
        let of = data.client_id.as_ref();
        let focus = self.keyboard_focus().and_then(|surface| surface.client()).map(|client| client.id());
        let pressed = self.pressed();
        let still = |after: Option<Serial>| {
            pressed.map(|pressed| pressed.last) == after || pressed.is_some_and(|pressed| pressed.client.as_ref() == of)
        };
        focus.as_ref().is_some_and(|focus| Some(focus) == of) || wish.after.is_some_and(still)
    }
}

impl XdgActivationHandler for State {
    fn activation_state(&mut self) -> &mut XdgActivationState {
        &mut self.protocols.activation.state
    }

    fn token_created(&mut self, _: XdgActivationToken, data: XdgActivationTokenData) -> bool {
        let serial = data.serial.as_ref().map(|(serial, _)| *serial);
        let used = data.client_id.as_ref().is_some_and(|client| self.was_used(client, serial));
        let (made, after) = (self.now(), used.then(|| self.pressed().map(|pressed| pressed.last)));
        data.user_data.insert_if_missing_threadsafe(|| Wish { made, after });
        let state = &mut self.protocols.activation.state;
        state.retain_tokens(|_, known| known.user_data.get::<Wish>().is_none_or(|wish| made < wish.made + KEPT));
        let own = state.tokens().filter(|(_, known)| known.client_id == data.client_id);
        let mut own: Vec<_> = own.map(|(token, known)| (known.timestamp, token.clone())).collect();
        own.sort_by_key(|(made, _)| *made);
        for (_, token) in own.iter().rev().skip(MOST - 1) {
            state.remove_token(token);
        }
        true
    }

    fn request_activation(&mut self, token: XdgActivationToken, data: XdgActivationTokenData, surface: WlSurface) {
        let Some(window) = self.xdg.window(&surface) else { return };
        if self.desktop.layout().window(window).is_none() {
            self.protocols.activation.state.remove_token(&token);
            self.protocols.activation.opening.insert(window, data);
        } else if self.may_give(&data) {
            self.protocols.activation.state.remove_token(&token);
            self.show(View::Desktop);
            self.apply(Command::ActivateWindow(window));
        } else {
            self.ask_for_attention(window);
        }
    }
}
