//! The login screen: the lock's picture with somebody to choose, `dwerg-shell --greeter`. It runs as a user of its own, on the
//! only connection its compositor has, and the compositor ends once it says that somebody is let in.
//!
//! A login is a conversation with greetd in a process of its own ([`crate::lock::login`]), one for each try. greetd starts the
//! session after this program and the compositor have gone.

mod corner;
mod list;
mod motion;
mod people;
mod reader;
mod sessions;
mod thumb;
mod tip;
mod view;

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use dwerg_curtain::{Access, Last, Login, Order as Word};
use dwerg_protocol::client::dwerg_lock_v1::{self, DwergLockV1, Event as LockEvent};
use dwerg_services::{
    apps::App as Desktop,
    clock::{ClockFormat, Ticks, locale},
    machine::{off::Off, session::open_sessions},
};
use dwerg_settings::{Origin, Settings};
use dwerg_setup::Session as Open;
use dwerg_ui::{
    gpui::{AnyWindowHandle, App, AppContext, Context, DisplayId, Entity, KeyDownEvent, SharedString, Task, px, size},
    style::{Style, StyleOptions},
};
use wayland_client::Proxy;

use self::{list::List, people::Person, view::Screen};
use crate::{
    lock::{
        Secret,
        talk::Talk,
        wire::{Order, Said},
    },
    look::Look,
    surface::{self, Role, SurfaceOptions, open_surface},
    words,
};

/// What was written is gone after so long without a key, and the time comes back.
const LEFT_ALONE: Duration = Duration::from_secs(120);
/// A check that takes longer says so.
const SLOW: Duration = Duration::from_millis(500);
/// How much larger the text is for whoever needs that.
const LARGE: f64 = 1.5;
/// How long the compositor can take to end. libwayland throws away what a client said last when it has gone by the time that
/// it is read, so this process may not end sooner by itself.
const GOES: Duration = Duration::from_secs(10);
/// The machine has not ended when this process is still there after so long.
const ENDS: Duration = Duration::from_secs(60);
/// How often logind is asked who has a desktop before nobody is let into another one, and the time between.
const LOOKS: usize = 3;
const LOOKS_AGAIN: Duration = Duration::from_millis(500);
/// So that the frame with the time alone is seen before the compositor ends: two of 60 Hz.
const LAST: Duration = Duration::from_millis(34);

/// How long the keyboard rests on somebody in the list before their wallpaper comes.
const PREVIEWS: Duration = Duration::from_millis(150);

/// How pam_unix begins to say that a password is too old, and what it says before it asks for a new one. In English always, since
/// greetd never sets a locale.
const EXPIRED: &str = "You are required to change your password immediately";
const CHANGES: &str = "Changing password for ";

/// Who logs in.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Who {
    /// One of several, who is not chosen yet.
    Choosing(List),
    Listed(Person),
    /// Somebody who writes their name first.
    Unlisted,
    /// Somebody who has.
    Named(String),
}

/// A question whether the machine is to end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Asks {
    end: Off,
    /// It did not.
    is_refused: bool,
}

/// How far the login is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    /// It has not begun, or has ended.
    Rest,
    /// It has begun and asked nothing yet.
    Begins,
    /// It waits for the user.
    Asks { echo: bool },
    /// It has an answer and looks at it.
    Looks,
    /// The user is let in, and greetd is told what to start.
    Opens,
}

struct Greeter {
    format: ClockFormat,
    /// The style of the time.
    clock: Style,
    /// The keyboard's layouts, each with its short and its whole name, and the one in use.
    layouts: Vec<[SharedString; 2]>,
    layout: usize,
    screens: HashMap<DisplayId, AnyWindowHandle>,
    /// The display with the prompt. The others have the time only.
    owner: Option<DisplayId>,
    people: Vec<Person>,
    desktops: Vec<Desktop>,
    /// Which of the desktops is opened. A choice is for one login.
    desktop: usize,
    /// The last login, where that is known.
    last: Option<Last>,
    access: Access,
    /// The displays have shown nothing of it yet since the machine started.
    is_boot: bool,
    /// Has the last of these remembered.
    remembers: Option<Task<()>>,
    /// How the machine may be ended from here.
    ends: Vec<Off>,
    asks: Option<Asks>,
    /// The machine ends now, as far as is known.
    ending: Option<Task<()>>,
    /// The message that is read in place of the prompt.
    reads: Option<SharedString>,
    /// Its desktop never showed anything, and the user has not said yet what comes next. Which one it was, if it is still there.
    failed: Option<Option<usize>>,
    who: Who,
    /// Whether the prompt is there and not only the time.
    prompt: bool,
    question: SharedString,
    /// What is written: an answer, or the name of somebody who is not listed.
    secret: Secret,
    /// How long the answer is that is looked at.
    sent: usize,
    stage: Stage,
    /// Enter was pressed before anything was asked.
    entered: bool,
    /// What the system has said itself since the last answer.
    said: String,
    note: Option<SharedString>,
    /// The password was right and is too old, and PAM asks for a new one.
    expired: bool,
    talk: Option<Talk>,
    /// Says that a check takes long.
    slow: Option<Task<()>>,
    /// Runs out when nobody is there any more.
    alone: Option<Task<()>>,
    /// The compositor's end of it, once there is a surface.
    way: Option<DwergLockV1>,
    /// Whose wallpaper the compositor was told to show, and the one that is next in the list.
    shown: Option<u32>,
    previews: Option<(u32, Task<()>)>,
    /// The desktops that are open behind this one, as far as was last known.
    open: Vec<Open>,
    /// It is there for a second user, beside the login screen that the machine started with, and ends with one login.
    is_beside: bool,
    /// Whoever was let in has this one already, and greetd is told to forget them.
    has_already: Option<Open>,
    /// It goes to one that is open, or looks for it.
    returns: Option<Task<()>>,
    /// Somebody is let in, and this process ends.
    over: Option<Task<()>>,
}

/// Shows the login screen on the displays there are, and on those that come later.
pub fn start(cx: &mut App) {
    // Not later, since nothing may change its size once it is seen.
    let known = dwerg_curtain::known(&dwerg_curtain::socket()).unwrap_or_else(|error| {
        tracing::warn!("nobody knows who logged in last: {error}");
        dwerg_curtain::Known::default()
    });
    Look::set(&settings(known.access), cx);
    let set = |name| std::env::var(name).ok().filter(|value| !value.is_empty());
    let region = set("LC_ALL").or_else(|| set("LC_TIME")).or_else(|| set("LANG"));
    let greeter = cx.new(|_| Greeter {
        format: format(&region.unwrap_or_default(), None),
        clock: clock("", 1.),
        layouts: Vec::new(),
        layout: 0,
        screens: HashMap::new(),
        owner: None,
        people: Vec::new(),
        desktops: Vec::new(),
        desktop: 0,
        last: known.last,
        access: known.access,
        is_boot: known.is_boot,
        remembers: None,
        ends: Vec::new(),
        asks: None,
        ending: None,
        reads: None,
        failed: None,
        who: Who::Unlisted,
        prompt: false,
        question: words::USERNAME.into(),
        secret: Secret::default(),
        sent: 0,
        stage: Stage::Rest,
        entered: false,
        said: String::new(),
        note: None,
        expired: false,
        talk: None,
        slow: None,
        alone: None,
        way: None,
        shown: None,
        previews: None,
        open: Vec::new(),
        is_beside: dwerg_curtain::is_beside(),
        has_already: None,
        returns: None,
        over: None,
    });
    cx.observe(&greeter, |greeter, cx| greeter.update(cx, Greeter::shows)).detach();
    let covered = greeter.clone();
    cx.observe_displays(move |_, cx| cover(&covered, cx)).detach();
    let ends = greeter.clone();
    cx.on_window_closed(move |cx, _| {
        if ends.read(cx).over.is_some() && cx.windows().is_empty() {
            cx.quit();
        }
    })
    .detach();
    cover(&greeter, cx);
    greeter.update(cx, |greeter, cx| {
        Greeter::tick(cx);
        greeter.look_up(cx);
        Greeter::look_at_ends(cx);
    });
}

/// The style of the time in this font, or the usual one where it has no name, with text of this size.
fn clock(font: &str, text_scale: f32) -> Style {
    let usual = StyleOptions::default();
    let font = if font.is_empty() { usual.font.clone() } else { font.to_owned().into() };
    Style::new(&StyleOptions { dark: true, font, text_scale, ..usual })
}

/// The clock as somebody has it. The date is a line of its own.
fn format(region: &str, is_24_hours: Option<bool>) -> ClockFormat {
    let of_region = ClockFormat::of_region(locale(|name| (name == "LC_ALL").then(|| region.into())));
    let hours_24 = is_24_hours.unwrap_or(of_region.hours_24);
    ClockFormat { hours_24, date: false, weekday: false, seconds: false, ..of_region }
}

/// What the look of this program is made from.
fn settings(access: Access) -> Settings {
    let scale = if access.large_text { LARGE } else { 1. };
    let text = format!("fonts.scale = {scale:?}\nmotion.reduced = {}", access.reduced_motion);
    let (settings, mistakes) = Settings::from_layers([(Origin::User, text)], &Settings::default());
    for mistake in mistakes {
        tracing::error!("{mistake}");
    }
    settings
}

/// Gives every display its screen.
fn cover(greeter: &Entity<Greeter>, cx: &mut App) {
    let displays: Vec<_> = cx.displays().iter().map(|display| display.id()).collect();
    greeter.update(cx, |greeter, cx| {
        greeter.screens.retain(|display, _| displays.contains(display));
        greeter.owner = greeter.owner.filter(|owner| displays.contains(owner)).or(displays.first().copied());
        cx.notify();
    });
    for display in displays {
        if greeter.read(cx).screens.contains_key(&display) {
            continue;
        }
        let options =
            SurfaceOptions { role: Role::Lock, name: "".into(), display: Some(display), size: size(px(0.), px(0.)) };
        let shown = greeter.clone();
        match open_surface(cx, options, |_, _| {}, |window, cx| Screen::new(shown, display, window, cx)) {
            Ok(surface) => {
                greeter.update(cx, |greeter, _| greeter.screens.insert(display, surface.window()));
            }
            Err(error) => {
                // The compositor starts another process that may do better.
                tracing::error!("no login screen on a display: {error:#}");
                return cx.quit();
            }
        }
    }
    if greeter.read(cx).way.is_some() || greeter.read(cx).screens.is_empty() {
        return;
    }
    let hears = greeter.clone();
    match surface::lock(cx, move |event, cx| hears.update(cx, |greeter, cx| greeter.told(event, cx))) {
        Ok(way) => greeter.update(cx, |greeter, cx| {
            greeter.way = Some(way);
            greeter.shows(cx);
        }),
        Err(error) => {
            tracing::error!("nobody can be let in: {error:#}");
            cx.quit();
        }
    }
}

impl Greeter {
    /// Draws the time when it is another one.
    fn tick(cx: &mut Context<Self>) {
        cx.spawn(async move |greeter, cx| {
            let ticks = match Ticks::new() {
                Ok(ticks) => ticks,
                Err(error) => return tracing::error!("the clock stands still: {error}"),
            };
            loop {
                if let Err(error) = ticks.next(false).await {
                    return tracing::error!("the clock stands still: {error}");
                }
                // Who else is logged in decides how the machine may be ended.
                let minute = |_: &mut Self, cx: &mut Context<Self>| {
                    Self::look_at_ends(cx);
                    Self::look_at_open(cx);
                    cx.notify();
                };
                if greeter.update(cx, minute).is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    /// Finds out who can log in, and into what.
    fn look_up(&self, cx: &mut Context<Self>) {
        let read = cx.background_spawn(async {
            (
                people::with_looks(people::everybody(), &dwerg_curtain::socket()),
                sessions::installed(|name| std::env::var(name).ok()),
                async_io::block_on(open_sessions()),
            )
        });
        cx.spawn(async move |greeter, cx| {
            let (people, desktops, open) = read.await;
            greeter
                .update(cx, |greeter, cx| {
                    (greeter.people, greeter.desktops) = (people, desktops);
                    greeter.open = open.unwrap_or_default();
                    // Whoever writes a name already is not interrupted.
                    if greeter.stage == Stage::Rest && greeter.secret.text().is_empty() {
                        greeter.choose_first();
                        greeter.look_at_last();
                        if greeter.is_beside && !greeter.prompt {
                            // Somebody has just asked for it.
                            greeter.prompt = true;
                            greeter.stays(cx);
                        }
                        if greeter.prompt && greeter.failed.is_none() {
                            greeter.begin(cx);
                        }
                    }
                    cx.notify();
                })
                .ok();
        })
        .detach();
    }

    /// Finds out who has a desktop open.
    fn look_at_open(cx: &mut Context<Self>) {
        let read = cx.background_spawn(open_sessions());
        cx.spawn(async move |greeter, cx| {
            // Without an answer what was known before still counts.
            let Ok(open) = read.await else { return };
            greeter.update(cx, |greeter, cx| greeter.has_open(open, cx)).ok();
        })
        .detach();
    }

    fn has_open(&mut self, open: Vec<Open>, cx: &mut Context<Self>) {
        if self.open == open || !self.can_leave() || self.returns.is_some() {
            return;
        }
        self.open = open;
        if self.failed.is_some() || !self.secret.text().is_empty() {
            return;
        }
        match &self.who {
            _ if !self.prompt => self.choose_first(),
            // The first key can have begun a login for them before this was known.
            Who::Listed(person) if self.of(&person.login).is_some() && self.stage != Stage::Looks => self.switch(cx),
            _ => {}
        }
        cx.notify();
    }

    /// The desktop that somebody has open.
    fn of(&self, login: &str) -> Option<&Open> {
        self.open.iter().find(|open| open.login == login)
    }

    /// Goes to a desktop that is open. One that is locked asks there who it is.
    fn return_to(&mut self, open: Open, cx: &mut Context<Self>) {
        let goes = cx.background_spawn(sessions::return_to(open.clone()));
        self.returns = Some(cx.spawn(async move |greeter, cx| {
            let gone = goes.await;
            greeter
                .update(cx, |greeter, cx| {
                    greeter.returns = None;
                    let was_let_in = std::mem::replace(&mut greeter.stage, Stage::Rest) == Stage::Opens;
                    match gone {
                        Ok(()) if greeter.is_beside => greeter.ends_with(None, cx),
                        Ok(()) => greeter.leave(cx),
                        Err(error) => {
                            tracing::error!("a session that is open does not come: {error}");
                            greeter.open.retain(|other| *other != open);
                            if was_let_in {
                                greeter.ended(words::NO_SESSION.into(), cx);
                            } else {
                                greeter.begin(cx);
                            }
                        }
                    }
                    cx.notify();
                })
                .ok();
        }));
    }

    /// The compositor says something.
    fn told(&mut self, event: LockEvent, cx: &mut Context<Self>) {
        match event {
            LockEvent::Layout { index, short_name, name } => {
                self.layouts.truncate(index as usize);
                self.layouts.push([short_name.into(), name.into()]);
            }
            LockEvent::ActiveLayout { index } => self.layout = index as usize,
            _ => return,
        }
        cx.notify();
    }

    /// Types with another layout.
    fn types_with(&self, layout: usize) {
        if let Some(way) = &self.way {
            // The compositor can be older than this program, after an update.
            if way.version() >= dwerg_lock_v1::REQ_SET_LAYOUT_SINCE {
                way.set_layout(layout as u32);
                surface::wayland_flush(way);
            }
        }
    }

    /// Whose wallpaper is to be seen: that of whoever logs in, and in the list that of the one in use. None for the one that is
    /// there.
    fn guest(&self) -> Option<u32> {
        match &self.who {
            Who::Listed(person) => Some(person.id),
            Who::Unlisted | Who::Named(_) => Some(0),
            Who::Choosing(list) => self.people.get(list.at).filter(|_| self.prompt).map(|person| person.id),
        }
    }

    /// Has the wallpaper follow. In the list only once the keyboard rests on somebody, so that nothing flickers past.
    fn shows(&mut self, cx: &mut Context<Self>) {
        let Some(guest) = self.guest() else { return self.previews = None };
        if self.shown == Some(guest) {
            self.previews = None;
        } else if !matches!(self.who, Who::Choosing(_)) {
            self.previews = None;
            self.show(guest);
        } else if self.previews.as_ref().is_none_or(|(of, _)| *of != guest) {
            let waits = cx.spawn(async move |greeter, cx| {
                cx.background_executor().timer(PREVIEWS).await;
                greeter.update(cx, |greeter, _| greeter.show(guest)).ok();
            });
            self.previews = Some((guest, waits));
        }
    }

    fn show(&mut self, guest: u32) {
        let Some(way) = &self.way else { return };
        if way.version() >= dwerg_lock_v1::REQ_SHOW_USER_SINCE {
            way.show_user(guest);
            surface::wayland_flush(way);
        }
        self.shown = Some(guest);
    }

    /// Finds out how the machine may be ended.
    fn look_at_ends(cx: &mut Context<Self>) {
        let read = cx.background_spawn(async {
            let mut ends = Vec::new();
            for end in [Off::Restart, Off::PowerOff] {
                match end.is_allowed().await {
                    Ok(true) => ends.push(end),
                    Ok(false) => {}
                    Err(error) => tracing::warn!("logind does not say whether it does {end:?}: {error}"),
                }
            }
            ends
        });
        cx.spawn(async move |greeter, cx| {
            let ends = read.await;
            greeter
                .update(cx, |greeter, cx| {
                    greeter.ends = ends;
                    cx.notify();
                })
                .ok();
        })
        .detach();
    }

    /// The machine is to end, if the user says so once more.
    fn asks_for(&mut self, end: Off, cx: &mut Context<Self>) {
        if self.can_leave() {
            self.asks = Some(Asks { end, is_refused: false });
            self.stays(cx);
            cx.notify();
        }
    }

    /// Shows all of what the system said.
    fn reads(&mut self, text: SharedString, cx: &mut Context<Self>) {
        self.reads = Some(text);
        self.stays(cx);
        cx.notify();
    }

    fn reads_no_more(&mut self, cx: &mut Context<Self>) {
        self.reads = None;
        cx.notify();
    }

    /// Whether something is in place of the prompt that has to be answered or closed first.
    fn has_modal(&self) -> bool {
        self.asks.is_some() || self.reads.is_some()
    }

    fn asks_no_more(&mut self, cx: &mut Context<Self>) {
        self.asks = None;
        cx.notify();
    }

    /// The user has said so.
    fn end(&mut self, cx: &mut Context<Self>) {
        let Some(asks) = self.asks else { return };
        if self.ending.is_some() {
            return;
        }
        let begun = cx.background_spawn(asks.end.begin());
        self.ending = Some(cx.spawn(async move |greeter, cx| {
            match begun.await {
                Ok(()) => cx.background_executor().timer(ENDS).await,
                Err(error) => tracing::warn!("logind does not do {:?}: {error}", asks.end),
            }
            greeter
                .update(cx, |greeter, cx| {
                    greeter.asks = greeter.asks.map(|asks| Asks { is_refused: true, ..asks });
                    greeter.ending = None;
                    cx.notify();
                })
                .ok();
        }));
        cx.notify();
    }

    /// Is to look like this from now on, also the next time.
    fn looks(&mut self, access: Access, cx: &mut Context<Self>) {
        self.access = access;
        Look::set(&settings(access), cx);
        if self.remembers.is_some() {
            return cx.notify();
        }
        // One after the other, since the last one that is told is what stays.
        self.remembers = Some(cx.spawn(async move |greeter, cx| {
            let mut told = access;
            loop {
                let word = Word::Access(told);
                let tells = cx.background_spawn(async move { dwerg_curtain::tell(&dwerg_curtain::socket(), &word) });
                if let Err(error) = tells.await {
                    tracing::warn!("how this is to look is not remembered: {error}");
                }
                let next = greeter.update(cx, |greeter, _| {
                    let next = Some(greeter.access).filter(|access| *access != told);
                    if next.is_none() {
                        greeter.remembers = None;
                    }
                    next
                });
                let Ok(Some(next)) = next else { return };
                told = next;
            }
        }));
        cx.notify();
    }

    fn choose_first(&mut self) {
        let first = match &self.people[..] {
            [] => Who::Unlisted,
            // Whoever comes to a machine that somebody else uses is most likely not the last one.
            all if !self.open.is_empty() => Who::Choosing(List::new(None, all)),
            [only] => Who::Listed(only.clone()),
            all => {
                let last = self.last.as_ref().map(|last| &last.login.name);
                let last = all.iter().find(|person| Some(&person.login) == last);
                last.map_or_else(|| Who::Choosing(List::new(None, all)), |person| Who::Listed(person.clone()))
            }
        };
        self.is_now(first);
    }

    /// Whether the last desktop came. Only ours says that it did.
    fn look_at_last(&mut self) {
        let Some(last) =
            self.last.as_ref().filter(|last| last.is_unseen && last.login.desktop == dwerg_curtain::DESKTOP)
        else {
            return;
        };
        if self.who != Who::Unlisted && !matches!(&self.who, Who::Listed(person) if person.login == last.login.name) {
            self.is_now(Who::Unlisted);
        }
        self.failed = Some(self.desktops.iter().position(|desktop| desktop.id == dwerg_curtain::DESKTOP));
        self.prompt = true;
    }

    /// What the user wants after a desktop that did not start: this one, or the same again.
    fn begin_again(&mut self, into: Option<usize>, cx: &mut Context<Self>) {
        let Some(failed) = self.failed.take() else { return };
        self.stop();
        self.desktop = into.or(failed).unwrap_or(0);
        self.begin(cx);
        cx.notify();
    }

    fn is_now(&mut self, who: Who) {
        self.question = if who == Who::Unlisted { words::USERNAME } else { words::PASSWORD }.into();
        let theirs = match (&who, &self.last) {
            (Who::Listed(person), Some(last)) => last.desktops.get(&person.login),
            _ => None,
        };
        if let Who::Listed(Person { look: Some(theirs), .. }) = &who {
            self.format = format(&theirs.look.region, theirs.look.is_24_hours);
            if let Some((font, millionths)) = &theirs.look.font {
                self.clock = clock(font, *millionths as f32 / 1e6);
            }
        }
        let desktop = theirs.and_then(|theirs| self.desktops.iter().position(|desktop| desktop.id == *theirs));
        (self.who, self.desktop) = (who, desktop.unwrap_or(0));
    }

    /// A try that was under way is over, and nothing is left of what was written.
    fn stop(&mut self) {
        self.secret.clear();
        (self.talk, self.slow, self.note, self.returns, self.has_already) = (None, None, None, None, None);
        (self.entered, self.expired, self.stage) = (false, false, Stage::Rest);
    }

    /// Whether the user can still go to something else.
    fn can_leave(&self) -> bool {
        self.stage != Stage::Opens
    }

    /// Shows who else there is, or asks for a name where that is nobody.
    fn switch(&mut self, cx: &mut Context<Self>) {
        if !self.can_leave() {
            return;
        }
        self.stop();
        self.failed = None;
        let from = if let Who::Listed(person) = &self.who { Some(person.clone()) } else { None };
        let has_list = self.people.len() > 1 || (!self.people.is_empty() && !self.open.is_empty());
        self.is_now(if has_list { Who::Choosing(List::new(from, &self.people)) } else { Who::Unlisted });
        cx.notify();
    }

    /// Asks for the name of somebody who is not listed.
    fn unlisted(&mut self, cx: &mut Context<Self>) {
        self.stop();
        self.is_now(Who::Unlisted);
        cx.notify();
    }

    fn choose(&mut self, at: usize, cx: &mut Context<Self>) {
        let Some(person) = self.people.get(at).cloned() else { return };
        self.stop();
        self.is_now(Who::Listed(person));
        self.begin(cx);
        cx.notify();
    }

    /// One step back: to the name that was written, to the people, and to the time.
    fn back(&mut self, cx: &mut Context<Self>) {
        if !self.can_leave() {
            return;
        }
        match self.who.clone() {
            Who::Named(name) => {
                self.unlisted(cx);
                self.secret.write(&name);
            }
            Who::Unlisted if !self.people.is_empty() => {
                self.stop();
                self.choose_first();
                if self.stage == Stage::Rest {
                    self.begin(cx);
                }
            }
            Who::Choosing(List { from: Some(person), .. }) => {
                self.is_now(Who::Listed(person));
                self.begin(cx);
            }
            Who::Choosing(_) | Who::Listed(_) | Who::Unlisted => self.leave(cx),
        }
        cx.notify();
    }

    /// Leaves the change of a password that is too old, and asks for the old one again.
    fn cancel(&mut self, cx: &mut Context<Self>) {
        if !self.can_leave() {
            return;
        }
        self.stop();
        self.question = words::PASSWORD.into();
        self.begin(cx);
        cx.notify();
    }

    /// The desktops there are to choose from, and which of them is opened. After one that did not start only the others, if they
    /// are several.
    fn choice(&self) -> Option<(Vec<usize>, Option<usize>)> {
        let others = |but| (0..self.desktops.len()).filter(move |other| Some(*other) != but);
        if let Some(failed) = self.failed {
            let others: Vec<_> = others(failed).collect();
            return (others.len() > 1).then_some((others, None));
        }
        let is_open = matches!(self.stage, Stage::Rest | Stage::Begins | Stage::Asks { .. });
        let asks = !matches!(self.who, Who::Choosing(_));
        (is_open && asks && !self.expired && self.desktops.len() > 1).then(|| {
            // The one that is opened comes first.
            (std::iter::once(self.desktop).chain(others(Some(self.desktop))).collect(), Some(self.desktop))
        })
    }

    /// Shows other people, for a wheel. One notch is three rows.
    fn scroll(&mut self, by: isize, rows: usize, cx: &mut Context<Self>) {
        if let Who::Choosing(list) = &mut self.who {
            list.scroll(by, self.people.len(), rows);
            cx.notify();
        }
    }

    fn open_into(&mut self, desktop: usize, cx: &mut Context<Self>) {
        if self.failed.is_some() {
            return self.begin_again(Some(desktop), cx);
        }
        self.desktop = desktop;
        cx.notify();
    }

    /// What stands above the entry.
    fn title(&self) -> SharedString {
        match &self.who {
            Who::Listed(person) => person.name.clone().into(),
            Who::Unlisted | Who::Choosing(_) => words::LOGIN.into(),
            Who::Named(name) => name.clone().into(),
        }
    }

    /// `rows` of the people are shown on the display.
    fn key(&mut self, event: &KeyDownEvent, on: DisplayId, rows: usize, cx: &mut Context<Self>) {
        let (key, modifiers) = (event.keystroke.key.as_str(), event.keystroke.modifiers);
        let woken = !self.prompt;
        self.touched(on, cx);
        self.entered &= key == "enter";
        if key == "escape" {
            return if woken { self.leave(cx) } else { self.back(cx) };
        }
        if self.failed.is_some() {
            return;
        }
        if let Who::Choosing(list) = &mut self.who {
            let count = self.people.len();
            match key {
                "enter" | "space" if !woken && !event.is_held => {
                    let at = list.at.min(count - 1);
                    return self.choose(at, cx);
                }
                "enter" | "space" => {}
                _ if list.step(key, count, rows) => {}
                _ if modifiers.control || modifiers.alt || modifiers.platform => {}
                _ => {
                    if let Some(text) = &event.keystroke.key_char {
                        list.find(text, Instant::now(), &self.people, rows);
                    }
                }
            }
            return cx.notify();
        }
        match key {
            // One that lies on the key would use up the tries.
            "enter" if !woken && !event.is_held => self.enter(cx),
            "enter" => {}
            _ if matches!(self.stage, Stage::Looks | Stage::Opens) => {}
            "backspace" if modifiers.control => self.secret.clear(),
            "backspace" => self.secret.erase(),
            "u" if modifiers.control => self.secret.clear(),
            _ if modifiers.control || modifiers.alt || modifiers.platform => {}
            _ => {
                if let Some(text) = &event.keystroke.key_char {
                    self.secret.write(text);
                }
            }
        }
        cx.notify();
    }

    /// The prompt is where the keyboard is.
    fn has_keyboard(&mut self, on: DisplayId, cx: &mut Context<Self>) {
        self.owner = Some(on);
        cx.notify();
    }

    /// Somebody is there, so the prompt is.
    fn touched(&mut self, on: DisplayId, cx: &mut Context<Self>) {
        if !self.prompt {
            Self::look_at_open(cx);
        }
        (self.prompt, self.owner, self.is_boot) = (true, Some(on), false);
        self.stays(cx);
        if self.stage == Stage::Rest && self.failed.is_none() {
            self.begin(cx);
        }
        cx.notify();
    }

    /// Goes back to the time once nobody has done anything for a while.
    fn stays(&mut self, cx: &mut Context<Self>) {
        self.alone = Some(cx.spawn(async move |greeter, cx| {
            cx.background_executor().timer(LEFT_ALONE).await;
            greeter.update(cx, Self::leave).ok();
        }));
    }

    /// Back to the time, and whatever was under way is over. One whose session begins can not be called back.
    fn leave(&mut self, cx: &mut Context<Self>) {
        if !self.can_leave() {
            return;
        }
        self.stop();
        (self.prompt, self.alone, self.asks, self.reads) = (false, None, None, None);
        // What went wrong is still there for whoever comes next.
        if self.failed.is_none() {
            self.choose_first();
        }
        cx.notify();
    }

    /// Begins a try, each in a process of its own: greetd forgets what came before when another one begins.
    fn begin(&mut self, cx: &mut Context<Self>) {
        let login = match &self.who {
            Who::Listed(person) => person.login.clone(),
            Who::Named(name) => name.clone(),
            Who::Unlisted | Who::Choosing(_) => return,
        };
        if self.returns.is_some() {
            return;
        }
        if let Some(open) = self.of(&login).filter(|open| open.is_locked).cloned() {
            return self.return_to(open, cx);
        }
        let talk = match Talk::login().and_then(|talk| talk.send(&Order::User(login)).map(|()| talk)) {
            Ok(talk) => talk,
            Err(error) => {
                tracing::error!("no process for a login: {error}");
                return cx.quit();
            }
        };
        let listener = talk.listen();
        self.talk = Some(talk);
        (self.stage, self.expired, self.note) = (Stage::Begins, false, None);
        self.said.clear();
        cx.spawn(async move |greeter, cx| {
            loop {
                let said = listener.next().await;
                let ends = said.is_err();
                let heard = greeter.update(cx, |greeter, cx| {
                    if !greeter.talk.as_ref().is_some_and(|talk| talk.is_heard_by(&listener)) {
                        return false;
                    }
                    match said {
                        Ok(said) => greeter.hears(said, cx),
                        Err(error) => {
                            tracing::error!("the process for a login ended: {error}");
                            greeter.ended(words::LOCK_STOPPED.into(), cx);
                        }
                    }
                    true
                });
                if ends || !heard.unwrap_or(false) {
                    return;
                }
            }
        })
        .detach();
    }

    fn send(&mut self, order: &Order, cx: &mut Context<Self>) {
        let sent = self.talk.as_ref().map(|talk| talk.send(order));
        if let Some(Err(error)) = sent {
            tracing::error!("the process for a login hears nothing: {error}");
            self.ended(words::LOCK_STOPPED.into(), cx);
        }
    }

    /// Enter was pressed.
    fn enter(&mut self, cx: &mut Context<Self>) {
        if self.who == Who::Unlisted {
            let name = self.secret.text().trim().to_owned();
            if name.is_empty() {
                self.note = Some(words::NO_USERNAME.into());
                return;
            }
            self.secret.clear();
            // The desktop is chosen beside the name already.
            (self.who, self.question) = (Who::Named(name), words::PASSWORD.into());
            return self.begin(cx);
        }
        // No try is used up by an entry nobody wrote into.
        if self.secret.text().is_empty() {
            return;
        }
        match self.stage {
            Stage::Asks { .. } => {
                self.stage = Stage::Looks;
                self.sent = self.secret.text().chars().count();
                self.note = None;
                self.said.clear();
                self.slow = Some(cx.spawn(async move |greeter, cx| {
                    cx.background_executor().timer(SLOW).await;
                    greeter
                        .update(cx, |greeter, cx| {
                            greeter.note.get_or_insert_with(|| words::LOGIN_CHECKS.into());
                            cx.notify();
                        })
                        .ok();
                }));
                let answer = Order::Answer(self.secret.take());
                self.send(&answer, cx);
            }
            Stage::Rest | Stage::Begins => self.entered = true,
            Stage::Looks | Stage::Opens => {}
        }
    }

    /// An answer has come to what was sent.
    fn answered(&mut self) {
        self.slow = None;
        if !self.has_said() {
            self.note = None;
        }
    }

    /// Whether the system has said what there is to know, so that nothing else has to be.
    fn has_said(&self) -> bool {
        !self.said.trim().is_empty()
    }

    fn hears(&mut self, said: Said, cx: &mut Context<Self>) {
        // Whatever greetd says to that, nothing of its own begins before this has ended.
        if let Some(open) = self.has_already.take() {
            return self.return_to(open, cx);
        }
        match said {
            Said::Asks { text, echo } => {
                self.answered();
                let text = reader::clean(&text);
                let text = text.trim_end_matches([':', '\u{ff1a}']).trim_end();
                self.question = match text {
                    "" => words::PASSWORD.into(),
                    _ if !self.expired => text.to_owned().into(),
                    "Current password" => words::CURRENT_PASSWORD.into(),
                    "New password" => words::NEW_PASSWORD.into(),
                    "Retype new password" => words::CONFIRM_PASSWORD.into(),
                    _ => text.to_owned().into(),
                };
                self.stage = Stage::Asks { echo };
                if std::mem::take(&mut self.entered) {
                    self.enter(cx);
                }
            }
            Said::Tells(text) if text.starts_with(EXPIRED) => {
                self.answered();
                self.expired = true;
            }
            // Whose it is stands above the entry.
            Said::Tells(text) if self.expired && text.starts_with(CHANGES) => {}
            Said::Tells(text) | Said::Warns(text) => {
                // A module can say one thing in several of them, line by line.
                self.said.push_str(text.strip_suffix('\n').unwrap_or(&text));
                self.said.push('\n');
                let all = reader::clean(&self.said);
                if !all.is_empty() {
                    (self.slow, self.note) = (None, Some(all.into()));
                }
            }
            Said::Waits(_) => {}
            Said::Right if self.stage == Stage::Opens => return self.let_in(cx),
            Said::Right => self.open(cx),
            Said::Wrong => self.ended(words::LOCK_WRONG.into(), cx),
            Said::Unavailable(why) => {
                tracing::error!("no login: {why}");
                let words = if self.stage == Stage::Opens { words::NO_SESSION } else { words::LOCK_STOPPED };
                self.ended(words.into(), cx);
            }
        }
        cx.notify();
    }

    /// A try is over and did not let anybody in. The next key begins another one.
    fn ended(&mut self, why: SharedString, cx: &mut Context<Self>) {
        self.secret.clear();
        self.answered();
        (self.talk, self.stage, self.entered, self.expired) = (None, Stage::Rest, false, false);
        (self.returns, self.has_already) = (None, None);
        if let Who::Named(_) = self.who {
            // The name can be what was wrong.
            (self.who, self.question) = (Who::Unlisted, words::USERNAME.into());
        }
        if !self.has_said() {
            self.note = Some(why);
        }
        cx.notify();
    }

    /// Opens a session for whoever was let in, unless they have one: then that one comes.
    fn open(&mut self, cx: &mut Context<Self>) {
        self.secret.clear();
        self.answered();
        (self.stage, self.asks, self.reads) = (Stage::Opens, None, None);
        self.returns = Some(cx.spawn(async move |greeter, cx| {
            let mut open = cx.background_spawn(open_sessions()).await;
            for _ in 1..LOOKS {
                if open.is_ok() {
                    break;
                }
                cx.background_executor().timer(LOOKS_AGAIN).await;
                open = cx.background_spawn(open_sessions()).await;
            }
            greeter
                .update(cx, |greeter, cx| {
                    greeter.returns = None;
                    // They can have one, and a second one would be refused after the login screen has gone.
                    let Ok(open) = open else { return greeter.ended(words::NO_SESSION.into(), cx) };
                    greeter.open = open;
                    let own = greeter.login_name().and_then(|login| greeter.of(&login)).cloned();
                    if own.is_some() {
                        greeter.has_already = own;
                        greeter.send(&Order::Leave, cx);
                    } else {
                        greeter.start(cx);
                    }
                })
                .ok();
        }));
    }

    /// Has greetd start the session once this is gone.
    fn start(&mut self, cx: &mut Context<Self>) {
        let order = self.desktops.get(self.desktop).map(|desktop| sessions::start(desktop, self.is_beside).order());
        match order {
            Some(Ok(order)) => self.send(&order, cx),
            Some(Err(error)) => {
                tracing::error!("no session to open: {error}");
                self.ended(words::NO_SESSION.into(), cx);
            }
            None => self.ended(words::NO_SESSION.into(), cx),
        }
    }

    fn login_name(&self) -> Option<String> {
        match &self.who {
            Who::Listed(person) => Some(person.login.clone()),
            Who::Named(name) => Some(name.clone()),
            Who::Unlisted | Who::Choosing(_) => None,
        }
    }

    /// Who is let in, and into what.
    fn login(&self) -> Option<Login> {
        let (name, id) = match &self.who {
            Who::Listed(person) => (person.login.clone(), Some(person.id)),
            Who::Named(name) => (name.clone(), None),
            Who::Unlisted | Who::Choosing(_) => return None,
        };
        Some(Login { name, id, desktop: self.desktops.get(self.desktop)?.id.clone() })
    }

    fn let_in(&mut self, cx: &mut Context<Self>) {
        self.ends_with(self.login(), cx);
    }

    /// The process ends with the compositor, which has heard then who was let in, if that is a login of its own.
    fn ends_with(&mut self, login: Option<Login>, cx: &mut Context<Self>) {
        let Some(way) = &self.way else {
            tracing::error!("the compositor cannot be told that somebody is let in");
            return cx.quit();
        };
        (self.prompt, self.alone) = (false, None);
        let way = way.clone();
        let fades = cx.background_executor().timer(motion::LET_IN.duration + LAST);
        self.over = Some(cx.spawn(async move |_, cx| {
            // It has to be known before the session is there, and is waited for only so long.
            if let Some(login) = login {
                let told = cx.background_spawn(async move {
                    let id = login.id.or_else(|| people::number_of(&login.name));
                    dwerg_curtain::tell(&dwerg_curtain::socket(), &Word::Opens(Login { id, ..login }))
                });
                if let Err(error) = told.await {
                    tracing::warn!("this login is not remembered: {error}");
                }
            }
            fades.await;
            way.unlock();
            surface::wayland_flush(&way);
            cx.background_executor().timer(GOES).await;
            tracing::error!("the compositor does not end");
            cx.update(|cx| cx.quit());
        }));
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clock_is_that_of_the_region_unless_somebody_has_said_otherwise() {
        let has_24 = |region: &str, said| format(region, said).hours_24;
        assert_eq!([has_24("es_ES.UTF-8", None), has_24("en_US.UTF-8", None)], [true, false]);
        assert_eq!([has_24("es_ES.UTF-8", Some(false)), has_24("en_US.UTF-8", Some(true))], [false, true]);
    }
}
