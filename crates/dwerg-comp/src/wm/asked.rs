//! When the user asked for a window, which says whether it opens in front of what is used. The rule is in
//! `docs/ARCHITECTURE.md`, "Which window gets the focus".

use std::{
    collections::{HashMap, VecDeque},
    sync::atomic::Ordering::Relaxed,
    time::Duration,
};

use dwerg_anim::Time;
use dwerg_layout::{NewWindow, Window};
use smithay::{
    input::keyboard::{Keysym, ModifiersState},
    reexports::wayland_server::{Client, Resource, backend::ClientId},
    wayland::xdg_activation::XdgActivationTokenData,
};

use crate::{State, access::Kind, process, state::ClientState};

/// How many keys of text with nothing else between them are typing, and how long that lasts after the first of them.
const TYPES: usize = 3;
const TYPING: Duration = Duration::from_secs(2);

/// How long an app may take until its first window, by its token or by its process.
pub(crate) const STARTS: Duration = Duration::from_secs(60);

/// What the user did in apps.
#[derive(Default)]
pub(super) struct Asked {
    /// Of all apps.
    presses: u64,
    last: Option<Press>,
    /// The last one in another app than that.
    other: Option<Press>,
    /// The keys of text since something else was done, and only the last ones that matter.
    text: VecDeque<Time>,
    /// Whose windows may take the focus, until another app is used.
    rights: HashMap<ClientId, Right>,
}

/// A key, a button or a finger that went down in an app.
struct Press {
    client: ClientId,
    number: u64,
    /// By [`process::since_boot`].
    at: Duration,
}

#[derive(Clone, Copy, PartialEq)]
enum Right {
    /// The user started it, by a token or from the shell. That holds over a fullscreen window as well.
    Started,
    /// It was used last, or began by itself since anything else was.
    Uses,
}

/// What is known of the time when the user asked for a window.
enum When {
    Unknown,
    /// Another app was used since.
    Before,
    /// Nothing was.
    Now(Right),
}

/// A moment between two presses.
#[derive(Clone, Copy)]
pub(crate) struct Moment(u64);

impl Asked {
    /// The last press in another app than this one.
    fn beside(&self, client: &ClientId) -> Option<&Press> {
        self.last.as_ref().filter(|press| press.client != *client).or(self.other.as_ref())
    }

    fn used(&mut self, client: ClientId) {
        self.presses += 1;
        let press = Press { client: client.clone(), number: self.presses, at: process::since_boot() };
        if let Some(last) = self.last.replace(press).filter(|last| last.client != client) {
            self.other = Some(last);
        }
        self.rights.retain(|other, _| *other == client);
        self.rights.entry(client).or_insert(Right::Uses);
    }

    fn is_typing(&self, now: Time) -> bool {
        self.text.len() == TYPES && self.text.front().is_some_and(|first| now < *first + TYPING)
    }
}

impl State {
    /// A key, a button or a finger went down in a client.
    pub(crate) fn client_used(&mut self, client: &Client) {
        // The bar and the search are no app.
        if client.get_data::<ClientState>().is_none_or(|data| data.kind != Kind::Shell) {
            self.wm.asked.used(client.id());
        }
    }

    /// The user did something else than typing.
    pub(crate) fn typing_ends(&mut self) {
        self.wm.asked.text.clear();
    }

    /// A key went down in an app.
    pub(crate) fn key_typed(&mut self, key: Keysym, modifiers: ModifiersState) {
        let is_chord = modifiers.ctrl || modifiers.alt || modifiers.logo;
        if is_chord && !key.is_modifier_key() || matches!(key, Keysym::Return | Keysym::KP_Enter) {
            self.typing_ends();
        } else if !is_chord && key.key_char().is_some_and(|letter| !letter.is_control()) {
            let now = self.now();
            let text = &mut self.wm.asked.text;
            text.push_back(now);
            if text.len() > TYPES {
                text.pop_front();
            }
        }
    }

    /// Now, for [`State::is_unused_since`].
    pub(crate) fn moment_of_use(&self) -> Moment {
        Moment(self.wm.asked.presses)
    }

    /// Whether the user has used no other app than this one since.
    pub(crate) fn is_unused_since(&self, client: &ClientId, Moment(then): Moment) -> bool {
        self.wm.asked.beside(client).is_none_or(|press| press.number <= then)
    }

    /// The user started an app, or something in one that runs.
    pub(crate) fn client_started(&mut self, client: ClientId) {
        self.wm.asked.rights.insert(client, Right::Started);
    }

    /// Whether a window that opens takes the focus.
    pub(crate) fn may_open_in_front(&mut self, new: &NewWindow, token: Option<&XdgActivationTokenData>) -> bool {
        let Some(client) = self.xdg.surface(new.id).and_then(Resource::client) else { return true };
        let when = self.asked_for(&client, token);
        if let When::Now(right) = when {
            self.wm.asked.rights.insert(client.id(), right);
        }
        let layout = self.desktop.layout();
        let Some(used) = layout.focus() else { return true };
        let of = |window| self.xdg.surface(window).and_then(Resource::client);
        if let Some(parent) = new.parent {
            if layout.descends(used, parent) || layout.descends(parent, used) {
                return true;
            }
            if of(parent) != of(used) {
                return false;
            }
        }
        // Its own fullscreen window does not keep an app from opening another one.
        let output = new.output.or_else(|| layout.output_in_use());
        let covers = |window: &&Window| {
            window.state.fullscreen
                && layout.is_visible(window.id)
                && layout.is_over_panel(window.id)
                && (window.id == used || self.window_output(window.id) == output)
        };
        let over = layout.all_windows().find(covers).is_some_and(|film| of(film.id).as_ref() != Some(&client));
        match when {
            When::Now(right) => right == Right::Started || !over,
            When::Before => false,
            When::Unknown => !over && !self.wm.asked.is_typing(self.now()),
        }
    }

    /// When the user asked for a window of a client that opens now, perhaps with a token.
    fn asked_for(&mut self, client: &Client, token: Option<&XdgActivationTokenData>) -> When {
        let id = client.id();
        let is_first = client.get_data::<ClientState>().is_some_and(|data| !data.had_window.swap(true, Relaxed));
        let is_good = |token| self.token_is_of(token).map(|then| self.is_unused_since(&id, then));
        let by_token = token.and_then(is_good);
        if by_token == Some(true) {
            return When::Now(Right::Started);
        }
        if let Some(right) = self.wm.asked.rights.get(&id) {
            return When::Now(*right);
        }
        if by_token.is_some() {
            return When::Before;
        }
        // A process that has had a window did not begin for this one: the portal's next dialog is of another wish.
        let process = client.get_credentials(&self.display).ok().filter(|_| is_first).map(|peer| peer.pid);
        let new = process::since_boot().saturating_sub(STARTS);
        let Some(process) = process.filter(|process| process::started_since(*process, new)) else {
            return When::Unknown;
        };
        // An app that knows nothing of tokens has the one that it or its parent was started with all the same.
        let token = process::variable(process, "XDG_ACTIVATION_TOKEN").and_then(|token| self.take_token(token));
        if let Some(then) = token.and_then(|token| self.token_is_of(&token)) {
            return if self.is_unused_since(&id, then) { When::Now(Right::Started) } else { When::Before };
        }
        match self.wm.asked.beside(&id) {
            Some(press) if !process::started_since(process, press.at) => When::Before,
            _ => When::Now(Right::Uses),
        }
    }
}
