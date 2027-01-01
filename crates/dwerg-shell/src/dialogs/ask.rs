//! The dialogs of [`dwerg_services::agents`]: a keyring, a network, a drive or a server asks something. One is shown at a
//! time, and one of polkit's comes before it. What is written in it is in [`Secret`] and nowhere else until it is answered.

use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

use dwerg_services::{
    agents::{self, About, Answer, Asker, Event, Kind, Question, Request},
    machine::{Known, bluetooth::Wants, network::can_be_password},
};
use dwerg_ui::{
    gpui::{
        AnyElement, App, AppContext, Context, Div, Entity, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent,
        ParentElement, Pixels, Render, Role as Name, ScrollHandle, SharedString, Stateful, StatefulInteractiveElement,
        Styled, Window, div, point, prelude::FluentBuilder, px, size,
    },
    style::{Style, Type},
};
use nd_adwaita::{
    Glyph, Pointer,
    button::STROKE,
    check::{Mark, check},
    glyph,
};
use nd_icons::Icon;

use crate::{
    apps::Apps,
    dialog::{self, BUTTON_GAP, PADDING, SPACING, WIDTH},
    focus,
    icon::AppIcon,
    lock::{Private, Secret},
    look::Look,
    machine::Machine,
    model::Desktop,
    parts::{self, Driver, Part, Stop},
    surface::{State, Surface, SurfaceEvent},
};

use super::{choose, keyring, mount, pairing, secrets, transfer};

const SYMBOL: Pixels = px(40.);

fn prepare(question: &mut Question, known: &Known) -> Option<Glyph> {
    Some(match question.kind {
        Kind::Portal => return None,
        Kind::Unlock | Kind::NewPassword | Kind::Confirm => Glyph::symbolic(Icon::Lock, "system-lock-screen-symbolic"),
        Kind::Network | Kind::Vpn => secrets::network(question, known),
        Kind::Mount | Kind::Choose | Kind::Busy => Glyph::symbolic(Icon::Lock, "drive-harddisk-symbolic"),
        Kind::Pairing => pairing::prepare(question, known),
        Kind::Receive => {
            transfer::prepare(question);
            Glyph::symbolic(Icon::Download, "folder-download-symbolic")
        }
    })
}

/// So long after it can be seen, the dialog takes neither Enter nor Escape nor a press: that was for what was there before.
const READ: Duration = Duration::from_millis(500);
/// How many letters of what a program has written are shown.
const LONGEST: usize = 1000;
/// Between what belongs together.
const GAP: Pixels = px(6.);
/// More buttons than this are below each other.
const BESIDE: usize = 2;
/// The picture of what a question is about.
const PICTURE: Pixels = px(64.);

/// Whether the dialog is there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Door {
    Closed,
    Open,
    /// It is on its way out, and the next one waits for that.
    Closing,
}

/// A question as it is shown, which it still is while the dialog closes.
struct Shown {
    question: Question,
    symbol: Option<Glyph>,
    shaken: Option<Instant>,
    waiting: bool,
    about: ScrollHandle,
    hidden: Pixels,
    beside: bool,
    fields: Vec<Secret>,
    checks: Vec<bool>,
    /// Which one of each list is taken, and the keys that were pressed.
    taken: Vec<Option<usize>>,
    keys: Vec<String>,
    /// Of the fields, the checks, the rows of the lists, the keys, the dismissing button and the choices, in this order.
    focus: Vec<FocusHandle>,
    scroll: ScrollHandle,
    /// As high as the lists are, and how much of that is not seen.
    list: [Pixels; 2],
}

impl Shown {
    /// Where the rows of the lists begin in the order of the focus, and those after them.
    fn rows(&self) -> usize {
        self.fields.len() + self.checks.len()
    }

    fn keys(&self) -> usize {
        self.rows() + self.question.lists.iter().map(|list| list.rows.len()).sum::<usize>()
    }

    fn dismisses(&self) -> usize {
        self.keys() + self.keys.len()
    }

    fn shows_password(&self) -> bool {
        self.checks.get(self.question.checks.len()) == Some(&true)
    }

    fn password(&self) -> Option<(&str, &str)> {
        if self.question.kind != Kind::NewPassword {
            return None;
        }
        let [first, again] = self.fields.as_slice() else { return None };
        Some((first.text(), again.text()))
    }

    fn default_choice(&self) -> bool {
        !matches!(self.question.kind, Kind::Portal | Kind::Busy | Kind::Choose)
            && self.question.choices.len() == 1
            && self.question.cancel.is_some()
    }

    fn valid(&self) -> bool {
        if self.waiting {
            return false;
        }
        if let Some(About::Network { security: Some(security), .. }) = &self.question.about {
            return self.fields.len() == 1 && can_be_password(*security, self.fields[0].text());
        }
        if self.question.kind == Kind::Portal {
            return true;
        }
        if let Some((first, again)) = self.password() {
            return !first.is_empty() && first == again;
        }
        if let Some(About::Pairing { wants: wants @ (Wants::Pin | Wants::Number), .. }) = &self.question.about {
            return self.fields.first().is_some_and(|field| wants.takes(field.text()));
        }
        if self.question.kind == Kind::Mount {
            let anonymous = self
                .question
                .checks
                .iter()
                .zip(&self.checks)
                .any(|(check, on)| check.label == "Connect Anonymously" && *on);
            return anonymous
                || self.question.fields.iter().zip(&self.fields).all(|(of, field)| match of.label.as_str() {
                    "Domain" => true,
                    "PIM" => field.text().is_empty() || field.text().parse::<u32>().is_ok(),
                    _ => !field.text().is_empty(),
                });
        }
        self.fields.iter().all(|field| !field.text().is_empty())
    }

    /// Whether each required field and list has an answer.
    fn is_ready(&self) -> bool {
        self.valid() && self.taken.iter().all(Option::is_some)
    }

    /// Brings a row that has the focus into the view.
    fn reveal(&self, style: &Style, window: &Window) {
        let row = (self.rows()..self.keys()).find(|at| self.focus[*at].is_focused(window));
        let Some(row) = row.map(|at| at - self.rows()) else { return };
        let (top, [high, hidden]) = (choose::top(&self.question.lists, row, style), self.list);
        let past = -self.scroll.offset().y;
        let least = top + choose::row_height(style) - (high - hidden);
        let past = past.min(top).max(least).clamp(px(0.), hidden);
        self.scroll.set_offset(point(px(0.), -past));
    }
}

/// The dialog. It is kept closed while nothing is asked.
pub struct Asks {
    desktop: Entity<Desktop>,
    machine: Entity<Machine>,
    apps: Entity<Apps>,
    /// The first one is shown.
    requests: VecDeque<Request>,
    shown: Option<Shown>,
    /// For as long as it has requests.
    private: Option<Private>,
    /// The dialog's own, which one without a field begins with.
    all: FocusHandle,
    surface: Option<Surface>,
    door: Door,
    /// Since when it can be seen.
    seen: Option<Instant>,
}

/// Makes the dialog, closed, and has everything but polkit ask through it for as long as the shell is there. The shell has
/// to have started, since that sets the [`Look`].
pub fn start(desktop: Entity<Desktop>, machine: Entity<Machine>, apps: Entity<Apps>, cx: &mut App) -> Entity<Asks> {
    let (asks, asker) = listen(desktop, machine, apps, cx);
    cx.background_spawn(agents::serve(asker)).detach();
    asks
}

/// Opens the same queue for callers in this process.
pub fn listen(
    desktop: Entity<Desktop>,
    machine: Entity<Machine>,
    apps: Entity<Apps>,
    cx: &mut App,
) -> (Entity<Asks>, Asker) {
    let asks = cx.new(|cx| {
        cx.observe(&desktop, |asks: &mut Asks, _, cx| asks.take_turns(cx)).detach();
        cx.observe(&apps, |asks: &mut Asks, _, cx| {
            if asks.shown.is_some() {
                cx.notify();
            }
        })
        .detach();
        Asks {
            desktop,
            machine,
            apps,
            requests: VecDeque::new(),
            shown: None,
            private: None,
            all: cx.focus_handle(),
            surface: None,
            door: Door::Closed,
            seen: None,
        }
    });
    let desktop = asks.read(cx).desktop.clone();
    super::keep(&asks, &desktop, cx);

    let (asker, events) = agents::channel();
    let hears = asks.downgrade();
    cx.spawn(async move |cx| {
        while let Ok(event) = events.recv().await {
            if hears.update(cx, |asks, cx| asks.hear(event, cx)).is_err() {
                return;
            }
        }
    })
    .detach();
    (asks, asker)
}

impl super::AgentDialog for Asks {
    const NAME: &'static str = "ask";

    fn surface(&self) -> Option<&Surface> {
        self.surface.as_ref()
    }

    fn set_surface(&mut self, surface: Option<Surface>, cx: &mut Context<Self>) {
        self.surface = surface;
        self.door = Door::Closed;
        self.seen = None;
        self.shown = None;
        if self.surface.is_some() {
            self.show(cx);
        }
    }

    fn event(&mut self, event: SurfaceEvent, cx: &mut Context<Self>) {
        match event {
            SurfaceEvent::Settled(State::Closed) => {
                self.door = Door::Closed;
                self.shown = None;
                // The next one, or the same when something else had closed it.
                self.show(cx);
            }
            SurfaceEvent::Seen(seen) => {
                self.seen = (seen && self.door == Door::Open).then(Instant::now);
                if let Some(shown) = &mut self.shown
                    && shown.shaken.is_some()
                    && seen
                {
                    shown.shaken = self.seen;
                    cx.notify();
                }
            }
            _ => {}
        }
    }
}

impl Asks {
    fn hear(&mut self, event: Event, cx: &mut Context<Self>) {
        match event {
            Event::Asked(request) => {
                let of = request.question.replaces;
                match self.requests.iter().position(|before| Some(before.id) == of) {
                    Some(at) => {
                        self.requests[at] = *request;
                        if at == 0 && self.door != Door::Closing {
                            self.show(cx);
                        }
                    }
                    None => {
                        self.requests.push_back(*request);
                        if self.requests.len() == 1 && self.door == Door::Closed {
                            self.show(cx);
                        }
                    }
                }
            }
            Event::Withdrawn(id) => match self.requests.iter().position(|request| request.id == id) {
                Some(0) => drop(self.end(false, cx)),
                Some(at) => drop(self.requests.remove(at)),
                None => {}
            },
            // It has a notification.
            Event::Received(_) => {}
        }
    }

    /// Makes room for polkit, and comes back after it. What was written is gone then.
    fn take_turns(&mut self, cx: &mut Context<Self>) {
        match (self.desktop.read(cx).is_proving(), self.door) {
            (true, Door::Open) => {
                self.surface.iter().for_each(Surface::withdraw);
                (self.door, self.seen) = (Door::Closing, None);
            }
            (false, Door::Closed) if self.shown.is_none() => self.show(cx),
            _ => {}
        }
    }

    /// Takes the first request away and closes the dialog, which shows the next one after that.
    fn end(&mut self, is_answered: bool, cx: &mut Context<Self>) -> Option<Request> {
        let request = self.requests.pop_front();
        self.seen = None;
        self.shown.iter_mut().flat_map(|shown| &mut shown.fields).for_each(Secret::clear);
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
            self.desktop.update(cx, |desktop, cx| desktop.set_agents_ask(false, cx));
        }
        if self.door == Door::Closed {
            // It had not opened yet, so nothing says that it is closed.
            self.shown = None;
            self.show(cx);
        }
        cx.notify();
        request
    }

    fn answer(&mut self, choice: usize, cx: &mut Context<Self>) {
        let is_open = self.door == Door::Open;
        let Some(shown) = self.shown.as_mut().filter(|_| is_open) else { return };
        if !shown.is_ready() {
            shown.shaken = Some(Instant::now());
            cx.notify();
            return;
        }
        let values = shown.fields.iter_mut().map(Secret::take).collect();
        let answer = Answer {
            choice,
            values,
            checks: shown.checks[..shown.question.checks.len()].to_vec(),
            lists: shown.taken.clone(),
            keys: shown.keys.clone(),
        };
        if shown.question.kind == Kind::Unlock
            && let Some(request) = self.requests.front()
        {
            // Only gcr knows when it has finished checking the password.
            shown.waiting = true;
            if let Some(reveal) = shown.checks.get_mut(shown.question.checks.len()) {
                *reveal = false;
            }
            request.answer(answer);
            cx.notify();
        } else if let Some(request) = self.end(true, cx) {
            request.answer(answer);
        }
    }

    /// Shows the first request, in an open dialog as well.
    fn show(&mut self, cx: &mut Context<Self>) {
        let (Some(request), Some(surface)) = (self.requests.front(), self.surface.clone()) else { return };
        if self.desktop.read(cx).is_proving() {
            return;
        }
        let (id, mut question) = (request.id, request.question.clone());
        let desktop = self.desktop.read(cx);
        let owner = question.caller.as_deref().and_then(|app| {
            desktop
                .recent()
                .find(|(_, window)| {
                    window.app_id == app
                        && !window.minimized
                        && desktop.workspaces.get(&window.workspace).is_some_and(|workspace| workspace.active)
                })
                .map(|(id, _)| id)
        });
        let symbol = prepare(&mut question, self.machine.read(cx).known());
        let retry = matches!(question.kind, Kind::Unlock | Kind::NewPassword) && question.note.is_some()
            || matches!(question.about, Some(About::Network { retry: true, .. }));
        let shaken = retry.then(Instant::now);
        let field = |value: &str| {
            let mut field = Secret::default();
            field.write(value);
            field
        };
        let fields: Vec<_> = question.fields.iter().map(|of| field(&of.value)).collect();
        let mut checks: Vec<_> = question.checks.iter().map(|check| check.on).collect();
        if question.fields.iter().any(|field| field.hidden) {
            checks.push(false);
        }
        let taken = question.lists.iter().map(|list| list.taken).collect();
        let keys: Vec<_> = question.keys.iter().map(|keys| keys.value.clone()).collect();
        let rows: usize = question.lists.iter().map(|list| list.rows.len()).sum();
        let count = fields.len() + checks.len() + rows + keys.len() + 1 + question.choices.len();
        let focus: Vec<_> = (0..count).map(|_| cx.focus_handle().tab_stop(true)).collect();
        // The first thing to write is what is not known yet.
        let first = fields.iter().position(|field| field.text().is_empty()).unwrap_or_default();
        let first = if fields.is_empty() { self.all.clone() } else { focus[first].clone() };
        let (scroll, list) = (ScrollHandle::new(), [px(0.); 2]);
        self.shown = Some(Shown {
            question,
            symbol,
            shaken,
            waiting: request.answered(),
            about: ScrollHandle::new(),
            hidden: px(0.),
            beside: true,
            fields,
            checks,
            taken,
            keys,
            focus,
            scroll,
            list,
        });
        self.private.get_or_insert_with(Private::begin);
        self.desktop.update(cx, |desktop, cx| desktop.set_agents_ask(true, cx));
        if self.door == Door::Open {
            self.seen = Some(Instant::now());
        }
        cx.notify();
        let asks = cx.weak_entity();
        // The height of the text needs the window, which can not be read while a window is what called this.
        cx.defer(move |cx| {
            let done = surface.window().update(cx, |_, window, cx| {
                let height =
                    asks.update(cx, |asks, cx| asks.height(&Look::of(cx).desktop.on(window), window, cx, None))?;
                let frame = owner.map(|target| {
                    let rect = dwerg_ui::gpui::Bounds { origin: Default::default(), size: size(WIDTH, height) };
                    let mut frame = Part::new(
                        parts::Kind::Frame,
                        Driver::Track,
                        Default::default(),
                        vec![(0, Stop::picture(rect))],
                    );
                    frame.target = target;
                    frame
                });
                parts::set(surface.role(), frame.as_slice());
                dialog::open(surface, height, &first, window, cx, move |surface, cx| {
                    let opens = |asks: &mut Self, cx: &mut Context<Self>| {
                        let is_asked = asks.requests.front().is_some_and(|request| request.id == id);
                        if !is_asked || asks.door != Door::Closed {
                            return;
                        }
                        // Polkit can take the keyboard between fitting the window and its first frame.
                        if asks.desktop.read(cx).is_proving() {
                            asks.shown = None;
                            return;
                        }
                        asks.door = Door::Open;
                        surface.open();
                    };
                    asks.update(cx, opens).ok();
                });
                anyhow::Ok(())
            });
            if let Err(error) = done.and_then(|done| done) {
                tracing::error!("nobody can be asked: {error:#}");
            }
        });
    }

    fn is_read(&self) -> bool {
        self.seen.is_some_and(|seen| seen.elapsed() >= READ)
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let is_read = self.is_read();
        let Some(shown) = &mut self.shown else { return };
        let (key, modifiers) = (event.keystroke.key.as_str(), event.keystroke.modifiers);
        if shown.waiting && key != "escape" {
            cx.stop_propagation();
            return;
        }
        let at = shown.focus.iter().position(|focus| focus.is_focused(window)).unwrap_or(usize::MAX);
        let count = shown.fields.len();
        let confirms = shown.default_choice() && at == usize::MAX;
        let ready = shown.is_ready();
        // Which keys are to be pressed, where the focus is on some.
        let keys = (shown.keys()..shown.dismisses()).contains(&at).then(|| at - shown.keys());
        let shortcuts = !shown.keys.is_empty() && (at == usize::MAX || keys.is_some());
        match (key, shown.fields.get_mut(at)) {
            ("escape", _) if is_read => drop(self.end(true, cx)),
            ("escape", _) => {}
            ("enter", _) if shortcuts && modifiers == Default::default() => {
                if is_read && !event.is_held {
                    self.answer(0, cx);
                }
            }
            _ if let Some(keys) = keys.filter(|_| !is_way_out(event)) => {
                if key == "backspace" && modifiers == Default::default() {
                    shown.keys[keys].clear();
                } else if let Some(pressed) = choose::pressed(&event.keystroke) {
                    shown.keys[keys] = pressed.to_string();
                }
            }
            ("enter", None) if confirms && is_read && !event.is_held => self.answer(0, cx),
            ("pageup" | "pagedown", _) if shown.hidden > px(0.) => {
                let step = if key == "pageup" { 80. } else { -80. };
                let y = (shown.about.offset().y + px(step)).clamp(-shown.hidden, px(0.));
                shown.about.set_offset(point(px(0.), y));
            }
            ("up", None) => window.focus_prev(cx),
            ("down", None) => window.focus_next(cx),
            ("tab", _) => {
                focus::step(event, Look::of(cx).desktop.is_rtl(), window, cx);
            }
            ("enter", Some(_)) if !is_read || event.is_held => {}
            ("enter", Some(_)) if (!ready || shown.question.kind == Kind::Portal) && at + 1 < count => {
                shown.focus[at + 1].focus(window, cx)
            }
            ("enter", Some(_)) => self.answer(0, cx),
            ("backspace", Some(field)) if modifiers.control => field.clear(),
            ("backspace", Some(field)) => field.erase(),
            (_, Some(_)) if modifiers.control || modifiers.alt || modifiers.platform => {}
            (_, Some(field)) => {
                if let Some(text) = &event.keystroke.key_char {
                    field.write(text);
                }
            }
            (_, None) => {
                if !focus::step(event, Look::of(cx).desktop.is_rtl(), window, cx) {
                    return;
                }
            }
        }
        if let Some(shown) = &self.shown {
            shown.reveal(&Look::of(cx).desktop.on(window), window);
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// As high as its texts need, where the lowest output has room for that.
    fn height(&mut self, style: &Style, window: &Window, cx: &App, room: Option<Pixels>) -> Pixels {
        let Some(shown) = &mut self.shown else { return px(1.) };
        let question = &shown.question;
        let wide = WIDTH - PADDING * 2.;
        let high = |text: &str, step| style.text_height(&dialog::clean(text, LONGEST).into(), step, wide, window);
        let line = high("A", Type::Body);
        let list = |count: usize, high: Pixels| (count > 0).then(|| high * count as f32 + GAP * (count - 1) as f32);
        let buttons = question.choices.len() + usize::from(question.cancel.is_some());
        shown.beside = buttons <= BESIDE
            && (question.kind == Kind::Portal
                || buttons == 1
                || question.cancel.iter().chain(&question.choices).all(|label| {
                    style.text_width(&plain(label), Type::Title, window) <= (wide - BUTTON_GAP) / 2. - px(16.)
                }));
        let rows = if shown.beside { 1 } else { buttons };
        let title = if shown.symbol.is_some() { Type::Heading } else { Type::Title };
        let processes = list(question.processes.len(), style.em(32.));
        let message = (!question.message.is_empty()).then(|| high(&question.message, Type::Body));
        let lists = choose::height(&question.lists, style);
        let parts = [
            (!question.icon.is_empty()).then_some(PICTURE),
            shown.symbol.map(|_| SYMBOL),
            Some(high(&question.title, title)),
            has_app(question).then(|| high("A", Type::Title)),
            message,
            processes,
            pairing::code(question).map(|_| style.em(40.)),
            shown.password().map(|_| style.em(15.)),
            question.note.as_ref().map(|note| high(note, Type::Body)),
            list(question.fields.len(), style.entry_size().height),
            list(shown.checks.len(), line.max(style.shell.look.check_size)),
            (!question.lists.is_empty()).then(|| lists.min(choose::MOST)),
            list(question.keys.len(), choose::row_height(style)),
            Some(dialog::button_height(style) * rows as f32 + BUTTON_GAP * (rows - 1) as f32),
        ];
        let count = parts.iter().flatten().count();
        let all = parts.into_iter().flatten().sum::<Pixels>() + PADDING * 2. + SPACING * (count - 1) as f32;
        let lowest = self.desktop.read(cx).outputs.values().map(|output| output.size.1).min();
        let fits = lowest.map_or(all, |lowest| all.min(px(lowest as f32) - PADDING * 2.)).ceil();
        let fits = room.map_or(fits, |room| room.min(fits));
        let about = message.unwrap_or_default()
            + processes.unwrap_or_default()
            + if message.is_some() && processes.is_some() { SPACING } else { px(0.) };
        let missing = (all - fits).max(px(0.));
        let space = lists.min(choose::MOST);
        let seen = (space - missing).max(space.min(choose::row_height(style)));
        shown.hidden = (missing - (space - seen)).clamp(px(0.), about);
        shown.list = [lists, lists - seen];
        fits
    }

    fn field(at: usize, shown: &Shown, style: &Style, window: &Window, shake: Pixels) -> Stateful<Div> {
        let (of, written, focus) = (&shown.question.fields[at], shown.fields[at].text(), &shown.focus[at]);
        let ink = style.shell.text;
        let label = SharedString::from(of.label.clone());
        let text = if of.hidden && !shown.shows_password() {
            "\u{25cf}".repeat(written.chars().count())
        } else {
            written.to_owned()
        };
        let line = style.text(div(), Type::Body).flex().min_w_0().overflow_hidden().whitespace_nowrap();
        // The end is what somebody who writes looks at.
        let line = if text.is_empty() {
            line.flex_1().text_color(style.shell.text_second).child(label.clone())
        } else {
            line.flex_initial().justify_end().child(style.text(div(), Type::Body).flex_none().child(text))
        };
        let caret = div().flex_none().w(px(1.)).h(style.em(19.)).bg(ink);
        let is_focused = focus.is_focused(window);
        style
            .entry()
            .id(("field", at))
            .role(if of.hidden { Name::PasswordInput } else { Name::TextInput })
            .aria_label(label)
            .track_focus(focus)
            .relative()
            .left(shake)
            .w_full()
            .px(px(14.))
            .flex_none()
            .bg(ink.opacity(0.1))
            .child(line)
            .child(dwerg_ui::field::private_input(focus))
            .when(is_focused && !written.is_empty(), |entry| entry.child(caret))
            .children(dialog::outline(style, style.entry_size().height / 2., is_focused))
    }

    fn check(at: usize, shown: &Shown, style: &Style, window: &Window, cx: &Context<Self>) -> Stateful<Div> {
        let focus = &shown.focus[shown.fields.len() + at];
        let label = shown.question.checks.get(at).map_or_else(
            || {
                SharedString::from(if shown.question.fields.iter().filter(|field| field.hidden).count() == 1 {
                    "Show Password"
                } else {
                    "Show Passwords"
                })
            },
            |check| dialog::clean(&check.label, LONGEST).into(),
        );
        let mark = if shown.checks[at] { Mark::On } else { Mark::Off };
        let turns = cx.listener(move |asks, _, _, cx| {
            if let Some(on) =
                asks.shown.as_mut().filter(|shown| !shown.waiting).and_then(|shown| shown.checks.get_mut(at))
            {
                *on = !*on;
                cx.notify();
            }
        });
        let ring = focus.is_focused(window).then(|| style.shell.focus_ring(style.high_contrast, GAP));
        let row = style.text(style.row(), Type::Body).id(("check", at)).relative().flex_none().gap(px(8.));
        row.role(Name::CheckBox)
            .aria_toggled(shown.checks[at].into())
            .aria_label(label.clone())
            .track_focus(focus)
            .on_click(turns)
            .child(check(&style.shell.look, mark, &Pointer::REST))
            .child(div().min_w_0().truncate().child(label))
            .children(ring)
    }

    fn lists(shown: &Shown, style: &Style, window: &Window, cx: &Context<Self>) -> Option<Div> {
        if shown.question.lists.is_empty() {
            return None;
        }
        let mut number = 0;
        let mut rows = Vec::new();
        for (list, of) in shown.question.lists.iter().enumerate() {
            if !of.label.is_empty() {
                rows.push(choose::label(&of.label, style).into_any_element());
            }
            for (at, row) in of.rows.iter().enumerate() {
                let takes = cx.listener(move |asks, _, _, cx| {
                    if let Some(taken) = asks.shown.as_mut().and_then(|shown| shown.taken.get_mut(list)) {
                        *taken = Some(at);
                        cx.notify();
                    }
                });
                let (focus, is_taken) = (&shown.focus[shown.rows() + number], shown.taken[list] == Some(at));
                let row = choose::row(number, row, is_taken, focus, style, window, cx);
                rows.push(row.on_click(takes).into_any_element());
                number += 1;
            }
        }
        let rows = div().flex().flex_col().gap(choose::GAP).children(rows);
        let [high, hidden] = shown.list;
        let moved = cx.listener(|_, _, _, cx| cx.notify());
        Some(dialog::scrolled(rows, &shown.scroll, hidden, style, moved).flex_none().h(high - hidden))
    }

    fn keys(at: usize, shown: &Shown, style: &Style, window: &Window, cx: &Context<Self>) -> Stateful<Div> {
        let focus = shown.focus[shown.keys() + at].clone();
        let row = choose::keys(at, &shown.question.keys[at].label, &shown.keys[at], &focus, style, window);
        row.on_click(cx.listener(move |_, _, window, cx| {
            focus.focus(window, cx);
            cx.notify();
        }))
    }

    fn buttons(shown: &Shown, style: &Style, window: &Window, cx: &Context<Self>) -> Div {
        let question = &shown.question;
        let dismisses = question.cancel.iter().map(|label| (None, label));
        let mut all: Vec<_> =
            dismisses.chain(question.choices.iter().enumerate().map(|(at, of)| (Some(at), of))).collect();
        let is_beside = shown.beside;
        if question.kind != Kind::Portal {
            all.sort_by_key(|(choice, label)| {
                let cancel = choice.is_none() || plain(label) == "Cancel";
                if is_beside { !cancel } else { cancel }
            });
        }
        let button = |(choice, label): (Option<usize>, &String)| {
            let focus = &shown.focus[shown.dismisses() + choice.map_or(0, |choice| choice + 1)];
            let does = cx.listener(move |asks, _, _, cx| match choice {
                _ if !asks.is_read() => {}
                Some(choice) => asks.answer(choice, cx),
                None => drop(asks.end(true, cx)),
            });
            let button = match choice {
                Some(index) if mount::destructive(question, index) => {
                    dialog::danger(plain(label), focus, style, window, does)
                }
                Some(_) if shown.default_choice() => {
                    dialog::filled(plain(label), focus, style.shell.accent, style, window, does)
                        .text_color(style.shell.on_accent)
                }
                _ => dialog::button(plain(label), focus, style, window, does),
            };
            let button = button.when(choice.is_some() && !shown.is_ready(), dialog::unavailable);
            if is_beside { button } else { button.flex_none().w_full() }
        };
        let buttons = all.into_iter().map(button);
        let place = if is_beside { style.row() } else { div().flex().flex_col() };
        place.w_full().flex_none().gap(BUTTON_GAP).children(buttons)
    }
}

fn has_app(question: &Question) -> bool {
    question.app.is_some()
        || matches!(
            question.kind,
            Kind::Unlock | Kind::NewPassword | Kind::Confirm | Kind::Mount | Kind::Busy | Kind::Choose
        )
}

/// Whether a press goes to the next thing instead of being the keys that are wanted.
fn is_way_out(event: &KeyDownEvent) -> bool {
    let (key, held) = (event.keystroke.key.as_str(), event.keystroke.modifiers);
    let is_alone = !held.control && !held.alt && !held.platform;
    is_alone && (key == "tab" || !held.shift && matches!(key, "up" | "down"))
}

/// A label without the sign that GTK draws a line under the next letter for.
fn plain(label: &str) -> SharedString {
    dialog::clean(&label.replacen('_', "", 1), LONGEST).into()
}

impl Render for Asks {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let style = Look::of(cx).desktop.on(window);
        let card = div().id("dialog").role(Name::AlertDialog).track_focus(&self.all).size_full();
        let card = card.bg(style.shell.surface).p(PADDING).flex().flex_col().gap(SPACING);
        let card = card.text_color(style.shell.text).text_center();
        self.height(&style, window, cx, Some(window.viewport_size().height));
        let Some(shown) = &mut self.shown else { return card };
        let shake = dialog::shake(&mut shown.shaken, &style, window);
        let shown = &*shown;
        let question = &shown.question;
        let text = |text: &str| SharedString::from(dialog::clean(text, LONGEST));
        let line = |text| style.text(div(), Type::Body).flex_none().child(text);
        let list = |rows: Vec<AnyElement>| {
            (!rows.is_empty()).then(|| div().w_full().flex_none().flex().flex_col().gap(GAP).children(rows))
        };
        let process = |of: &agents::Process| mount::process(of, &style);
        let processes = question.processes.iter().map(|of| process(of).into_any_element()).collect();
        let message = (!question.message.is_empty()).then(|| line(text(&question.message)));
        // Only this can be longer than there is room for.
        let about = div().w_full().flex().flex_col().gap(SPACING);
        let about = about.children(message).children(list(processes));
        let about = if shown.hidden > px(0.) {
            let moved = cx.listener(|_, _, _, cx| cx.notify());
            let scrolled = dialog::scrolled(about, &shown.about, shown.hidden, &style, moved);
            div().id("about").w_full().flex_1().min_h_0().flex().flex_col().child(scrolled.flex_1())
        } else {
            about.id("about").flex_none()
        };
        let has_about = !question.message.is_empty() || !question.processes.is_empty();
        let fields = (0..shown.fields.len()).map(|at| Self::field(at, shown, &style, window, shake).into_any_element());
        let checks = (0..shown.checks.len()).map(|at| Self::check(at, shown, &style, window, cx).into_any_element());
        let keys = (0..shown.keys.len()).map(|at| Self::keys(at, shown, &style, window, cx).into_any_element());
        let picture = (!question.icon.is_empty()).then(|| {
            let icon = AppIcon::new(&question.icon.clone().into(), PICTURE, window, cx).ink(style.shell.text).draw();
            div().flex_none().w_full().flex().justify_center().child(div().size(PICTURE).child(icon))
        });
        let app_name = has_app(question).then(|| {
            if let Some(app) = &question.app {
                return dialog::plain(&app.name);
            }
            let id = question.caller.as_deref().unwrap_or_default();
            let known = self.apps.read(cx).installed().and_then(|apps| apps.get(id.trim_end_matches(".desktop")));
            let name = dialog::plain(known.map_or(id, |app| &app.name));
            SharedString::from(format!("Requested by {name}"))
        });
        let app = app_name.as_ref().map(|name| {
            style
                .text(div(), Type::Title)
                .id("app")
                .role(Name::Label)
                .aria_value(name.clone())
                .flex_none()
                .truncate()
                .child(name.clone())
        });
        let symbol = shown.symbol.map(|symbol| {
            div().flex_none().flex().justify_center().h(SYMBOL).child(glyph(symbol, SYMBOL, style.shell.text, STROKE))
        });
        let title = if symbol.is_some() { Type::Heading } else { Type::Title };
        let strength = shown.password().map(|(password, again)| {
            style
                .text(div(), Type::Caption)
                .flex_none()
                .id("strength")
                .role(Name::Status)
                .child(keyring::hint(password, again))
        });
        let mut description = Vec::new();
        if let Some(name) = app_name {
            description.push(format!("{name}."));
        }
        if !question.message.is_empty() {
            description.push(dialog::clean(&question.message, LONGEST));
        }
        if let Some((code, _)) = pairing::code(question) {
            description.push(pairing::spoken(code));
        }
        card.aria_label(text(&question.title))
            .aria_description(description.join(" "))
            .on_key_down(cx.listener(|asks, event, window, cx| asks.key(event, window, cx)))
            .children(picture)
            .children(symbol)
            .child(style.text(div(), title).flex_none().child(text(&question.title)))
            .children(app)
            .children(has_about.then_some(about))
            .children(question.note.as_ref().map(|note| line(text(note)).id("note").role(Name::Status)))
            .children(pairing::code(question).map(|code| pairing::digits(code, &style)))
            .children(list(fields.collect()))
            .children(strength)
            .children(list(checks.collect()))
            .children(Self::lists(shown, &style, window, cx))
            .children(list(keys.collect()))
            .child(Self::buttons(shown, &style, window, cx))
    }
}
