//! The lock's screen: the time, and a prompt once somebody touches the machine. It runs in a process of its own,
//! `dwerg-shell --lock`, on the only connection that can unlock the session. That it is locked is the compositor's to know:
//! nothing here can fail in a way that shows a window.
//!
//! A password and a fingerprint are two PAM conversations, each in a process of its own ([`pam`]) that is started once in a
//! lock. The one for the password begins when somebody wants to write one, and the reader waits for a finger all the time.

mod pam;
mod secret;
mod talk;
mod view;
mod wire;

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use dwerg_services::clock::{ClockFormat, Ticks, locale};
use dwerg_settings::{Hours, Settings};
use dwerg_ui::gpui::{
    AnyWindowHandle, App, AppContext, Context, DisplayId, Entity, KeyDownEvent, SharedString, Task, px, size,
};

pub use self::pam::{Proof, keep_private, serve};
use self::{
    secret::Secret,
    talk::Talk,
    view::Screen,
    wire::{Order, Said},
};
use crate::{
    look::Look,
    surface::{self, Role, SurfaceOptions, open_surface},
    words,
};

/// The time comes back after so long without a key, and what was written is gone.
const LEFT_ALONE: Duration = Duration::from_secs(120);
/// How long PAM can look at an answer before Escape ends it. Sooner, that would be the way around the wait after a wrong one,
/// and around what counts the tries.
const HANGS: Duration = Duration::from_secs(10);
/// How much longer than PAM's own wait it is waited for.
const LATE: Duration = Duration::from_secs(1);
/// For how many milliseconds no try may begin, from the compositor: one can have been under way when the last process ended.
const WAIT: &str = "DWERG_LOCK_WAIT";
/// The reader of a lock that was ended just now can still be taken, so it is asked once more after this.
const READER: Duration = Duration::from_secs(2);

/// How far the conversation about the password is.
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
}

/// Something to know under the entry.
#[derive(Clone, Debug, Default)]
struct Notes {
    /// Of the password.
    password: Option<SharedString>,
    /// Of the reader.
    finger: Option<SharedString>,
}

/// The lock, which the screens of all displays show.
struct Lock {
    format: ClockFormat,
    /// Who has to prove that it is them.
    user: SharedString,
    layout: SharedString,
    screens: HashMap<DisplayId, AnyWindowHandle>,
    /// Whether the prompt is there and not only the time.
    prompt: bool,
    /// What PAM asks for.
    question: SharedString,
    secret: Secret,
    stage: Stage,
    /// Enter was pressed before PAM had asked.
    entered: bool,
    /// PAM has said itself what is wrong.
    warned: bool,
    notes: Notes,
    password: Option<Talk>,
    /// Until when PAM may look at the answer it has.
    looks_until: Instant,
    /// The one that looked at an answer when the user left it.
    left: Option<Talk>,
    /// While this is there no try begins. It ends the one that was left when that hangs.
    patience: Option<Task<()>>,
    finger: Option<Talk>,
    /// Runs out when nobody is there any more.
    alone: Option<Task<()>>,
}

/// Shows the lock on the displays there are, and on those that come later.
pub fn start(settings: &Settings, cx: &mut App) {
    Look::set(settings, cx);
    let region = ClockFormat::of_region(locale(|name| std::env::var(name).ok()));
    let hours_24 = settings.clock.format.map_or(region.hours_24, |hours| hours == Hours::Day);
    let lock = cx.new(|cx| Lock {
        format: ClockFormat { hours_24, date: false, weekday: false, seconds: false, ..region },
        user: pam::user().map_or_else(SharedString::default, |(_, shown)| shown.into()),
        layout: cx.keyboard_layout().name().to_owned().into(),
        screens: HashMap::new(),
        prompt: false,
        question: words::PASSWORD.into(),
        secret: Secret::default(),
        stage: Stage::Rest,
        entered: false,
        warned: false,
        notes: Notes::default(),
        password: None,
        looks_until: Instant::now(),
        left: None,
        patience: None,
        finger: None,
        alone: None,
    });
    let covered = lock.clone();
    cx.observe_displays(move |_, cx| cover(&covered, cx)).detach();
    let typed = lock.clone();
    cx.on_keyboard_layout_change(move |cx| {
        let layout = cx.keyboard_layout().name().to_owned();
        typed.update(cx, |lock, cx| {
            lock.layout = layout.into();
            cx.notify();
        });
    })
    .detach();
    cover(&lock, cx);
    let wait =
        std::env::var(WAIT).ok().and_then(|wait| wait.parse().ok()).map_or(Duration::ZERO, Duration::from_millis);
    lock.update(cx, |lock, cx| {
        if !wait.is_zero() {
            lock.be_patient(wait, cx);
        }
        lock.tick(cx);
        lock.read_finger(true, cx);
    });
}

/// Gives every display its screen.
fn cover(lock: &Entity<Lock>, cx: &mut App) {
    let displays: Vec<_> = cx.displays().iter().map(|display| display.id()).collect();
    lock.update(cx, |lock, _| lock.screens.retain(|display, _| displays.contains(display)));
    for display in displays {
        if lock.read(cx).screens.contains_key(&display) {
            continue;
        }
        let options = SurfaceOptions { role: Role::Lock, name: "", display: Some(display), size: size(px(0.), px(0.)) };
        let shown = lock.clone();
        match open_surface(cx, options, |_, _| {}, |window, cx| Screen::new(shown, window, cx)) {
            Ok(surface) => {
                lock.update(cx, |lock, _| lock.screens.insert(display, surface.window()));
            }
            Err(error) => {
                // Black is there without it, and the compositor starts another process that may do better.
                tracing::error!("no lock on a display: {error:#}");
                cx.quit();
            }
        }
    }
}

impl Lock {
    /// Draws the time when it is another one.
    fn tick(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |lock, cx| {
            let ticks = match Ticks::new() {
                Ok(ticks) => ticks,
                Err(error) => return tracing::error!("the clock stands still: {error}"),
            };
            loop {
                if let Err(error) = ticks.next(false).await {
                    return tracing::error!("the clock stands still: {error}");
                }
                if lock.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    /// A key went down in any of the screens.
    fn key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let (key, modifiers) = (event.keystroke.key.as_str(), event.keystroke.modifiers);
        let woken = !self.prompt;
        self.touched(cx);
        match key {
            "escape" => return self.leave(cx),
            // One that lies on the key would use up the tries.
            "enter" if !woken && !event.is_held => self.enter(cx),
            "enter" => {}
            _ if self.stage == Stage::Looks => {}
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

    /// Somebody is there, so the prompt is, and PAM is asked what it wants to know.
    fn touched(&mut self, cx: &mut Context<Self>) {
        self.prompt = true;
        self.alone = Some(cx.spawn(async move |lock, cx| {
            cx.background_executor().timer(LEFT_ALONE).await;
            lock.update(cx, Self::leave).ok();
        }));
        if self.stage == Stage::Rest {
            self.begin(cx);
        }
        cx.notify();
    }

    /// Back to the time. A conversation that hangs ends some time after it, so that the next one can begin.
    fn leave(&mut self, cx: &mut Context<Self>) {
        self.secret.clear();
        match self.stage {
            Stage::Begins => {
                self.password = None;
                self.stage = Stage::Rest;
            }
            Stage::Looks => {
                self.left = self.password.take();
                self.stage = Stage::Rest;
                self.be_patient(self.looks_until.saturating_duration_since(Instant::now()), cx);
            }
            Stage::Rest | Stage::Asks { .. } => {}
        }
        (self.prompt, self.entered, self.alone) = (false, false, None);
        self.notes.password = None;
        cx.notify();
    }

    /// Lets no try begin for so long, or until the one that was given up is done.
    fn be_patient(&mut self, wait: Duration, cx: &mut Context<Self>) {
        self.patience = Some(cx.spawn(async move |lock, cx| {
            cx.background_executor().timer(wait).await;
            lock.update(cx, |lock, cx| lock.left_ended(cx)).ok();
        }));
    }

    /// PAM has so long for the answer, and so has the next process if this one ends.
    fn looks_for(&mut self, time: Duration, named: bool, cx: &mut Context<Self>) {
        self.looks_until = Instant::now() + time;
        if self.left.is_some() {
            self.be_patient(time, cx);
        }
        if let Err(error) = surface::trying(time, named, cx) {
            tracing::error!("the compositor does not hear of a try: {error:#}");
        }
    }

    /// The one that was given up is done, or never will be. What was written since then is for the next.
    fn left_ended(&mut self, cx: &mut Context<Self>) {
        (self.left, self.patience) = (None, None);
        if self.stage == Stage::Begins {
            self.begin(cx);
        }
        cx.notify();
    }

    /// Begins a try, in the process there is.
    fn begin(&mut self, cx: &mut Context<Self>) {
        if self.patience.is_some() {
            self.stage = Stage::Begins;
            return;
        }
        if self.password.is_none() {
            let talk = match Talk::start(Proof::Password) {
                Ok(talk) => talk,
                Err(error) => {
                    tracing::error!("no process for a password: {error}");
                    return self.stopped(cx);
                }
            };
            let listener = talk.listen();
            cx.spawn(async move |lock, cx| {
                loop {
                    let said = listener.next().await;
                    let ends = said.is_err();
                    let heard = lock.update(cx, |lock, cx| {
                        let is = |talk: &Option<Talk>| talk.as_ref().is_some_and(|talk| talk.is_heard_by(&listener));
                        if is(&lock.left) {
                            // Of one that was given up only the end counts, also when it was right.
                            match said {
                                Ok(Said::Asks { .. } | Said::Tells(_) | Said::Warns(_)) => return true,
                                Ok(Said::Waits(time)) => {
                                    lock.looks_for(time + LATE, true, cx);
                                    return true;
                                }
                                _ => {
                                    lock.looks_for(Duration::ZERO, false, cx);
                                    lock.left_ended(cx);
                                    return false;
                                }
                            }
                        }
                        let current = is(&lock.password);
                        match said {
                            _ if !current => return false,
                            Ok(said) => lock.password_said(said, cx),
                            Err(error) => {
                                tracing::error!("the process for a password ended: {error}");
                                lock.stopped(cx);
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
            self.password = Some(talk);
        }
        (self.stage, self.warned, self.notes.password) = (Stage::Begins, false, None);
        self.send(&Order::Begin, cx);
    }

    fn send(&mut self, order: &Order, cx: &mut Context<Self>) {
        let sent = self.password.as_ref().map(|talk| talk.send(order));
        if let Some(Err(error)) = sent {
            tracing::error!("the process for a password hears nothing: {error}");
            self.stopped(cx);
        }
    }

    /// The process is no use any more. The next key starts another one.
    fn stopped(&mut self, cx: &mut Context<Self>) {
        self.password = None;
        self.ended(words::LOCK_STOPPED.into(), cx);
    }

    /// A try is over and did not let anybody in.
    fn ended(&mut self, why: SharedString, cx: &mut Context<Self>) {
        self.secret.clear();
        if self.stage == Stage::Looks {
            self.looks_for(Duration::ZERO, false, cx);
        }
        (self.stage, self.entered) = (Stage::Rest, false);
        if !self.warned {
            self.notes.password = Some(why);
        }
        cx.notify();
    }

    /// Enter was pressed.
    fn enter(&mut self, cx: &mut Context<Self>) {
        // No try is used up by an entry nobody wrote into.
        if self.secret.text().is_empty() {
            return;
        }
        match self.stage {
            Stage::Asks { .. } => {
                self.stage = Stage::Looks;
                self.looks_for(HANGS, false, cx);
                let answer = Order::Answer(self.secret.take());
                self.send(&answer, cx);
            }
            Stage::Rest | Stage::Begins => self.entered = true,
            Stage::Looks => {}
        }
    }

    fn password_said(&mut self, said: Said, cx: &mut Context<Self>) {
        match said {
            Said::Asks { text, echo } => {
                let text = text.trim().trim_end_matches([':', '\u{ff1a}']).trim_end();
                self.question = if text.is_empty() { words::PASSWORD.into() } else { text.to_owned().into() };
                self.stage = Stage::Asks { echo };
                if std::mem::take(&mut self.entered) {
                    self.enter(cx);
                }
            }
            Said::Tells(text) => {
                self.notes.password = Some(text.into());
                // What comes after the answer is about it.
                self.warned |= self.stage == Stage::Looks;
            }
            Said::Warns(text) => {
                self.notes.password = Some(text.into());
                self.warned = true;
            }
            Said::Waits(time) => self.looks_for(time + LATE, true, cx),
            Said::Right => return self.unlock(cx),
            Said::Wrong => self.ended(words::LOCK_WRONG.into(), cx),
            Said::Unavailable(why) => self.ended(why.into(), cx),
        }
        cx.notify();
    }

    /// Has the reader wait for a finger. It gets no more than the one conversation, which has as many tries as its service
    /// allows.
    fn read_finger(&mut self, again: bool, cx: &mut Context<Self>) {
        self.finger = None;
        let talk = Talk::start(Proof::Fingerprint).and_then(|talk| talk.send(&Order::Begin).map(|()| talk));
        let talk = match talk {
            Ok(talk) => talk,
            Err(error) => return tracing::error!("no process for a fingerprint: {error}"),
        };
        let listener = talk.listen();
        self.finger = Some(talk);
        cx.spawn(async move |lock, cx| {
            let mut said = Vec::new();
            loop {
                let next = listener.next().await;
                let Ok(next) = next else {
                    tracing::error!("the process for a fingerprint ended");
                    return drop(lock.update(cx, |lock, cx| lock.finger_ended(None, cx)));
                };
                if let Said::Unavailable(why) = &next {
                    tracing::info!("no fingerprint: {why}");
                    if again && said.is_empty() {
                        cx.background_executor().timer(READER).await;
                        lock.update(cx, |lock, cx| lock.read_finger(false, cx)).ok();
                    } else {
                        lock.update(cx, |lock, cx| lock.finger_ended(None, cx)).ok();
                    }
                    return;
                }
                let goes_on = lock.update(cx, |lock, cx| lock.finger_said(&next, cx));
                if !goes_on.unwrap_or(false) {
                    return;
                }
                said.push(next);
            }
        })
        .detach();
    }

    /// False when that was the last of it.
    fn finger_said(&mut self, said: &Said, cx: &mut Context<Self>) -> bool {
        match said {
            Said::Tells(text) | Said::Warns(text) => {
                self.notes.finger = Some(text.clone().into());
                cx.notify();
                true
            }
            Said::Right => {
                self.unlock(cx);
                false
            }
            Said::Waits(_) => true,
            // A reader has no questions.
            Said::Asks { .. } | Said::Wrong | Said::Unavailable(_) => {
                self.finger_ended(Some(words::FINGER_WRONG.into()), cx);
                false
            }
        }
    }

    fn finger_ended(&mut self, why: Option<SharedString>, cx: &mut Context<Self>) {
        self.finger = None;
        self.notes.finger = why;
        cx.notify();
    }

    /// It is the user.
    fn unlock(&mut self, cx: &mut Context<Self>) {
        if let Err(error) = surface::unlock(cx) {
            tracing::error!("the session stays locked: {error:#}");
        }
        (self.password, self.finger) = (None, None);
        cx.quit();
    }
}
