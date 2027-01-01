//! `xdg_activation_v1`: an app that asks for the front. It gets there when the user asked for it, which a token shows, and
//! otherwise it asks for attention.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::atomic::Ordering::Relaxed,
};

use dwerg_anim::Time;
use dwerg_layout::{Change, Command, OutputId, View, WindowId};
use smithay::{
    reexports::wayland_server::{DisplayHandle, Resource, backend::ClientId, protocol::wl_surface::WlSurface},
    utils::Serial,
    wayland::xdg_activation::{XdgActivationHandler, XdgActivationState, XdgActivationToken, XdgActivationTokenData},
};

use crate::{
    State,
    access::Kind,
    process,
    state::ClientState,
    surface::root_of,
    wm::asked::{Moment, STARTS},
};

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
    /// When the user did what it is for. None when it is of an app that was not used.
    of: Option<Moment>,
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

    /// The token that a window without a picture yet was given.
    pub(crate) fn token_of_opening(&mut self, window: WindowId) -> Option<XdgActivationTokenData> {
        self.protocols.activation.opening.remove(&window)
    }

    /// The output of the surface that a window without a picture yet was started in, which its token names. The pointer can
    /// be on another one: a key started it, or it took long.
    pub(crate) fn output_of_start(&self, window: WindowId) -> Option<OutputId> {
        let Activation { state, opening, .. } = &self.protocols.activation;
        // The first window of an app that knows nothing of tokens has the one that the app was started with.
        let given = || {
            let client = self.xdg.surface(window)?.client()?;
            if client.get_data::<ClientState>()?.had_window.load(Relaxed) {
                return None;
            }
            let process = client.get_credentials(&self.display).ok()?.pid;
            state.data_for_token(&process::variable(process, "XDG_ACTIVATION_TOKEN")?.into())
        };
        let from = opening.get(&window).or_else(given)?.surface.as_ref()?;
        self.output_of(&root_of(from))
    }

    pub(crate) fn origin_token(&self, token: &str, surface: &WlSurface) -> bool {
        let token = XdgActivationToken::from(token.to_owned());
        let Some(data) = self.protocols.activation.state.data_for_token(&token) else { return false };
        let Some((on, serial)) = &self.preview.press else { return false };
        let Some(client) = surface.client() else { return false };
        on == surface
            && self.pressed().is_some_and(|press| press.last == *serial)
            && data.client_id.as_ref() == Some(&client.id())
            && data.surface.as_ref() == Some(surface)
            && (self.is_shell(&client.id()) || data.serial.as_ref().is_some_and(|(s, _)| s == serial))
            && self.token_is_of(data).is_some()
    }

    /// A token by its name. It works once.
    pub(crate) fn take_token(&mut self, token: String) -> Option<XdgActivationTokenData> {
        let (token, state) = (XdgActivationToken::from(token), &mut self.protocols.activation.state);
        let data = state.data_for_token(&token).cloned()?;
        state.remove_token(&token);
        Some(data)
    }

    /// When the user did what a token is for, as long as it is good.
    pub(crate) fn token_is_of(&self, token: &XdgActivationTokenData) -> Option<Moment> {
        token.user_data.get::<Wish>().filter(|wish| self.now() < wish.made + STARTS)?.of
    }

    /// A window opened behind what is used, and says that it is there.
    pub(crate) fn ask_for_attention(&mut self, window: WindowId) {
        if self.desktop.layout().focus() != Some(window) && self.protocols.activation.asking.insert(window) {
            self.tell_shell(&[Change::Window(window)]);
        }
    }

    pub(crate) fn is_shell(&self, client: &ClientId) -> bool {
        let data = self.display.backend_handle().get_client_data(client.clone()).ok();
        data.as_ref().and_then(|data| data.downcast_ref()).is_some_and(|data: &ClientState| data.kind == Kind::Shell)
    }

    /// Whether the user is using a client: it has the keyboard, or was pressed on last and the serial it gives is of that.
    fn is_in_use(&self, client: &ClientId, serial: Option<Serial>) -> bool {
        let focus = self.keyboard_focus().and_then(|surface| surface.client());
        // The shell can give any window the focus, so its word is enough.
        self.is_shell(client)
            || focus.is_some_and(|focus| focus.id() == *client)
            || serial.is_some_and(|serial| self.was_pressed_on(client, serial))
    }

    /// A token for a program that a key starts.
    pub(crate) fn token_of_a_key(&mut self) -> String {
        let data = XdgActivationTokenData::default();
        let wish = Wish { made: self.now(), of: Some(self.moment_of_use()) };
        data.user_data.insert_if_missing_threadsafe(|| wish);
        let (token, _) = self.protocols.activation.state.create_external_token(data);
        token.as_str().to_owned()
    }
}

impl XdgActivationHandler for State {
    fn activation_state(&mut self) -> &mut XdgActivationState {
        &mut self.protocols.activation.state
    }

    fn token_created(&mut self, _: XdgActivationToken, data: XdgActivationTokenData) -> bool {
        let serial = data.serial.as_ref().map(|(serial, _)| *serial);
        let used = data.client_id.as_ref().is_some_and(|client| self.is_in_use(client, serial));
        let (made, of) = (self.now(), used.then(|| self.moment_of_use()));
        data.user_data.insert_if_missing_threadsafe(|| Wish { made, of });
        let state = &mut self.protocols.activation.state;
        state.retain_tokens(|_, known| known.user_data.get::<Wish>().is_none_or(|wish| made < wish.made + STARTS));
        let own = state.tokens().filter(|(_, known)| known.client_id == data.client_id);
        let mut own: Vec<_> = own.map(|(token, known)| (known.timestamp, token.clone())).collect();
        own.sort_by_key(|(made, _)| *made);
        for (_, token) in own.iter().rev().skip(MOST - 1) {
            state.remove_token(token);
        }
        true
    }

    fn request_activation(&mut self, token: XdgActivationToken, data: XdgActivationTokenData, surface: WlSurface) {
        let Some(window) = self.xdg.window(&surface) else {
            self.protocols.activation.state.remove_token(&token);
            return self.open_for_app(&surface, &data);
        };
        if self.desktop.layout().window(window).is_none() {
            self.activate_preview(token.as_str(), window);
            self.protocols.activation.state.remove_token(&token);
            self.protocols.activation.opening.insert(window, data);
            return;
        }
        let then = self.token_is_of(&data);
        if let Some((client, then)) =
            surface.client().zip(then).filter(|(client, then)| self.may_come(&client.id(), *then))
        {
            self.protocols.activation.state.remove_token(&token);
            self.client_started(client.id(), then);
            self.show(View::Desktop);
            if data.client_id.as_ref().is_none_or(|client| self.is_shell(client)) {
                self.apply(Command::ActivateWindow(window));
            } else {
                self.apply_for_an_app(Command::ActivateWindow(window));
            }
        } else {
            self.ask_for_attention(window);
        }
    }

    /// One that was used already, or was made too long ago. For a window that opens it says nothing: a terminal can hand
    /// down the one that it was started with.
    fn request_activation_unknown_token(&mut self, _: XdgActivationToken, surface: WlSurface) {
        let open = self.xdg.window(&surface).filter(|window| self.desktop.layout().window(*window).is_some());
        if let Some(window) = open {
            self.ask_for_attention(window);
        }
    }
}
