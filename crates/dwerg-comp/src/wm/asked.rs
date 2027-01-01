//! When the user asked for a window, which says whether it opens in front of what is used. The rule is in
//! `docs/ARCHITECTURE.md`, "Which window gets the focus".

use std::{collections::HashMap, sync::atomic::Ordering::Relaxed, time::Duration};

use dwerg_anim::Time;
use dwerg_layout::{Command, NewWindow, OutputId, Window, WindowId, WorkspaceId};
use dwerg_settings::FocusNew;
use smithay::{
    input::keyboard::{Keysym, ModifiersState},
    reexports::wayland_server::{Resource, backend::ClientId, protocol::wl_surface::WlSurface},
    wayland::xdg_activation::XdgActivationTokenData,
};

use crate::{
    State,
    access::{Kind, Program},
    process,
    state::ClientState,
    surface::root_of,
    x11::X11App,
};

/// How many keys of text in a row are typing, and how long after the last key somebody still types.
const TYPES: usize = 3;
const TYPING: Duration = Duration::from_secs(2);

/// How long an app may take until its first window, by its token or by its process.
pub(crate) const STARTS: Duration = Duration::from_secs(60);

/// How long after Enter in an app a program is what that called.
const CALLS: Duration = Duration::from_secs(1);

/// An app, which is a client. All those of X11 are one of Xwayland's, and told apart by what Xwayland knows of them.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct App {
    client: ClientId,
    x11: Option<X11App>,
}

impl From<ClientId> for App {
    fn from(client: ClientId) -> Self {
        Self { client, x11: None }
    }
}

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
    rights: HashMap<App, Right>,
    /// The start of which the user saw something last: when they asked for it, and whose it is.
    newest: Option<(Time, App)>,
    waiting: Vec<Waiting>,
}

/// A window that opened while the user was busy, and comes in front when they rest.
struct Waiting {
    window: WindowId,
    /// Where it opened.
    on: Option<WorkspaceId>,
    /// Its own app, and the one that was used.
    own: Option<App>,
    used: Option<App>,
    /// The app that called it, whose fullscreen window it may cover.
    by: Option<App>,
    /// The workspace that the user was on.
    from: Option<WorkspaceId>,
    /// What its output showed when it opened on a workspace that nobody saw, if it brings that into view.
    follows: Option<WorkspaceId>,
}

/// Where a window opens.
#[derive(PartialEq)]
pub(crate) enum Opens {
    InFront,
    /// In front, and it brings its workspace into view.
    Follow,
    /// Behind for as long as the user is busy, as [`State::waits_for_front`] sees to. With the app that called it, and
    /// whether it then brings its workspace into view.
    Later(Option<App>, bool),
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
    app: App,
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
    /// Its process began since anything else was used, for whatever reason. When the app in use called it or is another
    /// process of the same one, it may open over a fullscreen window of that one.
    Began(Option<App>),
}

/// What is known of the time when the user asked for a window.
enum When {
    Unknown,
    /// Another app was used since.
    Before,
    /// Nothing was. With whether it was this window that they started, and not one before it.
    Now(Right, bool),
}

/// A moment between two presses.
#[derive(Clone, Copy)]
pub(crate) struct Moment {
    presses: u64,
    at: Time,
}

impl Presses {
    /// The last one in another app than this.
    fn beside(&self, app: &App) -> Option<&Press> {
        self.last.as_ref().filter(|press| press.app != *app).or(self.other.as_ref())
    }

    fn add(&mut self, app: App, number: u64, is_enter: bool) {
        let press = Press { app: app.clone(), number, at: process::since_boot(), is_enter };
        if let Some(last) = self.last.replace(press).filter(|last| last.app != app) {
            self.other = Some(last);
        }
    }
}

impl Asked {
    fn used(&mut self, app: App) {
        self.presses += 1;
        // Of two starts the newer one counts until then. After it neither does, but for windows of this app.
        self.newest = None;
        self.all.add(app.clone(), self.presses, false);
        self.rights.retain(|other, _| *other == app);
        let right = self.rights.entry(app).or_insert(Right::Uses);
        if matches!(right, Right::Began(_)) {
            *right = Right::Uses;
        }
    }

    fn is_typing(&self, now: Time) -> bool {
        self.text >= TYPES && self.key.is_some_and(|last| now < last + TYPING)
    }
}

impl State {
    fn app_of_surface(&self, surface: &WlSurface) -> Option<App> {
        let window = self.xdg.window(&root_of(surface));
        Some(App { client: surface.client()?.id(), x11: window.and_then(|window| self.x11_app(window)) })
    }

    pub(crate) fn app_of_window(&self, window: WindowId) -> Option<App> {
        self.app_of_surface(self.xdg.surface(window)?)
    }

    /// The app that a press is in. The bar and the search are none.
    fn app_under(&self, on: Option<&WlSurface>) -> Option<App> {
        self.app_of_surface(on?).filter(|app| !self.is_shell(&app.client))
    }

    /// The process of an app, where that is known.
    fn process_of(&self, app: &App) -> Option<i32> {
        match app.x11 {
            Some(X11App::Process(process)) => process.try_into().ok(),
            Some(X11App::Client(_)) => None,
            None => Some(self.display.backend_handle().get_client_credentials(app.client.clone()).ok()?.pid),
        }
    }

    /// The unit of systemd's that an app is in.
    fn unit_of(&self, app: &App) -> Option<String> {
        if let Some(X11App::Process(process)) = app.x11 {
            return Program::of_process(process).unit;
        }
        let data = self.display.backend_handle().get_client_data(app.client.clone()).ok()?;
        match &data.downcast_ref::<ClientState>()?.kind {
            Kind::App(program) => program.unit.clone(),
            _ => None,
        }
    }

    /// Whether an app opens a window for the first time. Asked once for each window.
    fn is_first_of(&mut self, app: &App) -> bool {
        if let Some(app) = app.x11 {
            return self.is_first_of_x11(app);
        }
        let data = self.display.backend_handle().get_client_data(app.client.clone()).ok();
        let data = data.as_ref().and_then(|data| data.downcast_ref::<ClientState>());
        data.is_some_and(|data| !data.had_window.swap(true, Relaxed))
    }

    /// A key, a button or a finger went down on something.
    pub(crate) fn app_used(&mut self, on: Option<&WlSurface>) {
        let Some(app) = self.app_under(on) else { return };
        self.wm.asked.used(app.clone());
        let used = Some(app);
        self.wm.asked.waiting.retain(|waiting| waiting.own != used);
        let late: Vec<_> = self.wm.asked.waiting.extract_if(.., |waiting| waiting.used != used).collect();
        late.into_iter().for_each(|waiting| self.ask_for_attention(waiting.window));
    }

    /// What went down was a button, a finger, or a key that is no text.
    pub(crate) fn app_acted_on(&mut self, on: Option<&WlSurface>, is_enter: bool) {
        if let Some(app) = self.app_under(on) {
            let number = self.wm.asked.presses;
            self.wm.asked.acts.add(app, number, is_enter);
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
    fn is_unused_since(&self, app: &App, then: Moment) -> bool {
        self.wm.asked.all.beside(app).is_none_or(|press| press.number <= then.presses)
    }

    /// The user started an app then, or something in one that runs, and this is it.
    pub(crate) fn client_started(&mut self, client: ClientId, then: Moment) {
        let app = App::from(client);
        self.wm.asked.rights.insert(app.clone(), Right::Started(then.at));
        self.wm.asked.newest = Some((then.at, app));
    }

    /// These apps heard of a key or a button that the app in use did not. That is no use of any of them, but what they open
    /// now the user asked for.
    pub(crate) fn asked_with_hotkey(&mut self, apps: &[ClientId]) {
        self.typing_ends();
        let started = Right::Started(self.now());
        self.wm.asked.rights.extend(apps.iter().map(|app| (app.clone().into(), started.clone())));
    }

    /// Where a window opens that perhaps has a token. One of the last session is `awaited`: it has its turn among the others
    /// of that, unless it is what the user started, or a game that the app they pressed in last began.
    ///
    /// On a workspace that nobody sees the layout gives no window the focus. Who asked for one there is taken to it. What
    /// begins by itself is not, as at login, unless it is a game: that is heard and takes the whole display.
    pub(crate) fn opens(&mut self, new: &NewWindow, token: Option<&XdgActivationTokenData>, awaited: bool) -> Opens {
        let Some(app) = self.app_of_window(new.id) else { return Opens::InFront };
        let when = self.asked_for(&app, token);
        if let When::Now(right, _) = &when {
            self.wm.asked.rights.insert(app.clone(), right.clone());
            if let Right::Started(then) = right {
                self.wm.asked.newest = Some((*then, app.clone()));
            }
        }
        let is_game = self.xdg.surface(new.id).is_some_and(|root| self.is_game(root));
        // What starts at login can be several processes, the first of which has the focus without a press.
        let is_called = match &when {
            When::Now(Right::Began(Some(by)), _) => {
                self.wm.asked.all.last.as_ref().is_some_and(|press| press.app == *by)
            }
            _ => false,
        };
        if awaited && !(is_game && is_called) {
            let is_started =
                matches!(when, When::Now(_, true)) && self.opens_in_view(new, &app, when) == Opens::InFront;
            return if is_started { Opens::Follow } else { Opens::InFront };
        }
        if self.opens_in_hand(new.id) {
            return Opens::InFront;
        }
        // Where an awaited one goes, `new` does not say.
        if !awaited && new.workspace.is_none_or(|on| !self.is_out_of_sight(on)) {
            return self.opens_in_view(new, &app, when);
        }
        let is_asked = is_called || matches!(when, When::Now(Right::Started(_) | Right::Uses, _));
        let follows = (is_game || is_asked)
            && self.settings.windows.focus_new != FocusNew::Never
            && new.parent.is_none()
            && new.standing.is_listed()
            && new.focus
            && !new.state.minimized
            && !self.is_locked();
        if !follows {
            return Opens::Behind;
        }
        // A game loads for so long that the user has clicked elsewhere since. Out of sight it would only be heard.
        let when = if is_game && matches!(when, When::Before) { When::Unknown } else { when };
        match self.opens_in_view(new, &app, when) {
            Opens::InFront => Opens::Follow,
            Opens::Later(by, _) => Opens::Later(by, true),
            opens => opens,
        }
    }

    /// Where a window opens that is seen at once.
    fn opens_in_view(&self, new: &NewWindow, app: &App, when: When) -> Opens {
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
            let is_started = matches!(when, When::Now(Right::Started(_), _));
            if !is_started && self.app_of_window(parent) != self.app_of_window(used) {
                return Opens::Behind;
            }
        }
        if wanted == FocusNew::Never {
            return Opens::Behind;
        }
        let by = if let When::Now(Right::Began(by), _) = &when { by.clone() } else { None };
        let output = new.output.or_else(|| layout.output_in_use());
        match when {
            When::Now(Right::Started(_), _) => Opens::InFront,
            When::Before => Opens::Behind,
            _ if self.is_over_another(Some(app), by.as_ref(), output) => Opens::Behind,
            When::Now(Right::Uses, _) => Opens::InFront,
            _ if self.wm.asked.is_typing(self.now()) || self.holds_down() => Opens::Later(by, false),
            _ => Opens::InFront,
        }
    }

    /// Whether a button or a finger is down.
    pub(super) fn holds_down(&self) -> bool {
        self.wm.hold.is_some() || self.seats.are_down()
    }

    /// Whether a window on this output would take the place of a fullscreen one in use. Its own does not keep an app from
    /// opening another one, nor what is called in it.
    fn is_over_another(&self, app: Option<&App>, by: Option<&App>, output: Option<OutputId>) -> bool {
        let layout = self.desktop.layout();
        let covers = |window: &&Window| {
            window.state.fullscreen
                && layout.is_visible(window.id)
                && layout.is_over_panel(window.id)
                && (layout.focus() == Some(window.id) || self.window_output(window.id) == output)
        };
        let mut films = layout.all_windows().filter(covers).map(|film| self.app_of_window(film.id));
        films.any(|film| film.is_none() || film.as_ref() != app && film.as_ref() != by)
    }

    /// The workspace that the user is on.
    fn workspace_in_use(&self) -> Option<WorkspaceId> {
        let layout = self.desktop.layout();
        layout.active_workspace(layout.output_in_use()?)
    }

    /// A window opened while the user was busy, as [`Opens::Later`] says.
    pub(crate) fn waits_for_front(&mut self, window: WindowId, by: Option<App>, follows: bool) {
        let shown = self.window_output(window).and_then(|output| self.desktop.layout().active_workspace(output));
        let follows = shown.filter(|_| follows);
        let used = self.desktop.layout().focus().and_then(|used| self.app_of_window(used));
        let (own, from) = (self.app_of_window(window), self.workspace_in_use());
        let on = self.desktop.layout().window(window).map(|window| window.workspace);
        let is_first = self.wm.asked.waiting.is_empty();
        self.wm.asked.waiting.push(Waiting { window, on, own, used, by, from, follows });
        if is_first {
            self.look_at_waiting();
        }
    }

    /// Whether a window waits for the user to rest, which then decides where it goes, and nothing that it asks for itself.
    pub(crate) fn is_waiting(&self, window: WindowId) -> bool {
        self.wm.asked.waiting.iter().any(|waiting| waiting.window == window)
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
        for Waiting { window, on, own, used, by, from, follows } in std::mem::take(&mut self.wm.asked.waiting) {
            let layout = self.desktop.layout();
            // The user can have gone to another window without a press in it, from the dash or with a key.
            let now = layout.focus().map(|focus| self.app_of_window(focus));
            if now.as_ref().is_some_and(|now| *now == own) {
                continue;
            }
            let output = self.window_output(window);
            // Whoever went to another workspace meanwhile stays there, be it on the window's display or on another one.
            let follows = follows.is_some() && output.and_then(|output| layout.active_workspace(output)) == follows;
            let stays = self.workspace_in_use() == from && now.is_none_or(|now| now == used);
            // One that the user minimized or moved meanwhile has the place that they want.
            let is_left = layout.is_shown(window) && layout.window(window).map(|window| window.workspace) == on;
            let comes = stays && is_left && (follows || layout.is_visible(window));
            if comes && !self.is_over_another(own.as_ref(), by.as_ref(), output) {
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

    /// When the user asked for a window of an app that opens now, perhaps with a token.
    fn asked_for(&mut self, app: &App, token: Option<&XdgActivationTokenData>) -> When {
        let is_first = self.is_first_of(app);
        let then = token.and_then(|token| self.token_is_of(token));
        if let Some(then) = then.filter(|then| self.is_unused_since(app, *then)) {
            return self.started(app, then.at, true);
        }
        match self.wm.asked.rights.get(app) {
            Some(Right::Started(then)) => return self.started(app, *then, false),
            Some(right) => return When::Now(right.clone(), false),
            None => {}
        }
        if then.is_some() {
            return When::Before;
        }
        // A process that has had a window did not begin for this one: the portal's next dialog is of another wish.
        let process = self.process_of(app).filter(|_| is_first);
        let new = process::since_boot().saturating_sub(STARTS);
        let Some(process) = process.filter(|process| process::started_since(*process, new)) else {
            return When::Unknown;
        };
        // An app that knows nothing of tokens has the one that it or its parent was started with all the same.
        let token = process::variable(process, "XDG_ACTIVATION_TOKEN").and_then(|token| self.take_token(token));
        if let Some(token) = token
            && let Some(then) = self.token_is_of(&token)
        {
            return if self.is_unused_since(app, then) { self.started(app, then.at, true) } else { When::Before };
        }
        let unit = self.unit_of(app);
        if unit.as_deref().is_some_and(is_services) || process::variable(process, STARTED_BY_THE_BUS).is_some() {
            return When::Unknown;
        }
        // Text only has it wait. What a key called in an editor would else be held back for good by the next letter.
        let last = self.wm.asked.acts.beside(app);
        if last.is_some_and(|press| !process::started_since(process, press.at)) {
            return When::Before;
        }
        let used = self.desktop.layout().focus().and_then(|used| self.app_of_window(used));
        let called = used.filter(|used| {
            let of = self.unit_of(used);
            if unit.as_deref().zip(of.as_deref()).is_some_and(|(unit, of)| are_of_one_app(unit, of)) {
                return true;
            }
            let enter = last.filter(|press| press.is_enter && press.app == *used).map(|press| press.at);
            // Without a unit for each app the parents say what is one. A systemd that adopts what lost its parent is in
            // another unit than that.
            let is_in_unit = |process: i32| Program::of_process(process.cast_unsigned()).unit == unit;
            let is_related = |used| {
                process::descends(process, used) || of == unit && process::have_one_origin(process, used, is_in_unit)
            };
            is_called(unit.as_deref(), process, enter, || self.process_of(used).is_some_and(is_related))
        });
        When::Now(Right::Began(called), false)
    }

    /// The user started an app then, and has used no other since. `is_it` when that was for the window that opens.
    fn started(&mut self, app: &App, then: Time, is_it: bool) -> When {
        let right = Right::Started(then);
        if self.is_outdone(app, then) {
            // Its next window is of the same start.
            self.wm.asked.rights.insert(app.clone(), right);
            return When::Before;
        }
        When::Now(right, is_it)
    }

    /// Whether what the user asked for then can still come in front.
    pub(crate) fn may_come(&self, client: &ClientId, then: Moment) -> bool {
        let app = App::from(client.clone());
        self.is_unused_since(&app, then) && !self.is_outdone(&app, then.at)
    }

    /// Whether the user has started another app after this one, and has it already.
    fn is_outdone(&self, app: &App, then: Time) -> bool {
        self.wm.asked.newest.as_ref().is_some_and(|(newest, of)| then < *newest && of != app)
    }
}

/// Whether a new process is what the app in use called: one that is `related` to it, or that began right after the last press
/// there, if that was Enter. What runs in tmux is no child of the terminal. What starts at login is called by nobody.
fn is_called(unit: Option<&str>, process: i32, enter: Option<Duration>, related: impl FnOnce() -> bool) -> bool {
    let is_entered = |enter| !process::started_since(process, enter + CALLS);
    !unit.is_some_and(is_autostart) && (enter.is_some_and(is_entered) || related())
}

/// Whether two units are of one start of an app, or of one Flatpak, which has a scope for each of its starts.
fn are_of_one_app(unit: &str, other: &str) -> bool {
    let flatpak = |unit: &str| {
        let numbered = unit.strip_prefix("app-flatpak-")?.strip_suffix(".scope")?;
        Some(numbered.rsplit_once('-')?.0.to_owned())
    };
    unit.starts_with("app-") && (unit == other || flatpak(unit).is_some_and(|app| flatpak(other) == Some(app)))
}

/// What the bus says to a program that it starts, unless it has systemd do that.
const STARTED_BY_THE_BUS: &str = "DBUS_STARTER_ADDRESS";

/// Whether the login started it, perhaps long after: systemd's generator names the units of the autostart folders so.
fn is_autostart(unit: &str) -> bool {
    unit.ends_with("@autostart.service")
}

/// Whether it is that of a service, which begins when another program needs it: that says nothing of the user. An app of
/// systemd's has a name for that.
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
        assert!(is_autostart("app-org.example.Mail@autostart.service") && !others.into_iter().any(is_autostart));
    }

    #[test]
    fn enter_calls_what_begins_right_after_it_but_nothing_that_the_login_starts() {
        let process = std::process::id().cast_signed();
        let (now, long_ago) = (Some(process::since_boot()), Some(Duration::ZERO));
        let launched = Some("app-dwerg-foot-12.scope");
        assert!(is_called(launched, process, now, || false));
        assert!(!is_called(launched, process, long_ago, || false) && !is_called(launched, process, None, || false));
        assert!(is_called(launched, process, None, || true));
        assert!(!is_called(Some("app-org.example.Mail@autostart.service"), process, now, || false));
    }

    #[test]
    fn processes_are_of_one_app_by_its_unit_and_not_by_that_of_the_session() {
        let flatpak = "app-flatpak-org.example.Play-12.scope";
        for unit in ["app-dwerg-play@a1.service", "app-play@autostart.service", flatpak] {
            assert!(are_of_one_app(unit, unit), "{unit}");
        }
        assert!(are_of_one_app(flatpak, "app-flatpak-org.example.Play-34.scope"));
        for (unit, other) in [
            (flatpak, "app-flatpak-org.example.Other-12.scope"),
            ("app-dwerg-play@a1.service", "app-dwerg-play@b2.service"),
            ("session-2.scope", "session-2.scope"),
        ] {
            assert!(!are_of_one_app(unit, other), "{unit} {other}");
        }
    }
}
