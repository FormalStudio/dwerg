//! The dialog in which somebody proves who they are, so that a program may do what only an administrator can. polkit asks
//! for it, and its helper looks at the password ([`dwerg_services::agents::polkit`]). What is written is in [`Secret`] and
//! nowhere else: not in the log, and not in what is read out.

use std::{
    collections::VecDeque,
    io,
    path::PathBuf,
    time::{Duration, Instant},
};

use dwerg_services::{
    agents::polkit::{AGAIN, Agent, Answers, Attempt, Event, Places, Request, Said, Scan},
    bus::name_of,
    fingerprint::{self, Heard},
};
use dwerg_ui::{
    fingerprint::{Fingerprint, Ink, Kind, Says},
    gpui::{
        App, AppContext, Context, Div, Entity, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent,
        ParentElement, Pixels, Render, Role as Name, ScrollHandle, SharedString, Stateful, StatefulInteractiveElement,
        Styled, Task, Window, div, point, prelude::FluentBuilder, px, size,
    },
    style::{Style, Type},
};

use crate::{
    dialog::{self, PADDING, RADIUS, SPACING, WIDTH},
    face, focus,
    lock::{self, Private, Secret},
    look::Look,
    model::Desktop,
    reader::{Reader, Reading},
    surface::{Role, State, Surface, SurfaceEvent, SurfaceOptions, open_surface},
    words,
};

/// So long after it can be seen, the dialog takes neither Enter nor Escape nor a press: that was for what was there before.
const READ: Duration = Duration::from_millis(500);
/// The dialog waits so long for fprintd before it opens, since it is higher where a finger will do. After that it has the
/// height that it had last.
const PATIENCE: Duration = Duration::from_millis(250);
/// The side of the reader's sign, and the space between it and its line.
const SIGN: f32 = 24.;
const SIGN_GAP: f32 = 4.;
/// How many letters of what a program has written are shown. pkexec has the whole command in its text.
const LONGEST: usize = 4000;
/// How far an arrow key moves the text.
const SCROLL: Pixels = px(60.);
const AVATAR: Pixels = px(96.);
/// Where the entry goes after a wrong answer, and how long it takes from one place to the next.
const SHAKE: [f32; 6] = [0., -6., 6., -6., 6., 0.];
const SHAKE_STEP: Duration = Duration::from_millis(65);

/// How far the helper is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    /// There is none, or it has not asked yet.
    Begins,
    /// It waits for the user.
    Asks { echo: bool },
    /// It looks at the answer.
    Looks,
}

/// Whether the dialog is there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Door {
    Closed,
    Open,
    /// It is on its way out, and the next one waits for that.
    Closing,
}

/// Who has to prove it.
struct Who {
    /// It is whoever is in this session.
    is_own: bool,
    login: String,
    shown: SharedString,
    picture: Option<PathBuf>,
}

/// The dialog. It is kept closed while nothing is asked.
pub struct Auth {
    desktop: Entity<Desktop>,
    places: Places,
    agent: Option<Agent>,
    /// The first one is shown.
    requests: VecDeque<Request>,
    who: Option<Who>,
    /// What is said in the dialog, which it still is while it closes.
    message: SharedString,
    scroll: ScrollHandle,
    /// How much of the message there is no room for, before it is drawn.
    hidden: Pixels,
    question: SharedString,
    note: Option<SharedString>,
    secret: Secret,
    /// For as long as it has requests.
    private: Option<Private>,
    stage: Stage,
    /// Enter was pressed before the helper had asked.
    entered: bool,
    /// The helper has asked for something in this attempt.
    asked: bool,
    /// PAM has said itself what is wrong.
    warned: bool,
    /// Looks at what fprintd knows of the user, before the dialog opens.
    looks: Option<Task<()>>,
    /// There is a place for the reader's sign.
    has_reader: bool,
    kind: Kind,
    reading: Reading,
    sign: Fingerprint,
    /// Hears from fprintd when a finger is on the reader.
    follows: Option<Task<()>>,
    /// What a password can end.
    scan: Option<Scan>,
    /// The way to the helper, and what hears it.
    attempt: Option<(Option<Answers>, Task<()>)>,
    /// The entry, Cancel and Authenticate.
    focus: [FocusHandle; 3],
    surface: Option<Surface>,
    door: Door,
    /// Since when it can be seen. The helper is there only then: a finger that is meant for the lock would answer it.
    seen: Option<Instant>,
    shaken: Option<Instant>,
}

/// Makes the dialog, closed, and has polkit ask through it for as long as the shell is there. The shell has to have
/// started, since that sets the [`Look`].
pub fn start(desktop: Entity<Desktop>, places: Places, cx: &mut App) -> anyhow::Result<Entity<Auth>> {
    let auth = cx.new(|cx| Auth {
        desktop,
        places: places.clone(),
        agent: None,
        requests: VecDeque::new(),
        who: None,
        message: SharedString::default(),
        scroll: ScrollHandle::new(),
        hidden: px(0.),
        question: words::PASSWORD.into(),
        note: None,
        secret: Secret::default(),
        private: None,
        stage: Stage::Begins,
        entered: false,
        asked: false,
        warned: false,
        looks: None,
        has_reader: false,
        kind: Kind::default(),
        reading: Reading::default(),
        sign: Fingerprint::default(),
        follows: None,
        scan: None,
        attempt: None,
        focus: [(); 3].map(|()| cx.focus_handle().tab_stop(true)),
        surface: None,
        door: Door::Closed,
        seen: None,
        shaken: None,
    });
    let options =
        SurfaceOptions { role: Role::Dialog, name: "authentication".into(), display: None, size: size(WIDTH, px(1.)) };
    let (view, heard) = (auth.clone(), auth.downgrade());
    let listener = move |event, cx: &mut App| {
        let hears = |auth: &mut Auth, cx: &mut Context<Auth>| match event {
            SurfaceEvent::Settled(State::Closed) => {
                auth.door = Door::Closed;
                // The next one, or the same when something else had closed it.
                auth.show(cx);
            }
            SurfaceEvent::Seen(seen) => auth.set_seen(seen, cx),
            _ => {}
        };
        heard.update(cx, hears).ok();
    };
    let surface = open_surface(cx, options, listener, move |_, _| view)?;
    surface.role().set_radius(RADIUS.into());
    auth.update(cx, |auth, _| auth.surface = Some(surface));

    let hears = auth.downgrade();
    cx.spawn(async move |cx| {
        let mut waits = AGAIN.iter();
        loop {
            match Agent::start(&places).await {
                Ok((agent, mut events)) => {
                    waits = AGAIN.iter();
                    if hears.update(cx, |auth, _| auth.agent = Some(agent)).is_err() {
                        return;
                    }
                    let error = loop {
                        let event = match events.next().await {
                            Ok(event) => event,
                            Err(error) => break error,
                        };
                        if hears.update(cx, |auth, cx| auth.hear(event, cx)).is_err() {
                            return;
                        }
                    };
                    tracing::warn!("polkit can not ask any more: {error}");
                    let ended = |auth: &mut Auth, cx: &mut Context<Auth>| {
                        auth.hear(Event::Gone, cx);
                        // polkit keeps the registration for as long as this connection is open, and takes no other.
                        auth.agent = None;
                    };
                    hears.update(cx, ended).ok();
                    cx.background_executor().timer(AGAIN[0]).await;
                }
                Err(error) => {
                    let Some(wait) = waits.next() else {
                        return tracing::warn!("polkit can not ask the user in this session: {error}");
                    };
                    cx.background_executor().timer(*wait).await;
                }
            }
        }
    })
    .detach();
    Ok(auth)
}

/// Who of these the user is asked to be: themselves when they may, else root, else the first.
fn choose(users: &[u32], own: u32) -> Option<u32> {
    [own, 0].into_iter().find(|user| users.contains(user)).or_else(|| users.first().copied())
}

impl Who {
    fn of(request: &Request) -> Option<Self> {
        let own = lock::own_id();
        let id = choose(&request.users, own)?;
        let (login, shown) = lock::user(id)?;
        let login = login.into_string().ok()?;
        let picture = face::picture(&login, id == own);
        let shown = if id == 0 { words::ADMINISTRATOR.into() } else { shown.into() };
        Some(Self { is_own: id == own, login, shown, picture })
    }
}

impl Auth {
    fn hear(&mut self, event: Event, cx: &mut Context<Self>) {
        match event {
            Event::Asked(request) => {
                self.requests.push_back(request);
                if self.requests.len() == 1 && self.door == Door::Closed {
                    self.show(cx);
                }
            }
            Event::Withdrawn(cookie) => {
                let request = match self.requests.iter().position(|request| request.cookie == cookie) {
                    Some(0) => self.end(false, cx),
                    Some(at) => self.requests.remove(at),
                    None => None,
                };
                // polkit still waits for the answer to what it had asked.
                self.tell(request, false, cx);
            }
            Event::Gone => {
                self.requests.truncate(1);
                self.end(false, cx);
            }
        }
    }

    /// Takes the first request away and closes the dialog, which shows the next one after that. The user has answered it, or
    /// may be writing still.
    fn end(&mut self, is_answered: bool, cx: &mut Context<Self>) -> Option<Request> {
        let request = self.requests.pop_front();
        self.secret.clear();
        (self.attempt, self.seen, self.shaken) = (None, None, None);
        (self.looks, self.follows, self.scan) = (None, None, None);
        if let Some(surface) = self.surface.as_ref().filter(|_| self.door == Door::Open) {
            if is_answered {
                surface.close()
            } else {
                surface.withdraw()
            }
            self.door = Door::Closing;
        }
        if self.requests.is_empty() {
            self.private = None;
            self.desktop.update(cx, |desktop, cx| desktop.set_proves(false, cx));
        } else if self.door == Door::Closed {
            // It had not opened yet, so nothing says that it is closed.
            self.show(cx);
        }
        cx.notify();
        request
    }

    fn dismiss(&mut self, cx: &mut Context<Self>) {
        let request = self.end(true, cx);
        self.tell(request, false, cx);
    }

    /// Tells polkit how a request ended.
    fn tell(&self, request: Option<Request>, done: bool, cx: &Context<Self>) {
        let (Some(request), Some(agent)) = (request, self.agent.clone()) else { return };
        cx.background_spawn(async move {
            let told = if done { agent.done(request).await } else { agent.dismiss(request).await };
            told.unwrap_or_else(|error| tracing::warn!("polkit does not hear how it ended: {error}"));
        })
        .detach();
    }

    /// Opens the dialog for the first request.
    fn show(&mut self, cx: &mut Context<Self>) {
        let Some(request) = self.requests.front() else { return };
        let Some(who) = Who::of(request) else {
            tracing::error!("polkit asks for nobody that is known here");
            return self.dismiss(cx);
        };
        // fprintd says nothing of the fingers of somebody else.
        let is_own = who.is_own;
        self.message = dialog::clean(&request.message, LONGEST).into();
        self.who = Some(who);
        self.scroll = ScrollHandle::new();
        self.private.get_or_insert_with(Private::begin);
        self.desktop.update(cx, |desktop, cx| desktop.set_proves(true, cx));
        self.start_over();
        if !is_own {
            self.has_reader = false;
            return self.open(cx);
        }
        self.looks = Some(cx.spawn(async move |auth, cx| {
            let known = fingerprint::of_user(PATIENCE).await;
            let opens = |auth: &mut Self, cx: &mut Context<Self>| {
                match known {
                    Some(Ok(name)) => {
                        auth.has_reader = name.is_some();
                        auth.kind = name.map_or(auth.kind, |name| Kind::of(dwerg_settings::is_touch_id(&name)));
                    }
                    Some(Err(error)) => {
                        tracing::debug!("no fingerprint reader: {}", name_of(&error));
                        auth.has_reader = false;
                    }
                    None => {}
                }
                auth.open(cx);
            };
            auth.update(cx, opens).ok();
        }));
    }

    fn open(&mut self, cx: &mut Context<Self>) {
        let (Some(request), Some(surface)) = (self.requests.front(), self.surface.clone()) else { return };
        let cookie = request.cookie.clone();
        let auth = cx.weak_entity();
        // The height of the text needs the window, which can not be read while a window is what called this.
        cx.defer(move |cx| {
            let done = surface.window().update(cx, |_, window, cx| {
                let height = auth.update(cx, |auth, cx| {
                    let [height, hidden] = auth.height(&Look::of(cx).desktop.on(window), window, cx);
                    auth.hidden = hidden;
                    height
                })?;
                let entry = auth.read_with(cx, |auth, _| auth.focus[0].clone())?;
                dialog::open(surface, height, &entry, window, cx, move |surface, cx| {
                    let opens = |auth: &mut Self, _: &mut Context<Self>| {
                        // It can be gone since.
                        if auth.requests.front().is_some_and(|request| request.cookie == cookie) {
                            auth.door = Door::Open;
                            surface.open();
                        }
                    };
                    auth.update(cx, opens).ok();
                });
                anyhow::Ok(())
            });
            if let Err(error) = done.and_then(|done| done) {
                tracing::error!("nobody can be asked who they are: {error:#}");
            }
        });
    }

    /// Forgets what was written and said.
    fn start_over(&mut self) {
        self.secret.clear();
        self.question = words::PASSWORD.into();
        (self.stage, self.entered, self.note, self.attempt) = (Stage::Begins, false, None, None);
        (self.reading, self.sign, self.follows, self.scan) = Default::default();
    }

    /// Begins when the dialog can be seen, and again after it could not be.
    fn set_seen(&mut self, seen: bool, cx: &mut Context<Self>) {
        self.start_over();
        self.seen = (seen && self.door == Door::Open).then(Instant::now);
        if self.seen.is_some() {
            self.begin(cx);
        }
        cx.notify();
    }

    /// Has the helper begin an attempt.
    fn begin(&mut self, cx: &mut Context<Self>) {
        let (Some(request), Some(who)) = (self.requests.front(), &self.who) else { return };
        let (helper, login, cookie) = (self.places.helper.clone(), who.login.clone(), request.cookie.clone());
        (self.stage, self.asked, self.warned, self.scan) = (Stage::Begins, false, false, None);
        self.reading.next();
        let hears = cx.spawn(async move |auth, cx| {
            let ended = async {
                let mut attempt = Attempt::start(&helper, &login, &cookie).await?;
                let answers = attempt.answers();
                let knows = |auth: &mut Self, _: &mut Context<Self>| {
                    if let Some((way, _)) = &mut auth.attempt {
                        *way = Some(answers);
                    }
                };
                auth.update(cx, knows).map_err(io::Error::other)?;
                loop {
                    let said = attempt.next().await?;
                    let over = matches!(said, Said::Right | Said::Wrong);
                    // In this task, which ends with its attempt, so that no word of it is taken for one about the next.
                    auth.update(cx, |auth, cx| auth.said(said, cx)).map_err(io::Error::other)?;
                    if over {
                        return Ok(());
                    }
                }
            };
            let ended: io::Result<()> = ended.await;
            if let Err(error) = ended {
                auth.update(cx, |auth, cx| auth.failed(&error, cx)).ok();
            }
        });
        self.attempt = Some((None, hears));
        cx.notify();
    }

    /// The helper is gone or hears nothing. Enter begins another attempt.
    fn failed(&mut self, error: &io::Error, cx: &mut Context<Self>) {
        tracing::error!("polkit's helper: {error}");
        self.secret.clear();
        (self.follows, self.scan) = (None, None);
        self.reading.goes();
        self.sign_shows(false, cx);
        self.note = Some(words::LOCK_STOPPED.into());
        (self.stage, self.entered, self.attempt) = (Stage::Begins, false, None);
        cx.notify();
    }

    /// Hears from fprintd what the reader is called, and when a finger is on it. The helper says neither.
    fn follow_reader(&mut self, cx: &mut Context<Self>) {
        if self.follows.is_some() {
            return;
        }
        self.follows = Some(cx.spawn(async move |auth, cx| {
            let mut to = cx.clone();
            let hear = |heard| {
                let hears = |auth: &mut Self, cx: &mut Context<Self>| {
                    match heard {
                        Heard::Name(name) => auth.kind = Kind::of(dwerg_settings::is_touch_id(&name)),
                        Heard::Touched(touched) => auth.reading.touched(touched),
                    }
                    auth.sign_shows(false, cx);
                };
                auth.update(&mut to, hears).ok();
            };
            if let Err(error) = fingerprint::follow(hear).await {
                tracing::info!("nothing is known of a fingerprint reader: {}", name_of(&error));
            }
        }));
    }

    /// Draws what the reader has to say now. A finger that was wrong is shown again after another one.
    fn sign_shows(&mut self, wrong_again: bool, cx: &mut Context<Self>) {
        let sign = self.reading.reader.sign();
        if wrong_again || sign != self.sign.sign() {
            self.sign.shows(sign, &Look::of(cx).desktop);
        }
        cx.notify();
    }

    /// Has PAM go on to the password that is written, instead of when the reader's time has run out.
    fn end_scan(&mut self, cx: &mut Context<Self>) {
        let (Some(scan), Some(agent)) = (self.scan.take(), self.agent.clone()) else { return };
        cx.background_spawn(async move {
            let told = agent.use_password(&scan).await;
            told.unwrap_or_else(|error| tracing::warn!("the reader's time has to run out: {error}"));
        })
        .detach();
    }

    fn said(&mut self, said: Said, cx: &mut Context<Self>) {
        let of_reader = match &said {
            Said::Tells(text) => Some(lock::Said::Tells(dialog::clean(text, LONGEST))),
            Said::Warns(text) => Some(lock::Said::Warns(dialog::clean(text, LONGEST))),
            Said::Wrong if !self.asked && self.reading.reader != Reader::Rests => Some(lock::Said::Wrong),
            _ => None,
        };
        let of_reader = of_reader.filter(|said| *said == lock::Said::Wrong || self.reading.concerns(said));
        if let Some(of_reader) = of_reader {
            let is_wrong = self.reading.hears(&of_reader);
            self.follow_reader(cx);
            self.sign_shows(is_wrong, cx);
            if of_reader == lock::Said::Wrong {
                // It was all there is to prove it with. Enter begins another one.
                (self.attempt, self.stage) = (None, Stage::Begins);
            }
            return;
        }
        match said {
            Said::Scans(scan) => {
                self.scan = Some(scan);
                if self.entered {
                    self.end_scan(cx);
                }
            }
            Said::Asks { question, echo } => {
                if echo {
                    // What was written before was meant for a password, and this is shown.
                    self.secret.clear();
                    self.entered = false;
                }
                self.reading.gives_way();
                (self.follows, self.scan) = (None, None);
                self.sign_shows(false, cx);
                let question = dialog::clean(&question, LONGEST);
                let question = question.trim_end_matches(':');
                self.question = if question.is_empty() { words::PASSWORD.into() } else { question.to_owned().into() };
                (self.stage, self.asked) = (Stage::Asks { echo }, true);
                if std::mem::take(&mut self.entered) {
                    self.enter(cx);
                }
            }
            Said::Tells(text) => self.note = Some(dialog::clean(&text, LONGEST).into()),
            Said::Warns(text) => (self.note, self.warned) = (Some(dialog::clean(&text, LONGEST).into()), true),
            Said::Right => {
                // Without an answer that it looks at, it was a finger.
                let request = self.end(self.stage == Stage::Looks, cx);
                return self.tell(request, true, cx);
            }
            Said::Wrong => {
                self.secret.clear();
                if !self.warned {
                    self.note = Some(words::LOCK_WRONG.into());
                }
                self.shaken = Some(Instant::now());
                if self.asked {
                    self.begin(cx);
                } else {
                    // Where PAM turns down everybody this would go round for ever. Enter begins another one.
                    self.attempt = None;
                    self.stage = Stage::Begins;
                }
            }
        }
        cx.notify();
    }

    /// Gives what is written to the helper, or remembers to.
    fn enter(&mut self, cx: &mut Context<Self>) {
        let is_empty = self.secret.text().is_empty();
        let way = self.attempt.as_ref().and_then(|(way, _)| way.as_ref());
        match (self.stage, way) {
            (Stage::Looks, _) => {}
            // It would use up a try.
            (Stage::Asks { echo: false }, Some(_)) if is_empty => {}
            (Stage::Asks { .. }, Some(way)) => {
                if let Err(error) = way.send(self.secret.text()) {
                    return self.failed(&error, cx);
                }
                self.secret.clear();
                (self.stage, self.note) = (Stage::Looks, None);
            }
            _ => {
                self.entered = !is_empty;
                if way.is_none() {
                    self.begin(cx);
                } else if self.entered {
                    self.end_scan(cx);
                }
            }
        }
        cx.notify();
    }

    fn is_read(&self) -> bool {
        self.seen.is_some_and(|seen| seen.elapsed() >= READ)
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (key, modifiers) = (event.keystroke.key.as_str(), event.keystroke.modifiers);
        let writes = self.focus[0].is_focused(window);
        // Until the helper asks it can be changed, and Enter was for what was there before.
        self.entered &= key == "enter";
        match key {
            "escape" if self.is_read() => self.dismiss(cx),
            "escape" => {}
            "tab" => drop(focus::step(event, Look::of(cx).desktop.is_rtl(), window, cx)),
            _ if !writes => {
                if !focus::step(event, Look::of(cx).desktop.is_rtl(), window, cx) {
                    return;
                }
            }
            // One that lies on the key would use up the tries.
            "enter" if self.is_read() && !event.is_held => self.enter(cx),
            "enter" => {}
            "up" => self.scroll_by(-SCROLL),
            "down" => self.scroll_by(SCROLL),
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
        cx.stop_propagation();
        cx.notify();
    }

    /// As high as its texts need, where the lowest output has room for that, and what it has no room for.
    fn height(&self, style: &Style, window: &Window, cx: &App) -> [Pixels; 2] {
        let wide = WIDTH - PADDING * 2.;
        let texts = [(words::AUTHENTICATION.into(), Type::Title), (self.message.clone(), Type::Body)];
        let texts: Pixels = texts.iter().map(|(text, step)| style.text_height(text, *step, wide, window)).sum();
        let name = style.text_height(&"A".into(), Type::Title, wide, window);
        let fixed = AVATAR + style.entry_size().height + self.below(style, window) + dialog::button_height(style);
        let all = (PADDING * 2. + texts + name + fixed + SPACING * 6.).ceil();
        let lowest = self.desktop.read(cx).outputs.values().map(|output| output.size.1).min();
        let height = lowest.map_or(all, |lowest| all.min(px(lowest as f32) - PADDING * 2.));
        [height, all - height]
    }

    /// How much of the message there is no room for: as it was drawn, or before that by what was worked out.
    fn hidden(&self) -> Pixels {
        let drawn = self.scroll.max_offset().y;
        if drawn > px(0.) { drawn } else { self.hidden }
    }

    fn scroll_by(&self, by: Pixels) {
        let past = (-self.scroll.offset().y + by).clamp(px(0.), self.hidden());
        self.scroll.set_offset(point(px(0.), -past));
    }

    /// The message, which fades where it goes on.
    fn text(&self, style: &Style, cx: &mut Context<Self>) -> impl IntoElement {
        let text = style.text(div(), Type::Body).child(self.message.clone());
        dialog::scrolled(text, &self.scroll, self.hidden(), style, cx.listener(|_, _, _, cx| cx.notify())).flex_1()
    }

    /// The place under the entry, which is kept so that nothing moves when there is something to say: for a line, or for the
    /// reader's sign and a line. Where the text is large that is two of them. A line of PAM's own that is too long goes on in
    /// the space above the buttons.
    fn below(&self, style: &Style, window: &Window) -> Pixels {
        let high = |text| style.text_height(&text, Type::Body, WIDTH - PADDING * 2., window);
        let line = high("A".into());
        let own = [words::LOCK_WRONG, words::LOCK_STOPPED, words::CAPS_LOCK];
        let says = Says::ALL.map(|says| self.kind.words(says));
        let says = own.iter().chain(says.iter().filter(|_| self.has_reader));
        let words = says.fold(line, |most, words| most.max(high((*words).into()))).min(line * 2.);
        if self.has_reader { style.em(SIGN) + style.em(SIGN_GAP) + words } else { words }
    }

    /// What there is to say, of the password or of the reader, for which there is one line. The password comes first. Only
    /// that the reader wants it is more important than Caps Lock, until some of it is written.
    fn notes(&self, style: &Style, window: &Window) -> impl IntoElement {
        let wants = matches!(self.reading.reader, Reader::Says(Says::WantsPassword(_) | Says::Wrong { again: false }));
        let caps = window.capslock().on && !(wants && self.secret.text().is_empty() && self.note.is_none());
        let note = caps.then(|| words::CAPS_LOCK.into()).or_else(|| self.note.clone());
        let words = self.reading.reader.words(self.kind);
        let ink = Ink { rest: style.shell.text_second, full: style.shell.text };
        let sign = (self.has_reader && words.is_some()).then(|| self.sign.draw(ink, false, style));
        let words = words.filter(|_| note.is_none());
        let line = |text| div().w_full().flex_none().line_clamp(2).child(text);
        style
            .text(div(), Type::Body)
            .w_full()
            .flex_none()
            .h(self.below(style, window))
            .flex()
            .flex_col()
            .items_center()
            .children(sign.map(|sign| div().flex_none().pb(style.em(SIGN_GAP)).child(sign)))
            .children(words.map(|words| line(words).id("fingerprint").role(Name::Status)))
            .children(note.map(|note| line(note).id("note")))
    }

    /// How far the entry is from its place after a wrong answer.
    fn shake(&mut self, style: &Style, window: &Window) -> Pixels {
        let Some(at) = self.shaken.map(|shaken| shaken.elapsed().as_secs_f32() / SHAKE_STEP.as_secs_f32()) else {
            return px(0.);
        };
        let (Some([from, to]), Some(_)) =
            (SHAKE.windows(2).nth(at as usize).and_then(|two| <[f32; 2]>::try_from(two).ok()), style.time())
        else {
            self.shaken = None;
            return px(0.);
        };
        window.request_animation_frame();
        px(from + (to - from) * at.fract())
    }

    fn entry(&self, style: &Style, window: &Window, shake: Pixels) -> impl IntoElement {
        let ink = style.shell.text;
        let faint = ink.opacity(0.7);
        let written = self.secret.text();
        let shown = match self.stage {
            Stage::Asks { echo: true } => written.to_owned(),
            _ => "\u{25cf}".repeat(written.chars().count()),
        };
        let empty = written.is_empty();
        let focused = self.focus[0].is_focused(window);
        let line = style.text(div(), Type::Body).flex().min_w_0().overflow_hidden().whitespace_nowrap();
        // The end is what somebody who writes looks at.
        let line = if empty {
            line.flex_1().text_color(faint).child(self.question.clone())
        } else {
            line.flex_initial().justify_end().child(style.text(div(), Type::Body).flex_none().child(shown))
        };
        let caret = div().flex_none().w(px(1.)).h(style.em(19.)).bg(ink);
        let ring = focused.then(|| style.shell.focus_ring(false, style.entry_size().height / 2.));
        style
            .entry()
            .id("password")
            .role(Name::PasswordInput)
            .aria_label(self.question.clone())
            .track_focus(&self.focus[0])
            .relative()
            .left(shake)
            .w_full()
            .px(px(14.))
            .flex_none()
            .bg(ink.opacity(0.1))
            .when(self.stage == Stage::Looks, |entry| entry.opacity(0.5))
            .child(line)
            .when(focused && !empty, |entry| entry.child(caret))
            .children(ring)
    }

    fn button(&self, yes: bool, style: &Style, window: &Window, cx: &Context<Self>) -> Stateful<Div> {
        let label = if yes { words::AUTHENTICATE } else { words::CANCEL };
        let does = cx.listener(move |auth, _, _, cx| match yes {
            _ if !auth.is_read() => {}
            true => auth.enter(cx),
            false => auth.dismiss(cx),
        });
        dialog::button(label, &self.focus[1 + usize::from(yes)], style, window, does)
    }
}

impl Render for Auth {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let style = Look::of(cx).desktop.on(window);
        let shake = self.shake(&style, window);
        let buttons = [false, true].map(|yes| self.button(yes, &style, window, cx));
        let name = self.who.as_ref().map_or_else(SharedString::default, |who| who.shown.clone());
        div()
            .id("dialog")
            .role(Name::AlertDialog)
            .aria_label(words::AUTHENTICATION)
            .aria_description(format!("{} {name}", self.message))
            .on_key_down(cx.listener(|auth, event, window, cx| auth.key(event, window, cx)))
            .on_modifiers_changed(cx.listener(|_, _, _, cx| cx.notify()))
            .size_full()
            .bg(style.shell.surface)
            .p(PADDING)
            .flex()
            .flex_col()
            .items_center()
            .gap(SPACING)
            .text_color(style.shell.text)
            .text_center()
            .child(style.text(div(), Type::Title).flex_none().child(words::AUTHENTICATION))
            .child(self.text(&style, cx))
            .child(face::draw(self.who.as_ref().and_then(|who| who.picture.clone()), AVATAR, style.shell.text))
            .child(style.text(div(), Type::Title).flex_none().max_w_full().truncate().child(name))
            .child(self.entry(&style, window, shake))
            .child(self.notes(&style, window))
            .child(style.row().w_full().flex_none().gap(dialog::BUTTON_GAP).children(buttons))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_user_proves_it_themselves_where_they_may() {
        assert_eq!(choose(&[0, 1001, 1000], 1000), Some(1000));
        assert_eq!(choose(&[1001, 0], 1000), Some(0));
        assert_eq!(choose(&[1002, 1001], 1000), Some(1002));
        assert_eq!(choose(&[], 1000), None);
    }
}
