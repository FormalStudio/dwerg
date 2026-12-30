//! The lock's screen: the time, and a prompt once somebody touches the machine. It runs in a process of its own,
//! `dwerg-shell --lock`, on the only connection that can unlock the session. That it is locked is the compositor's to know:
//! nothing here can fail in a way that shows a window.
//!
//! A password and a fingerprint are two PAM conversations, each in a process of its own ([`pam`]) that is started once in a
//! lock. The one for the password begins when somebody wants to write one, and the reader waits for a finger all the time.

pub mod login;
mod pam;
mod secret;
pub(crate) mod talk;
pub(crate) mod view;
pub(crate) mod wire;

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use dwerg_protocol::client::dwerg_lock_v1::{DwergLockV1, Event as LockEvent};
use dwerg_services::{
    bus::name_of,
    clock::{ClockFormat, Ticks, locale},
    fingerprint::{self, Heard},
};
use dwerg_settings::{Hours, Settings};
use dwerg_ui::{
    fingerprint::{Fingerprint, Kind},
    gpui::{AnyWindowHandle, App, AppContext, Context, DisplayId, Entity, KeyDownEvent, SharedString, Task, px, size},
};

pub use self::pam::{Proof, keep_private, serve};
pub(crate) use self::{
    pam::{Private, own_id, user},
    secret::Secret,
    wire::Said,
};
use self::{talk::Talk, view::Screen, wire::Order};
use crate::{
    look::Look,
    reader::Reading,
    surface::{self, Role, SurfaceOptions, open_surface},
    words,
};

/// The time comes back after so long without a key, and what was written is gone.
const LEFT_ALONE: Duration = Duration::from_secs(120);
/// How long PAM can look at an answer before Escape ends it. Sooner, that would be the way around the wait after a wrong one,
/// and around what counts the tries. `pam_aurora_touchid` can take 10 s after a right one.
const HANGS: Duration = Duration::from_secs(11);
/// How much longer than PAM's own wait it is waited for.
const LATE: Duration = Duration::from_secs(1);
/// A wait of up to this long is over before anybody has read of it.
const SHORT: Duration = Duration::from_secs(3);
/// How long the compositor can take to end the lock. libwayland throws away what a client said last when it has gone by the
/// time that it is read, so this process may not end sooner by itself.
const GOES: Duration = Duration::from_secs(10);
/// For how many milliseconds no try may begin, from the compositor: what is left of the wait from before this process.
const WAIT: &str = "DWERG_LOCK_WAIT";
/// The reader of a lock that was ended just now can still be taken, so it is asked once more after this.
const READER: Duration = Duration::from_secs(2);
/// How long fprintd may take to name the reader before it is called by what every reader is.
const NAME: Duration = Duration::from_secs(1);

/// How far the conversation about the password is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    /// It has not begun, or has ended.
    Rest,
    /// A previous try or its wait must end before Begin can be sent.
    Pending,
    /// It has begun and asked nothing yet.
    Begins,
    /// It waits for the user.
    Asks { echo: bool },
    /// It has an answer and looks at it.
    Looks,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Switch {
    Hidden,
    Ready,
    Busy,
    Failed,
}

/// The lock, which the screens of all displays show.
struct Lock {
    switch: Switch,
    users: Option<Task<()>>,
    keyboard: dwerg_settings::Keyboard,
    on_screen: bool,
    live: dwerg_services::live::Rows,
    live_tick: Option<Task<()>>,
    live_seen: std::collections::HashSet<DisplayId>,
    picture: Option<dwerg_services::clock::Moment>,
    logging_out: bool,
    format: ClockFormat,
    /// Who has to prove that it is them.
    user: SharedString,
    profile: Option<crate::face::Profile>,
    layout: SharedString,
    /// A program is given pictures of it.
    seen: bool,
    screens: HashMap<DisplayId, AnyWindowHandle>,
    /// Whether the prompt is there and not only the time.
    prompt: bool,
    /// Repeats of the Space that brought up the prompt are still part of that press.
    waking_space: bool,
    /// Caps Lock is on. Only the window that has the keyboard hears of it, and every display says it.
    caps: bool,
    /// What PAM asks for.
    question: SharedString,
    secret: Secret,
    /// How long the answer is that PAM has.
    sent: usize,
    stage: Stage,
    /// Enter was pressed before PAM had asked.
    entered: bool,
    /// PAM has said itself what is wrong.
    warned: bool,
    /// Something to know of the password.
    note: Option<SharedString>,
    password: Option<Talk>,
    /// Until when PAM may look at the answer it has.
    looks_until: Instant,
    /// The one that looked at an answer when the user left it, and what ends it when it hangs. No other try begins before.
    left: Option<(Talk, Task<()>)>,
    /// No try begins while this is there: a wrong one has the next wait for as long as the compositor says.
    waits: Option<Task<()>>,
    /// Until when the user is told to wait, and what counts that down.
    told: Option<(Instant, Task<()>)>,
    /// Whether the user lets a finger unlock it.
    takes_fingers: bool,
    finger: Option<Talk>,
    reading: Reading,
    /// What it is called, once that is known. Nothing is said of it before.
    kind: Option<Kind>,
    /// Hears of the reader from fprintd.
    follows: Option<Task<()>>,
    sign: Fingerprint,
    /// The reader is to wait for a finger once no try has to wait.
    due: bool,
    /// The compositor's end of it, once there is a surface.
    way: Option<DwergLockV1>,
    /// It is the user, and this process ends.
    over: Option<Task<()>>,
    /// Runs out when nobody is there any more.
    alone: Option<Task<()>>,
}

/// Shows the lock on the displays there are, and on those that come later.
pub fn start(settings: &Settings, cx: &mut App) {
    Look::set(settings, cx);
    let region = ClockFormat::of_region(locale(|name| std::env::var(name).ok()));
    let hours_24 = settings.clock.format.map_or(region.hours_24, |hours| hours == Hours::Day);
    let picture = std::env::var_os("DWERG_LOCK_PICTURE").is_some().then(dwerg_services::clock::now);
    let lock = cx.new(|cx| Lock {
        switch: Switch::Hidden,
        users: None,
        keyboard: settings.keyboard.clone(),
        on_screen: settings.accessibility.on_screen_keyboard,
        live: Default::default(),
        live_tick: None,
        live_seen: Default::default(),
        picture,
        logging_out: std::env::var_os("DWERG_LOCK_PICTURE").is_some_and(|v| v == "logout"),
        format: ClockFormat { hours_24, date: false, weekday: false, seconds: false, ..region },
        user: user(own_id()).map_or_else(SharedString::default, |(_, shown)| shown.into()),
        profile: None,
        layout: cx.keyboard_layout().name().to_owned().into(),
        seen: false,
        screens: HashMap::new(),
        prompt: false,
        waking_space: false,
        caps: false,
        question: words::PASSWORD.into(),
        secret: Secret::default(),
        sent: 0,
        stage: Stage::Rest,
        entered: false,
        warned: false,
        note: None,
        password: None,
        looks_until: Instant::now(),
        left: None,
        waits: None,
        told: None,
        takes_fingers: settings.lock.fingerprint,
        finger: None,
        reading: Reading::default(),
        kind: None,
        follows: None,
        sign: Fingerprint::default(),
        due: settings.lock.fingerprint,
        way: None,
        over: None,
        alone: None,
    });
    let covered = lock.clone();
    cx.observe_displays(move |_, cx| cover(&covered, cx)).detach();
    let ends = lock.clone();
    cx.on_window_closed(move |cx, _| {
        // They are the compositor's to end, and it has heard of the unlock then.
        if (picture.is_some() || ends.read(cx).over.is_some()) && cx.windows().is_empty() {
            cx.quit();
        }
    })
    .detach();
    if picture.is_some() {
        cover(&lock, cx);
        return;
    }
    lock.update(cx, Lock::read_users);
    let on_lock = lock.downgrade();
    cx.spawn(async move |cx| {
        let _ = dwerg_services::live::follow_lock(|rows| {
            on_lock
                .update(cx, |lock, cx| {
                    lock.live = rows;
                    lock.draw_live(cx);
                })
                .ok();
        })
        .await;
    })
    .detach();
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
        lock.tick(cx);
        if lock.takes_fingers {
            lock.name_reader_soon(cx);
        }
        lock.wait(wait, cx);
    });
}

/// Gives every display its screen.
fn cover(lock: &Entity<Lock>, cx: &mut App) {
    let displays: Vec<_> = cx.displays().iter().map(|display| display.id()).collect();
    lock.update(cx, |lock, _| {
        lock.screens.retain(|display, _| displays.contains(display));
        lock.live_seen.retain(|display| displays.contains(display));
    });
    for display in displays {
        if lock.read(cx).screens.contains_key(&display) {
            continue;
        }
        let options =
            SurfaceOptions { role: Role::Lock, name: "".into(), display: Some(display), size: size(px(0.), px(0.)) };
        let shown = lock.clone();
        let screen = lock.downgrade();
        let visible = move |event, cx: &mut App| {
            if let surface::SurfaceEvent::Seen(seen) = event {
                screen
                    .update(cx, |lock, cx| {
                        if seen {
                            lock.live_seen.insert(display);
                        } else {
                            lock.live_seen.remove(&display);
                        }
                        lock.draw_live(cx);
                    })
                    .ok();
            }
        };
        match open_surface(cx, options, visible, |window, cx| Screen::new(shown, window, cx)) {
            Ok(surface) => {
                lock.update(cx, |lock, _| lock.screens.insert(display, surface.window()));
            }
            Err(error) => {
                // Black is there without it, and the compositor starts another process that may do better.
                tracing::error!("no lock on a display: {error:#}");
                return cx.quit();
            }
        }
    }
    if lock.read(cx).picture.is_some() || lock.read(cx).way.is_some() || lock.read(cx).screens.is_empty() {
        return;
    }
    let hears = lock.clone();
    let way = surface::lock(cx, move |event, cx| match event {
        LockEvent::Wait { milliseconds } => {
            hears.update(cx, |lock, cx| lock.wait(Duration::from_millis(milliseconds.into()), cx));
        }
        LockEvent::Woke => hears.update(cx, Lock::read_finger_anew),
        LockEvent::Seen { on } => hears.update(cx, |lock, cx| {
            lock.seen = on != 0;
            cx.notify();
        }),
        _ => {}
    });
    match way {
        Ok(way) => lock.update(cx, |lock, _| lock.way = Some(way)),
        Err(error) => {
            tracing::error!("no way to end the lock: {error:#}");
            cx.quit();
        }
    }
}

impl Lock {
    fn draw_live(&mut self, cx: &mut Context<Self>) {
        if self.prompt || self.live_seen.is_empty() {
            self.live_tick = None;
            cx.notify();
            return;
        }
        let now = std::time::SystemTime::now();
        let after =
            self.live.rows.iter().filter(|row| row.paused.is_none()).filter_map(|row| row.progress.tick(now)).min();
        self.live_tick = after.map(|after| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(after).await;
                this.update(cx, Self::draw_live).ok();
            })
        });
        cx.notify();
    }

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

    fn read_users(&mut self, cx: &mut Context<Self>) {
        let users = cx.background_spawn(async {
            let accounts = crate::face::accounts().await;
            let several = accounts.iter().filter(|a| !a.is_locked || a.chooses_password).nth(1).is_some();
            let can_switch = if several && let Ok(bus) = dwerg_services::bus::system().await {
                dwerg_services::machine::session::can_switch_user(&bus).await.unwrap_or(false)
            } else {
                false
            };
            (crate::face::Profile::own(&accounts), can_switch)
        });
        self.users = Some(cx.spawn(async move |owner, cx| {
            let (profile, can_switch) = users.await;
            owner
                .update(cx, |lock, cx| {
                    if let Some(profile) = profile {
                        lock.user = profile.name.clone();
                        lock.profile = Some(profile);
                    }
                    lock.switch = if can_switch { Switch::Ready } else { Switch::Hidden };
                    cx.notify();
                })
                .ok();
        }));
    }

    fn switch_user(&mut self, cx: &mut Context<Self>) {
        if !self.prompt || !matches!(self.switch, Switch::Ready | Switch::Failed) || self.stage == Stage::Looks {
            return;
        }
        self.users = None;
        self.switch = Switch::Busy;
        self.secret.clear();
        self.entered = false;
        self.alone = None;
        self.password = None;
        self.stage = Stage::Rest;
        self.finger_ended(cx);
        let request = cx.background_spawn(async {
            let bus = dwerg_services::bus::system().await?;
            dwerg_services::machine::session::switch_user(&bus).await
        });
        cx.spawn(async move |lock, cx| {
            let result = request.await;
            lock.update(cx, |lock, cx| {
                lock.switch = Switch::Ready;
                if let Err(error) = result {
                    tracing::warn!(%error, "could not switch users");
                    lock.note = None;
                    lock.touched(cx);
                    lock.switch = Switch::Failed;
                } else {
                    lock.leave(cx);
                }
                if lock.takes_fingers {
                    lock.read_finger_anew(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// A key went down in any of the screens.
    fn key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        if self.switch == Switch::Busy {
            return;
        }
        let (key, modifiers) = (event.keystroke.key.as_str(), event.keystroke.modifiers);
        let woken = !self.prompt;
        if key == "space" && !event.is_held {
            self.waking_space = woken;
        }
        self.touched(cx);
        // While a try has to wait it can be changed, and Enter was for what was there before.
        self.entered &= key == "enter";
        match key {
            "escape" => return self.leave(cx),
            // One that lies on the key would use up the tries.
            "enter" if !woken && !event.is_held => self.enter(cx),
            "enter" => {}
            "space" if self.waking_space => {}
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

    // The lock runs without the desktop shell. Its keys stay in this process.
    fn local_key(&mut self, key: crate::a11y::Key, cx: &mut Context<Self>) {
        use crate::a11y::Key;
        if !self.prompt || self.switch == Switch::Busy || self.stage == Stage::Looks {
            return;
        }
        self.touched(cx);
        self.entered &= key == Key::Return;
        match key {
            Key::Letter(c) => self.secret.write(c.encode_utf8(&mut [0; 4])),
            Key::Erase => self.secret.erase(),
            Key::Return => self.enter(cx),
            _ => {}
        }
        cx.notify();
    }

    /// Somebody is there, so the prompt is, and PAM is asked what it wants to know.
    fn touched(&mut self, cx: &mut Context<Self>) {
        match self.switch {
            Switch::Busy => return,
            Switch::Failed => self.switch = Switch::Ready,
            _ => {}
        }
        if !self.prompt {
            self.read_users(cx);
        }
        self.prompt = true;
        self.live_tick = None;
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
            Stage::Pending | Stage::Begins => {
                self.password = None;
                self.stage = Stage::Rest;
            }
            Stage::Looks => {
                let time = self.looks_until.saturating_duration_since(Instant::now());
                self.left = self.password.take().map(|talk| (talk, Self::gives_up(time, cx)));
                self.stage = Stage::Rest;
            }
            Stage::Rest | Stage::Asks { .. } => {}
        }
        (self.prompt, self.entered, self.alone) = (false, false, None);
        self.note = None;
        self.draw_live(cx);
    }

    /// Ends the one that was left when it is not done by then.
    fn gives_up(time: Duration, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |lock, cx| {
            cx.background_executor().timer(time).await;
            lock.update(cx, |lock, cx| lock.left_ended(true, cx)).ok();
        })
    }

    /// PAM has so long for the answer, and so has the next process if this one ends.
    fn looks_for(&mut self, time: Duration, named: bool, cx: &mut Context<Self>) {
        self.looks_until = Instant::now() + time;
        if let Some((_, end)) = &mut self.left {
            *end = Self::gives_up(time, cx);
        }
        self.trying(time, named);
    }

    fn trying(&self, time: Duration, named: bool) {
        if let Some(way) = &self.way {
            way.trying(u32::try_from(time.as_millis()).unwrap_or(u32::MAX), named.into());
            surface::wayland_flush(way);
        }
    }

    /// The one that was given up is done, or never will be. What was written since then is for the next.
    fn left_ended(&mut self, wrong: bool, cx: &mut Context<Self>) {
        self.left = None;
        self.tried(wrong, cx);
        self.go_on(cx);
    }

    /// An answer has been looked at. One that did not let the user in was wrong, whatever came of it: other programs of the
    /// user's can end PAM's process too.
    fn tried(&mut self, wrong: bool, cx: &mut Context<Self>) {
        self.told = None;
        if wrong {
            self.was_wrong();
        }
        self.trying(Duration::ZERO, false);
        cx.notify();
    }

    /// The compositor counts it, and says when the next one may begin.
    fn was_wrong(&mut self) {
        if let Some(way) = &self.way {
            way.wrong();
            self.waits = Some(Task::ready(()));
            surface::wayland_flush(way);
        }
    }

    /// No try begins for so long.
    fn wait(&mut self, time: Duration, cx: &mut Context<Self>) {
        if time.is_zero() {
            self.waits = None;
            return self.go_on(cx);
        }
        self.tell_wait(time, cx);
        self.waits = Some(cx.spawn(async move |lock, cx| {
            cx.background_executor().timer(time).await;
            lock.update(cx, |lock, cx| lock.wait(Duration::ZERO, cx)).ok();
        }));
    }

    /// Counts down in the prompt, when it is worth it.
    fn tell_wait(&mut self, time: Duration, cx: &mut Context<Self>) {
        if time <= SHORT {
            return;
        }
        let until = Instant::now() + time;
        let counts = cx.spawn(async move |lock, cx| {
            loop {
                let left = until.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    break;
                }
                // To where the number changes.
                let part = Duration::from_nanos(left.subsec_nanos().into());
                cx.background_executor().timer(if part.is_zero() { Duration::from_secs(1) } else { part }).await;
                if lock.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        });
        self.told = Some((until, counts));
        cx.notify();
    }

    /// For how many seconds more the user has to wait, if they are told.
    fn waits_for(&self) -> Option<u64> {
        let left = self.told.as_ref()?.0.saturating_duration_since(Instant::now());
        (!left.is_zero()).then(|| left.as_secs() + u64::from(left.subsec_nanos() > 0))
    }

    /// Goes on with what had to wait.
    fn go_on(&mut self, cx: &mut Context<Self>) {
        if self.switch != Switch::Busy && self.waits.is_none() && std::mem::take(&mut self.due) {
            self.read_finger(true, cx);
        }
        match self.stage {
            Stage::Pending => self.begin(cx),
            Stage::Asks { .. } if std::mem::take(&mut self.entered) => self.enter(cx),
            _ => {}
        }
        cx.notify();
    }

    /// Begins a try, in the process there is.
    fn begin(&mut self, cx: &mut Context<Self>) {
        if self.left.is_some() || self.waits.is_some() {
            self.stage = Stage::Pending;
            return;
        }
        if self.password.is_none() {
            let talk = match Talk::start(Proof::Password) {
                Ok(talk) => talk,
                Err(error) => {
                    // The next lock may do better, and this one could let nobody in.
                    tracing::error!("no process for a password: {error}");
                    return cx.quit();
                }
            };
            let listener = talk.listen();
            cx.spawn(async move |lock, cx| {
                loop {
                    let said = listener.next().await;
                    let ends = said.is_err();
                    let heard = lock.update(cx, |lock, cx| {
                        if lock.left.as_ref().is_some_and(|(talk, _)| talk.is_heard_by(&listener)) {
                            // Of one that was given up only the end counts, also when it was right.
                            match said {
                                Ok(Said::Asks { .. } | Said::Tells(_) | Said::Warns(_)) => return true,
                                Ok(Said::Waits(time)) => {
                                    lock.pam_waits(time, cx);
                                    return true;
                                }
                                _ => {
                                    lock.left_ended(!matches!(said, Ok(Said::Right)), cx);
                                    return false;
                                }
                            }
                        }
                        let current = lock.password.as_ref().is_some_and(|talk| talk.is_heard_by(&listener));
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
        (self.stage, self.warned, self.note) = (Stage::Begins, false, None);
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
            self.tried(true, cx);
        }
        (self.stage, self.entered) = (Stage::Rest, false);
        if !self.warned {
            self.note = Some(why);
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
            Stage::Asks { .. } if self.waits.is_none() => {
                self.stage = Stage::Looks;
                self.looks_for(HANGS, false, cx);
                self.sent = self.secret.text().chars().count();
                let answer = Order::Answer(self.secret.take());
                self.send(&answer, cx);
            }
            Stage::Rest | Stage::Pending | Stage::Begins | Stage::Asks { .. } => self.entered = true,
            Stage::Looks => {}
        }
    }

    /// PAM has seen that it is wrong, and says so only after this.
    fn pam_waits(&mut self, time: Duration, cx: &mut Context<Self>) {
        self.looks_for(time + LATE, true, cx);
        self.tell_wait(time, cx);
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
                self.note = Some(text.into());
                // What comes after the answer is about it.
                self.warned |= self.stage == Stage::Looks;
            }
            Said::Warns(text) => {
                self.note = Some(text.into());
                self.warned = true;
            }
            Said::Waits(time) => self.pam_waits(time, cx),
            Said::Right => return self.unlock(cx),
            Said::Wrong => self.ended(words::LOCK_WRONG.into(), cx),
            Said::Unavailable(why) => {
                // Whatever keeps it from working may be in the process.
                self.password = None;
                self.ended(why.into(), cx);
            }
        }
        cx.notify();
    }

    /// What PAM says of the reader is not kept from the user for longer than this by an fprintd that does not say its name.
    fn name_reader_soon(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |lock, cx| {
            cx.background_executor().timer(NAME).await;
            lock.update(cx, Self::reader_has_no_name).ok();
        })
        .detach();
    }

    fn reader_has_no_name(&mut self, cx: &mut Context<Self>) {
        self.kind.get_or_insert_default();
        cx.notify();
    }

    /// Hears from fprintd what the reader is called, and when a finger is on it. PAM says neither. An fprintd that was started
    /// again has another device, so every conversation asks for it anew.
    fn follow_reader(&mut self, cx: &mut Context<Self>) {
        self.follows = Some(cx.spawn(async move |lock, cx| {
            let mut to = cx.clone();
            let hear = |heard| {
                lock.update(&mut to, |lock, cx| lock.reader_said(heard, cx)).ok();
            };
            if let Err(error) = fingerprint::follow(hear).await {
                tracing::info!("nothing is known of a fingerprint reader: {}", name_of(&error));
            }
            // PAM can still have one.
            lock.update(cx, Self::reader_has_no_name).ok();
        }));
    }

    fn reader_said(&mut self, heard: Heard, cx: &mut Context<Self>) {
        match heard {
            Heard::Name(name) => self.kind = Some(Kind::of(dwerg_settings::is_touch_id(&name))),
            Heard::Touched(touched) => self.reading.touched(touched),
        }
        self.sign_shows(false, cx);
    }

    /// Draws what the reader has to say now. A finger that was wrong is shown again after another one.
    fn sign_shows(&mut self, wrong_again: bool, cx: &mut Context<Self>) {
        let sign = self.reading.reader.sign();
        if wrong_again || sign != self.sign.sign() {
            self.sign.shows(sign, &Look::of(cx).overview);
        }
        cx.notify();
    }

    /// The machine has slept. A reader hears nothing of that, and its process may wait for ever for one that lost its power.
    /// A sleep is no way to more tries: what was wrong before it counts, and has the next one wait as any other.
    fn read_finger_anew(&mut self, cx: &mut Context<Self>) {
        self.due = self.takes_fingers;
        let said = self.reading.reader.clone();
        self.finger_breaks_off(cx);
        self.reading.wakes(said, self.waits.is_none());
        self.sign_shows(false, cx);
        self.go_on(cx);
    }

    /// Has the reader wait for a finger. It gets no more than the one conversation, which has as many tries as its service
    /// allows.
    fn read_finger(&mut self, again: bool, cx: &mut Context<Self>) {
        self.finger = None;
        self.reading.next();
        let talk = Talk::start(Proof::Fingerprint).and_then(|talk| talk.send(&Order::Begin).map(|()| talk));
        let talk = match talk {
            Ok(talk) => talk,
            Err(error) => {
                tracing::error!("no process for a fingerprint: {error}");
                return self.finger_breaks_off(cx);
            }
        };
        let listener = talk.listen();
        self.finger = Some(talk);
        self.follow_reader(cx);
        cx.spawn(async move |lock, cx| {
            let mut silent = true;
            loop {
                let next = listener.next().await;
                let is_current = |lock: &mut Self, _: &mut Context<Self>| {
                    lock.finger.as_ref().is_some_and(|talk| talk.is_heard_by(&listener))
                };
                if !lock.update(cx, is_current).unwrap_or(false) {
                    return;
                }
                let Ok(next) = next else {
                    tracing::error!("the process for a fingerprint ended");
                    return drop(lock.update(cx, Self::finger_breaks_off));
                };
                if let Said::Unavailable(why) = &next {
                    tracing::info!("no fingerprint: {why}");
                    if again && silent {
                        cx.background_executor().timer(READER).await;
                        // A sleep has begun another one by now, where a finger can have been wrong.
                        return drop(lock.update(cx, |lock, cx| {
                            if is_current(lock, cx) {
                                lock.read_finger(false, cx);
                            }
                        }));
                    }
                }
                let goes_on = lock.update(cx, |lock, cx| lock.finger_said(&next, cx));
                if !goes_on.unwrap_or(false) {
                    return;
                }
                silent = false;
            }
        })
        .detach();
    }

    /// False when that was the last of it.
    fn finger_said(&mut self, said: &Said, cx: &mut Context<Self>) -> bool {
        let wrong_again = self.reading.hears(said);
        self.sign_shows(wrong_again, cx);
        match said {
            Said::Tells(_) | Said::Warns(_) | Said::Waits(_) => return true,
            Said::Right => self.unlock(cx),
            Said::Asks { .. } | Said::Wrong | Said::Unavailable(_) => self.finger_ended(cx),
        }
        false
    }

    fn finger_breaks_off(&mut self, cx: &mut Context<Self>) {
        self.reading.goes();
        self.sign_shows(false, cx);
        self.finger_ended(cx);
    }

    /// Wrong fingers count as one try, however the conversation ends that they were in.
    fn finger_ended(&mut self, cx: &mut Context<Self>) {
        self.finger = None;
        if self.reading.take_missed() {
            self.was_wrong();
        }
        cx.notify();
    }

    /// It is the user. The process ends once the compositor has heard of it.
    fn unlock(&mut self, cx: &mut Context<Self>) {
        (self.password, self.finger) = (None, None);
        let Some(way) = &self.way else {
            tracing::error!("the session stays locked: there is no way to end the lock");
            return cx.quit();
        };
        way.unlock();
        surface::wayland_flush(way);
        self.over = Some(cx.spawn(async |_, cx| {
            cx.background_executor().timer(GOES).await;
            tracing::error!("the compositor does not end the lock");
            cx.update(|cx| cx.quit());
        }));
    }
}
