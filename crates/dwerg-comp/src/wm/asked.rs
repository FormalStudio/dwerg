//! When the user asked for a window, which says whether it opens in front of what is used. The rule is in
//! `docs/ARCHITECTURE.md`, "Which window gets the focus".

use std::{collections::HashMap, sync::atomic::Ordering::Relaxed, time::Duration};

use dwerg_anim::Time;
use dwerg_layout::{Command, NewWindow, OutputId, Window, WindowId};
use dwerg_settings::FocusNew;
use smithay::{
    input::keyboard::{Keysym, ModifiersState},
    reexports::wayland_server::{Client, Resource, backend::ClientId, protocol::wl_surface::WlSurface},
    wayland::xdg_activation::XdgActivationTokenData,
};

use crate::{State, access::Kind, process, state::ClientState};

/// How many keys of text in a row are typing, and how long after the last key somebody still types.
const TYPES: usize = 3;
const TYPING: Duration = Duration::from_secs(2);

/// How long an app may take until its first window, by its token or by its process.
pub(crate) const STARTS: Duration = Duration::from_secs(60);

/// How long after Enter in an app a program is what that called.
const CALLS: Duration = Duration::from_secs(1);

/// What the user did in apps.
#[derive(Default)]
pub(super) struct Asked {
    /// How many keys, buttons and fingers went down in apps.
    presses: u64,
    all: Presses,
    /// Those that were no text and no Shift or the like alone.
    acts: Presses,
    /// How many keys of text there were since something else was done, none of them long after the one before.
    text: usize,
    /// The last key of text, or that corrects some, whatever was done after it.
    key: Option<Time>,
    /// Whose windows may take the focus, until another app is used.
    rights: HashMap<ClientId, Right>,
    /// The start of which the user saw something last: when they asked for it, and whose it is.
    newest: Option<(Time, ClientId)>,
    waiting: Vec<Waiting>,
}

/// A window that opened while the user was busy, and comes in front when they rest.
struct Waiting {
    window: WindowId,
    /// Its own app, and the one that was used.
    own: Option<ClientId>,
    used: Option<ClientId>,
    /// The app that called it, whose fullscreen window it may cover.
    by: Option<ClientId>,
}

/// Where a window opens.
#[derive(PartialEq)]
pub(crate) enum Opens {
    InFront,
    /// A fresh shell launch may follow a window rule to another workspace.
    Follow,
    /// Behind for as long as the user is busy, as [`State::waits_for_front`] sees to. With the app that called it.
    Later(Option<ClientId>),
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
    is_enter: bool,
}

#[derive(Clone, PartialEq)]
enum Right {
    /// The user started it then, by a token or from the shell. That holds over a fullscreen window as well.
    Started(Time),
    /// It was used last.
    Uses,
    /// Its process began since anything else was used, for whatever reason. When the app in use called it, it may open
    /// over a fullscreen window of that one.
    Began(Option<ClientId>),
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
pub(crate) struct Moment {
    presses: u64,
    at: Time,
}

impl Presses {
    /// The last one in another app than this.
    fn beside(&self, client: &ClientId) -> Option<&Press> {
        self.last.as_ref().filter(|press| press.client != *client).or(self.other.as_ref())
    }

    fn add(&mut self, client: ClientId, number: u64, is_enter: bool) {
        let press = Press { client: client.clone(), number, at: process::since_boot(), is_enter };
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
        // Of two starts the newer one counts until then. After it neither does, but for windows of this app.
        self.newest = None;
        self.all.add(client.clone(), self.presses, false);
        self.rights.retain(|other, _| *other == client);
        let right = self.rights.entry(client).or_insert(Right::Uses);
        if matches!(right, Right::Began(_)) {
            *right = Right::Uses;
        }
    }

    fn is_typing(&self, now: Time) -> bool {
        self.text >= TYPES && self.key.is_some_and(|last| now < last + TYPING)
    }
}

impl State {
    /// A key, a button or a finger went down on something.
    pub(crate) fn app_used(&mut self, on: Option<&WlSurface>) {
        let Some(client) = app_of(on) else { return };
        let used = Some(client.id());
        self.wm.asked.used(client.id());
        self.wm.asked.waiting.retain(|waiting| waiting.own != used);
        let late: Vec<_> = self.wm.asked.waiting.extract_if(.., |waiting| waiting.used != used).collect();
        late.into_iter().for_each(|waiting| self.ask_for_attention(waiting.window));
    }

    /// What went down was a button, a finger, or a key that is no text.
    pub(crate) fn app_acted_on(&mut self, on: Option<&WlSurface>, is_enter: bool) {
        if let Some(client) = app_of(on) {
            let number = self.wm.asked.presses;
            self.wm.asked.acts.add(client.id(), number, is_enter);
        }
    }

    /// The user did something else than typing.
    pub(crate) fn typing_ends(&mut self) {
        self.wm.asked.text = 0;
    }

    /// A key went down in an app.
    pub(crate) fn key_typed(&mut self, key: Keysym, modifiers: ModifiersState) {
        if key.is_modifier_key() {
            return;
        }
        let is_chord = modifiers.ctrl || modifiers.alt || modifiers.logo;
        let is_text = !is_chord && key.key_char().is_some_and(|letter| !letter.is_control());
        let is_enter = matches!(key, Keysym::Return | Keysym::KP_Enter);
        if !is_text {
            let on = self.keyboard_focus();
            self.app_acted_on(on.as_ref(), is_enter);
        }
        if is_chord || is_enter {
            return self.typing_ends();
        }
        let now = self.now();
        let asked = &mut self.wm.asked;
        let goes_on = asked.key.replace(now).is_some_and(|last| now < last + TYPING);
        asked.text = if goes_on { asked.text } else { 0 } + usize::from(is_text);
    }

    /// Now, for [`State::is_unused_since`].
    pub(crate) fn moment_of_use(&self) -> Moment {
        Moment { presses: self.wm.asked.presses, at: self.now() }
    }

    /// Whether the user has used no other app than this one since.
    pub(crate) fn is_unused_since(&self, client: &ClientId, then: Moment) -> bool {
        self.wm.asked.all.beside(client).is_none_or(|press| press.number <= then.presses)
    }

    /// The user started an app then, or something in one that runs, and this is it.
    pub(crate) fn client_started(&mut self, client: ClientId, then: Moment) {
        self.wm.asked.rights.insert(client.clone(), Right::Started(then.at));
        self.wm.asked.newest = Some((then.at, client));
    }

    /// These apps heard of a key or a button that the app in use did not. That is no use of any of them, but what they open
    /// now the user asked for.
    pub(crate) fn asked_with_hotkey(&mut self, apps: &[ClientId]) {
        self.typing_ends();
        let started = Right::Started(self.now());
        self.wm.asked.rights.extend(apps.iter().map(|app| (app.clone(), started.clone())));
    }

    /// Whether a window that opens takes the focus.
    pub(crate) fn may_open_in_front(&mut self, new: &NewWindow, token: Option<&XdgActivationTokenData>) -> Opens {
        let Some(client) = self.client_of(new.id) else { return Opens::InFront };
        let mut launched = false;
        let when = self.asked_for(&client, token, &mut launched);
        if let When::Now(right) = &when {
            self.wm.asked.rights.insert(client.id(), right.clone());
        }
        if let When::Now(Right::Started(then)) = when {
            self.wm.asked.newest = Some((then, client.id()));
            if launched
                && self.settings.windows.focus_new != FocusNew::Never
                && new.parent.is_none()
                && new.standing.is_listed()
                && new.focus
                && !new.state.minimized
                && !self.is_locked()
            {
                return Opens::Follow;
            }
        }
        let layout = self.desktop.layout();
        let Some(used) = layout.focus() else { return Opens::InFront };
        let wanted = self.settings.windows.focus_new;
        if wanted == FocusNew::Always {
            return Opens::InFront;
        }
        if let Some(parent) = new.parent {
            if layout.descends(used, parent) || layout.descends(parent, used) {
                return Opens::InFront;
            }
            let is_started = matches!(when, When::Now(Right::Started(_)));
            if !is_started && self.client_of(parent) != self.client_of(used) {
                return Opens::Behind;
            }
        }
        if wanted == FocusNew::Never {
            return Opens::Behind;
        }
        let by = if let When::Now(Right::Began(by)) = &when { by.clone() } else { None };
        let output = new.output.or_else(|| layout.output_in_use());
        match when {
            When::Now(Right::Started(_)) => Opens::InFront,
            When::Before => Opens::Behind,
            _ if self.is_over_another(&client, by.as_ref(), output) => Opens::Behind,
            When::Now(Right::Uses) => Opens::InFront,
            _ if self.wm.asked.is_typing(self.now()) || self.holds_down() => Opens::Later(by),
            _ => Opens::InFront,
        }
    }

    /// Whether a button or a finger is down.
    pub(super) fn holds_down(&self) -> bool {
        self.wm.hold.is_some() || self.seats.are_down()
    }

    fn client_of(&self, window: WindowId) -> Option<Client> {
        self.xdg.surface(window)?.client()
    }

    /// Whether a window on this output would take the place of a fullscreen one in use. Its own does not keep an app from
    /// opening another one, nor what is called in it.
    fn is_over_another(&self, client: &Client, by: Option<&ClientId>, output: Option<OutputId>) -> bool {
        let layout = self.desktop.layout();
        let covers = |window: &&Window| {
            window.state.fullscreen
                && layout.is_visible(window.id)
                && layout.is_over_panel(window.id)
                && (layout.focus() == Some(window.id) || self.window_output(window.id) == output)
        };
        let mut films = layout.all_windows().filter(covers).map(|film| self.id_of(film.id));
        films.any(|film| film.is_none_or(|film| film != client.id() && Some(&film) != by))
    }

    fn id_of(&self, window: WindowId) -> Option<ClientId> {
        Some(self.client_of(window)?.id())
    }

    /// A window opened while the user was busy, `by` the app that called it.
    pub(crate) fn waits_for_front(&mut self, window: WindowId, by: Option<ClientId>) {
        let used = self.desktop.layout().focus().and_then(|used| self.id_of(used));
        let is_first = self.wm.asked.waiting.is_empty();
        self.wm.asked.waiting.push(Waiting { window, own: self.id_of(window), used, by });
        if is_first {
            self.look_at_waiting();
        }
    }

    /// A button or a finger came up.
    pub(crate) fn hand_rests(&mut self) {
        if !self.wm.asked.waiting.is_empty() {
            // Not now: what it held is still being let go.
            self.handle.insert_idle(Self::look_at_waiting);
        }
    }

    /// Those that wait come in front when no key was typed for a while and nothing is held down, and otherwise that is
    /// looked at again then.
    fn look_at_waiting(&mut self) {
        let rests = self.wm.asked.key.map_or(Time::ZERO, |last| last + TYPING);
        if self.wm.asked.waiting.is_empty() || self.holds_down() {
            return;
        }
        if self.now() < rests {
            self.at(rests, Self::look_at_waiting);
            return;
        }
        for Waiting { window, own, used, by } in std::mem::take(&mut self.wm.asked.waiting) {
            let layout = self.desktop.layout();
            // The user can have gone to another window without a press in it, from the dash or with a key.
            let now = layout.focus().map(|focus| self.id_of(focus));
            if now.as_ref().is_some_and(|now| *now == own) {
                continue;
            }
            let stays = now.is_none_or(|now| now == used) && layout.is_visible(window);
            let output = self.window_output(window);
            let over = self.client_of(window).is_none_or(|own| self.is_over_another(&own, by.as_ref(), output));
            if stays && !over {
                self.apply_for_an_app(Command::ActivateWindow(window));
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
    fn asked_for(&mut self, client: &Client, token: Option<&XdgActivationTokenData>, launched: &mut bool) -> When {
        let id = client.id();
        let is_first = client.get_data::<ClientState>().is_some_and(|data| !data.had_window.swap(true, Relaxed));
        let from_shell = |token: &XdgActivationTokenData| token.client_id.as_ref().is_none_or(|id| self.is_shell(id));
        let then = token.and_then(|token| self.token_is_of(token));
        if let Some(then) = then.filter(|then| self.is_unused_since(&id, *then)) {
            *launched = token.is_some_and(from_shell);
            return self.started(id, then.at);
        }
        match self.wm.asked.rights.get(&id) {
            Some(Right::Started(then)) => return self.started(id, *then),
            Some(right) => return When::Now(right.clone()),
            None => {}
        }
        if then.is_some() {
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
        if let Some(token) = token
            && let Some(then) = self.token_is_of(&token)
        {
            *launched = token.client_id.as_ref().is_none_or(|id| self.is_shell(id));
            return if self.is_unused_since(&id, then) { self.started(id, then.at) } else { When::Before };
        }
        if is_service(client) || process::variable(process, STARTED_BY_THE_BUS).is_some() {
            return When::Unknown;
        }
        // Text only has it wait. What a key called in an editor would else be held back for good by the next letter.
        let last = self.wm.asked.acts.beside(&id);
        if last.is_some_and(|press| !process::started_since(process, press.at)) {
            return When::Before;
        }
        When::Now(Right::Began(self.called_in(process, last)))
    }

    /// The user started an app then, and has used no other since.
    fn started(&mut self, client: ClientId, then: Time) -> When {
        let right = Right::Started(then);
        if self.is_outdone(&client, then) {
            // Its next window is of the same start.
            self.wm.asked.rights.insert(client, right);
            return When::Before;
        }
        When::Now(right)
    }

    /// Whether what the user asked for then can still come in front.
    pub(crate) fn may_come(&self, client: &ClientId, then: Moment) -> bool {
        self.is_unused_since(client, then) && !self.is_outdone(client, then.at)
    }

    /// Whether the user has started another app after this one, and has it already.
    fn is_outdone(&self, client: &ClientId, then: Time) -> bool {
        self.wm.asked.newest.as_ref().is_some_and(|(newest, of)| then < *newest && of != client)
    }

    /// The app in use, if a process that began after the last press there is what that called: a child of it, or one that
    /// began right after Enter. What runs in tmux is no child of the terminal.
    fn called_in(&self, process: i32, last: Option<&Press>) -> Option<ClientId> {
        let used = self.client_of(self.desktop.layout().focus()?)?;
        let id = used.id();
        let is_child = || used.get_credentials(&self.display).is_ok_and(|peer| process::descends(process, peer.pid));
        let is_called =
            |press: &Press| press.is_enter && press.client == id && !process::started_since(process, press.at + CALLS);
        (last.is_some_and(is_called) || is_child()).then_some(id)
    }
}

/// What the bus says to a program that it starts, unless it has systemd do that.
const STARTED_BY_THE_BUS: &str = "DBUS_STARTER_ADDRESS";

/// Whether a client is a service, which begins when another program needs it: that says nothing of the user. An app of
/// systemd's has a name for that.
fn is_service(client: &Client) -> bool {
    let data = client.get_data::<ClientState>();
    let unit = data.and_then(|data| if let Kind::App(program) = &data.kind { program.unit.as_deref() } else { None });
    unit.is_some_and(is_services)
}

fn is_services(unit: &str) -> bool {
    unit.ends_with(".service") && !unit.starts_with("app-")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_service_begins_for_another_program_and_an_app_for_the_user() {
        let services = ["xdg-desktop-portal-gtk.service", "dbus-:1.2-org.gnome.Nautilus@0.service", "tmux.service"];
        assert!(services.into_iter().all(is_services));
        let others =
            ["app-org.gnome.Nautilus@af.service", "app-dwerg-foot-12.scope", "session-2.scope", "run-r1.scope"];
        assert!(!others.into_iter().any(is_services));
    }
}
