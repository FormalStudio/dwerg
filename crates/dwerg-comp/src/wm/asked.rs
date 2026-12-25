//! When the user asked for a window, which says whether it opens in front of what is used. The rule is in
//! `docs/ARCHITECTURE.md`, "Which window gets the focus".

use std::{
    collections::{HashMap, VecDeque},
    sync::atomic::Ordering::Relaxed,
    time::Duration,
};

use dwerg_anim::Time;
use dwerg_layout::{Command, NewWindow, OutputId, Window, WindowId};
use smithay::{
    input::keyboard::{Keysym, ModifiersState},
    reexports::wayland_server::{Client, Resource, backend::ClientId, protocol::wl_surface::WlSurface},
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
    /// How many keys, buttons and fingers went down in apps.
    presses: u64,
    all: Presses,
    /// Those that were no text and no Shift or the like alone.
    acts: Presses,
    /// The keys of text since something else was done, and only the last ones that matter.
    text: VecDeque<Time>,
    /// The last key of text, whatever was done after it.
    letter: Option<Time>,
    /// Whose windows may take the focus, until another app is used.
    rights: HashMap<ClientId, Right>,
    waiting: Vec<Waiting>,
}

/// A window that opened while somebody was typing, and comes in front when they rest.
struct Waiting {
    window: WindowId,
    /// Its own app, and the one that was typed into.
    of: [Option<ClientId>; 2],
}

/// Where a window opens.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Opens {
    InFront,
    /// Behind for as long as somebody is typing, as [`State::waits_for_front`] sees to.
    Later,
    Behind,
}

/// The last press of all, and the last one in another app than that.
#[derive(Default)]
struct Presses {
    last: Option<Press>,
    other: Option<Press>,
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
    /// It was used last.
    Uses,
    /// Its process began since anything else was used, for whatever reason.
    Began,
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

impl Presses {
    /// The last one in another app than this.
    fn beside(&self, client: &ClientId) -> Option<&Press> {
        self.last.as_ref().filter(|press| press.client != *client).or(self.other.as_ref())
    }

    fn add(&mut self, client: ClientId, number: u64) {
        let press = Press { client: client.clone(), number, at: process::since_boot() };
        if let Some(last) = self.last.replace(press).filter(|last| last.client != client) {
            self.other = Some(last);
        }
    }
}

/// An app that has a surface. The bar and the search are none.
fn app_of(on: Option<&WlSurface>) -> Option<Client> {
    let client = on?.client()?;
    client.get_data::<ClientState>().is_none_or(|data| data.kind != Kind::Shell).then_some(client)
}

impl Asked {
    fn used(&mut self, client: ClientId) {
        self.presses += 1;
        self.all.add(client.clone(), self.presses);
        self.rights.retain(|other, _| *other == client);
        let right = self.rights.entry(client).or_insert(Right::Uses);
        if *right == Right::Began {
            *right = Right::Uses;
        }
    }

    fn is_typing(&self, now: Time) -> bool {
        self.text.len() == TYPES && self.text.front().is_some_and(|first| now < *first + TYPING)
    }
}

impl State {
    /// A key, a button or a finger went down on something.
    pub(crate) fn app_used(&mut self, on: Option<&WlSurface>) {
        let Some(client) = app_of(on) else { return };
        let used = Some(client.id());
        self.wm.asked.used(client.id());
        let late: Vec<_> = self.wm.asked.waiting.extract_if(.., |waiting| !waiting.of.contains(&used)).collect();
        late.into_iter().for_each(|waiting| self.ask_for_attention(waiting.window));
    }

    /// What went down was a button, a finger, or a key that is no text.
    pub(crate) fn app_acted_on(&mut self, on: Option<&WlSurface>) {
        if let Some(client) = app_of(on) {
            let number = self.wm.asked.presses;
            self.wm.asked.acts.add(client.id(), number);
        }
    }

    /// The user did something else than typing.
    pub(crate) fn typing_ends(&mut self) {
        self.wm.asked.text.clear();
    }

    /// A key went down in an app.
    pub(crate) fn key_typed(&mut self, key: Keysym, modifiers: ModifiersState) {
        let is_chord = modifiers.ctrl || modifiers.alt || modifiers.logo;
        let is_text = !is_chord && key.key_char().is_some_and(|letter| !letter.is_control());
        if !is_text && !key.is_modifier_key() {
            let on = self.keyboard_focus();
            self.app_acted_on(on.as_ref());
        }
        if is_chord && !key.is_modifier_key() || matches!(key, Keysym::Return | Keysym::KP_Enter) {
            self.typing_ends();
        } else if is_text {
            let now = self.now();
            self.wm.asked.letter = Some(now);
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
        self.wm.asked.all.beside(client).is_none_or(|press| press.number <= then)
    }

    /// The user started an app, or something in one that runs.
    pub(crate) fn client_started(&mut self, client: ClientId) {
        self.wm.asked.rights.insert(client, Right::Started);
    }

    /// Whether a window that opens takes the focus.
    pub(crate) fn may_open_in_front(&mut self, new: &NewWindow, token: Option<&XdgActivationTokenData>) -> Opens {
        let Some(client) = self.client_of(new.id) else { return Opens::InFront };
        let when = self.asked_for(&client, token);
        if let When::Now(right) = when {
            self.wm.asked.rights.insert(client.id(), right);
        }
        let layout = self.desktop.layout();
        let Some(used) = layout.focus() else { return Opens::InFront };
        if let Some(parent) = new.parent {
            if layout.descends(used, parent) || layout.descends(parent, used) {
                return Opens::InFront;
            }
            if self.client_of(parent) != self.client_of(used) {
                return Opens::Behind;
            }
        }
        let over = self.is_over_another(&client, new.output.or_else(|| layout.output_in_use()));
        match when {
            When::Now(Right::Started) => Opens::InFront,
            When::Before => Opens::Behind,
            _ if over => Opens::Behind,
            When::Now(Right::Uses) => Opens::InFront,
            When::Now(Right::Began) | When::Unknown if self.wm.asked.is_typing(self.now()) => Opens::Later,
            When::Now(Right::Began) | When::Unknown => Opens::InFront,
        }
    }

    fn client_of(&self, window: WindowId) -> Option<Client> {
        self.xdg.surface(window)?.client()
    }

    /// Whether a window on this output would take the place of a fullscreen one in use. Its own does not keep an app from
    /// opening another one.
    fn is_over_another(&self, client: &Client, output: Option<OutputId>) -> bool {
        let layout = self.desktop.layout();
        let covers = |window: &&Window| {
            window.state.fullscreen
                && layout.is_visible(window.id)
                && layout.is_over_panel(window.id)
                && (layout.focus() == Some(window.id) || self.window_output(window.id) == output)
        };
        layout.all_windows().filter(covers).any(|film| self.client_of(film.id).as_ref() != Some(client))
    }

    /// A window opened while somebody was typing.
    pub(crate) fn waits_for_front(&mut self, window: WindowId) {
        let used = self.desktop.layout().focus();
        let of = [Some(window), used].map(|window| Some(self.client_of(window?)?.id()));
        let is_first = self.wm.asked.waiting.is_empty();
        self.wm.asked.waiting.push(Waiting { window, of });
        if is_first {
            self.look_at_waiting();
        }
    }

    /// Those that wait come in front when nobody has typed for a while, and otherwise that is looked at again then.
    fn look_at_waiting(&mut self) {
        let rests = self.wm.asked.letter.map_or(Time::ZERO, |letter| letter + TYPING);
        if self.wm.asked.waiting.is_empty() {
            return;
        }
        if self.now() < rests {
            self.at(rests, Self::look_at_waiting);
            return;
        }
        for Waiting { window, of } in std::mem::take(&mut self.wm.asked.waiting) {
            let layout = self.desktop.layout();
            // The user can have gone to another window without a press in it, from the dash or with a key.
            let used = layout.focus().map(|focus| self.client_of(focus).map(|client| client.id()));
            let stays = used.is_none_or(|used| of.contains(&used)) && layout.is_visible(window);
            let over = self.client_of(window).is_none_or(|own| self.is_over_another(&own, self.window_output(window)));
            if stays && !over {
                self.apply(Command::ActivateWindow(window));
            } else {
                self.ask_for_attention(window);
            }
        }
    }

    /// A window is gone.
    pub(crate) fn waits_no_more(&mut self, window: WindowId) {
        self.wm.asked.waiting.retain(|waiting| waiting.window != window);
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
        // Text only has it wait. What a key called in an editor would else be held back for good by the next letter.
        match self.wm.asked.acts.beside(&id) {
            Some(press) if !process::started_since(process, press.at) => When::Before,
            _ => When::Now(Right::Began),
        }
    }
}
