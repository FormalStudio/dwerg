//! The login screen: the lock's picture with somebody to choose, `dwerg-shell --greeter`. It runs as a user of its own, on the
//! only connection its compositor has, and the compositor ends once it says that somebody is let in.
//!
//! A login is a conversation with greetd in a process of its own ([`crate::lock::login`]), one for each try. greetd starts the
//! session after this program and the compositor have gone.

mod people;
mod sessions;
mod view;

use std::{collections::HashMap, time::Duration};

use dwerg_protocol::client::dwerg_lock_v1::DwergLockV1;
use dwerg_services::{
    apps::App as Desktop,
    clock::{ClockFormat, Ticks, locale},
};
use dwerg_settings::Settings;
use dwerg_ui::gpui::{
    AnyWindowHandle, App, AppContext, Context, DisplayId, Entity, KeyDownEvent, SharedString, Task, px, size,
};

use self::{people::Person, view::Screen};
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
/// How long the compositor can take to end. libwayland throws away what a client said last when it has gone by the time that
/// it is read, so this process may not end sooner by itself.
const GOES: Duration = Duration::from_secs(10);

/// Who logs in.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Who {
    Listed(Person),
    /// Somebody who writes their name first.
    Unlisted,
    /// Somebody who has.
    Named(String),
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
    layout: SharedString,
    screens: HashMap<DisplayId, AnyWindowHandle>,
    /// The display with the prompt. The others have the time only.
    owner: Option<DisplayId>,
    people: Vec<Person>,
    desktops: Vec<Desktop>,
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
    /// The system has said itself what is wrong.
    warned: bool,
    note: Option<SharedString>,
    talk: Option<Talk>,
    /// Says that a check takes long.
    slow: Option<Task<()>>,
    /// Runs out when nobody is there any more.
    alone: Option<Task<()>>,
    /// The compositor's end of it, once there is a surface.
    way: Option<DwergLockV1>,
    /// Somebody is let in, and this process ends.
    over: Option<Task<()>>,
}

/// Shows the login screen on the displays there are, and on those that come later.
pub fn start(cx: &mut App) {
    Look::set(&Settings::default(), cx);
    let region = ClockFormat::of_region(locale(|name| std::env::var(name).ok()));
    let greeter = cx.new(|cx| Greeter {
        format: ClockFormat { date: false, weekday: false, seconds: false, ..region },
        layout: cx.keyboard_layout().name().to_owned().into(),
        screens: HashMap::new(),
        owner: None,
        people: Vec::new(),
        desktops: Vec::new(),
        who: Who::Unlisted,
        prompt: false,
        question: words::USERNAME.into(),
        secret: Secret::default(),
        sent: 0,
        stage: Stage::Rest,
        entered: false,
        warned: false,
        note: None,
        talk: None,
        slow: None,
        alone: None,
        way: None,
        over: None,
    });
    let covered = greeter.clone();
    cx.observe_displays(move |_, cx| cover(&covered, cx)).detach();
    let typed = greeter.clone();
    cx.on_keyboard_layout_change(move |cx| {
        let layout = cx.keyboard_layout().name().to_owned();
        typed.update(cx, |greeter, cx| {
            greeter.layout = layout.into();
            cx.notify();
        });
    })
    .detach();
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
    });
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
    match surface::lock(cx, |_, _| {}) {
        Ok(way) => greeter.update(cx, |greeter, _| greeter.way = Some(way)),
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
                if greeter.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    /// Finds out who can log in, and into what.
    fn look_up(&self, cx: &mut Context<Self>) {
        let read =
            cx.background_spawn(async { (people::everybody(), sessions::installed(|name| std::env::var(name).ok())) });
        cx.spawn(async move |greeter, cx| {
            let (people, desktops) = read.await;
            greeter
                .update(cx, |greeter, cx| {
                    (greeter.people, greeter.desktops) = (people, desktops);
                    // Whoever writes a name already is not interrupted.
                    if greeter.stage == Stage::Rest && greeter.secret.text().is_empty() {
                        greeter.choose_first();
                        if greeter.prompt {
                            greeter.begin(cx);
                        }
                    }
                    cx.notify();
                })
                .ok();
        })
        .detach();
    }

    fn choose_first(&mut self) {
        self.who = self.people.first().cloned().map_or(Who::Unlisted, Who::Listed);
        self.question = if self.who == Who::Unlisted { words::USERNAME } else { words::PASSWORD }.into();
    }

    /// What stands above the entry.
    fn title(&self) -> SharedString {
        match &self.who {
            Who::Listed(person) => person.name.clone().into(),
            Who::Unlisted => words::LOGIN.into(),
            Who::Named(name) => name.clone().into(),
        }
    }

    fn key(&mut self, event: &KeyDownEvent, on: DisplayId, cx: &mut Context<Self>) {
        let (key, modifiers) = (event.keystroke.key.as_str(), event.keystroke.modifiers);
        let woken = !self.prompt;
        self.touched(on, cx);
        self.entered &= key == "enter";
        match key {
            "escape" => return self.leave(cx),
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
        (self.prompt, self.owner) = (true, Some(on));
        self.alone = Some(cx.spawn(async move |greeter, cx| {
            cx.background_executor().timer(LEFT_ALONE).await;
            greeter.update(cx, Self::leave).ok();
        }));
        if self.stage == Stage::Rest && self.who != Who::Unlisted {
            self.begin(cx);
        }
        cx.notify();
    }

    /// Back to the time, and whatever was under way is over. One whose session begins can not be called back.
    fn leave(&mut self, cx: &mut Context<Self>) {
        if self.stage == Stage::Opens {
            return;
        }
        self.secret.clear();
        (self.talk, self.slow, self.alone, self.note) = (None, None, None, None);
        (self.prompt, self.entered, self.stage) = (false, false, Stage::Rest);
        self.choose_first();
        cx.notify();
    }

    /// Begins a try, each in a process of its own: greetd forgets what came before when another one begins.
    fn begin(&mut self, cx: &mut Context<Self>) {
        let login = match &self.who {
            Who::Listed(person) => person.login.clone(),
            Who::Named(name) => name.clone(),
            Who::Unlisted => return,
        };
        let talk = match Talk::login().and_then(|talk| talk.send(&Order::User(login)).map(|()| talk)) {
            Ok(talk) => talk,
            Err(error) => {
                tracing::error!("no process for a login: {error}");
                return cx.quit();
            }
        };
        let listener = talk.listen();
        self.talk = Some(talk);
        (self.stage, self.warned, self.note) = (Stage::Begins, false, None);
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
                (self.warned, self.note) = (false, None);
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
        if !self.warned {
            self.note = None;
        }
    }

    fn hears(&mut self, said: Said, cx: &mut Context<Self>) {
        match said {
            Said::Asks { text, echo } => {
                self.answered();
                let text = text.trim().trim_end_matches([':', '\u{ff1a}']).trim_end();
                self.question = if text.is_empty() { words::PASSWORD.into() } else { text.to_owned().into() };
                self.stage = Stage::Asks { echo };
                if std::mem::take(&mut self.entered) {
                    self.enter(cx);
                }
            }
            Said::Tells(text) | Said::Warns(text) => {
                (self.slow, self.warned, self.note) = (None, true, Some(text.into()));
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
        (self.talk, self.stage, self.entered) = (None, Stage::Rest, false);
        if let Who::Named(_) = self.who {
            // The name can be what was wrong.
            (self.who, self.question) = (Who::Unlisted, words::USERNAME.into());
        }
        if !self.warned {
            self.note = Some(why);
        }
        cx.notify();
    }

    /// Has greetd start the session once this is gone.
    fn open(&mut self, cx: &mut Context<Self>) {
        self.secret.clear();
        self.answered();
        self.stage = Stage::Opens;
        let order = self.desktops.first().map(|desktop| sessions::start(desktop).order());
        match order {
            Some(Ok(order)) => self.send(&order, cx),
            Some(Err(error)) => {
                tracing::error!("no session to open: {error}");
                self.ended(words::NO_SESSION.into(), cx);
            }
            None => self.ended(words::NO_SESSION.into(), cx),
        }
    }

    /// The process ends with the compositor, which has heard of it then.
    fn let_in(&mut self, cx: &mut Context<Self>) {
        let Some(way) = &self.way else {
            tracing::error!("the compositor cannot be told that somebody is let in");
            return cx.quit();
        };
        (self.prompt, self.alone) = (false, None);
        way.unlock();
        surface::wayland_flush(way);
        self.over = Some(cx.spawn(async |_, cx| {
            cx.background_executor().timer(GOES).await;
            tracing::error!("the compositor does not end");
            cx.update(|cx| cx.quit());
        }));
        cx.notify();
    }
}
