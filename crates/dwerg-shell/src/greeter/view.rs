//! What a display shows of the login screen: the time everywhere, and the prompt on one of them.

use std::time::Duration;

use dwerg_ui::{
    caret_popup::scaled,
    gpui::{
        AnyElement, App, AppContext, Context, DisplayId, Div, Entity, FocusHandle, FontWeight, Hsla,
        InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement, Pixels, Point, Render, Role as Name,
        ScrollDelta, ScrollEvent, ScrollHandle, SharedString, Size, Stateful, StatefulInteractiveElement, Styled, Task,
        TouchPhase, Window, black, deferred, div, img, point, prelude::FluentBuilder, px, relative, rgb, white,
    },
    style::{Style, Type},
};
use nd_adwaita::{Glyph, Pointer, glyph};
use nd_icons::Icon;

use super::{
    Asks, Greeter, Person, Stage, Who,
    corner::Open,
    list::{List, ROWS},
    motion::{self, Beginning, Change, Circle, Fade, Flight, Kind, Middle, Rows, Seen, picture},
    reader::{Page, first_line},
    thumb::Grab,
    tip::{self, Of, Tip},
};
use crate::{
    lock::view::{Asked, BUSY, Entry, clock, dots, hint, places, portrait as face},
    look::Look,
    menu::{Menu, Row, Sheet},
    words,
};

/// Behind the initials of somebody without a picture, by their number.
const SWATCHES: [u32; 4] = [0x613583, 0x1a5f9e, 0x814112, 0x24604e];
const NOBODY: u32 = 0x414148;
/// Behind a control where the wallpaper may not come through.
const SOLID: u32 = 0x1e1e20;

/// Between two rows of the list, and between its last one and what is below it.
const GAP: Pixels = px(4.);
const FOOTER: Pixels = px(12.);
/// The middle of the list, as a share of the display's height.
pub(super) const MIDDLE: f32 = 0.56;
/// What stays free at the ends of the display and below the time.
pub(super) const EDGE: Pixels = px(24.);
/// How far below the name the choice of desktop is, and where the last one did not start.
const CHOICE: f32 = 140.;
const CHOICE_FAILED: f32 = 80.;
const ROW_RADIUS: Pixels = px(20.);
/// How large the picture in a row is.
const ROW_FACE: f32 = 48.;
/// What is seen beside the rows while they scroll: the ring of one at the edge.
const BESIDE: Pixels = px(4.);

/// The login screen on one display.
pub struct Screen {
    pub(super) greeter: Entity<Greeter>,
    display: DisplayId,
    /// What is written in, or the list.
    focus: FocusHandle,
    submit: FocusHandle,
    switch: FocusHandle,
    /// Nothing that can be used.
    gone: FocusHandle,
    pub(super) desktop: FocusHandle,
    pub(super) layout: FocusHandle,
    pub(super) access: FocusHandle,
    pub(super) power: FocusHandle,
    /// Those of the question whether the machine is to end.
    pub(super) cancel: FocusHandle,
    pub(super) confirm: FocusHandle,
    /// What opens the whole of a message, and those of the message.
    read: FocusHandle,
    pub(super) text: FocusHandle,
    pub(super) close: FocusHandle,
    pub(super) scroll: ScrollHandle,
    pub(super) grab: Option<Grab>,
    pub(super) tip: Tip,
    /// The menu that is open.
    pub(super) menu: Option<(Open, Entity<Menu>)>,
    /// Lines that a wheel has turned and that are no whole row yet.
    turned: f32,
    /// Nobody has done anything for a moment, and is told what to do.
    hints: bool,
    idle: Option<Task<()>>,
    middle: Middle,
    /// What was there last, for as long as it can be seen on its way out.
    past: Past,
    flight: Option<Flight>,
    rows: Option<Rows>,
    pub(super) menus: Fade<Open, Entity<Menu>>,
    pub(super) tips: Fade<Of, ()>,
    notes: Fade<Notes, ()>,
    busy: Fade<(), ()>,
    corner: Fade<(), ()>,
    veil: Fade<(), ()>,
    begins: Beginning,
    /// What the prompt asks and what it has asked before that, and whether something is written over it.
    steps: Fade<Step, bool>,
    /// What makes the wallpaper darker for more contrast.
    wash: Fade<(), ()>,
}

/// What the prompt is about, without anything that is written in it.
#[derive(Clone)]
struct Form {
    who: Who,
    title: SharedString,
    question: SharedString,
    stage: Stage,
    sent: usize,
    note: Option<SharedString>,
    is_expired: bool,
    failed: Option<usize>,
    /// Whether there is a choice of desktop, and the one that is opened.
    choice: Option<Option<usize>>,
}

impl Form {
    fn of(greeter: &Greeter) -> Self {
        Self {
            who: greeter.who.clone(),
            title: greeter.title(),
            question: greeter.question.clone(),
            stage: greeter.stage,
            sent: greeter.sent,
            note: greeter.note.clone(),
            is_expired: greeter.expired,
            failed: greeter.failed.flatten(),
            choice: greeter.choice().map(|(_, at)| at),
        }
    }

    fn person(&self) -> Option<&Person> {
        if let Who::Listed(person) = &self.who { Some(person) } else { None }
    }

    /// Whether it takes nothing.
    fn is_busy(&self) -> bool {
        matches!(self.stage, Stage::Looks | Stage::Opens)
    }

    fn is_secret(&self) -> bool {
        self.who != Who::Unlisted && self.stage != Stage::Asks { echo: true }
    }
}

/// What changes in the prompt from one question to the next, while the rest stays where it is.
#[derive(Clone, PartialEq)]
struct Step {
    title: SharedString,
    question: SharedString,
    names: bool,
}

impl Step {
    fn of(form: &Form, style: &Style, window: &Window) -> Self {
        let question = match Screen::is_long(form, style, window).0 {
            true if form.is_secret() => words::PASSWORD.into(),
            true => words::ANSWER.into(),
            false => form.question.clone(),
        };
        Self { title: form.title.clone(), question, names: form.who == Who::Unlisted }
    }

    fn asks(&self, share: f32) -> Asked {
        let icon = if self.names {
            (Icon::User, "avatar-default-symbolic")
        } else {
            (Icon::Lock, "system-lock-screen-symbolic")
        };
        Asked { question: self.question.clone(), icon, share }
    }
}

#[derive(Default)]
struct Past {
    form: Option<Form>,
    list: Option<List>,
    message: Option<SharedString>,
    asks: Option<Asks>,
}

/// What is to be known below the entry.
#[derive(Clone, Debug, Default, PartialEq)]
struct Notes {
    lines: Vec<SharedString>,
    /// The last one goes on, and all of it can be read.
    more: Option<SharedString>,
}

/// How long nobody does anything before the hint comes.
const HINTS: Duration = Duration::from_secs(4);

/// What everything here is drawn on.
pub(super) struct Paper<'a> {
    pub style: &'a Style,
    pub window: &'a Window,
    /// The user needs more contrast than there is.
    contrast: bool,
    /// What has the keyboard in place of everything in something that is only on its way out.
    gone: Option<&'a FocusHandle>,
    /// How large a card is on its way.
    pub scale: f32,
}

impl Paper<'_> {
    /// A fill that lets the wallpaper through, where the user can do with that.
    pub fn behind(&self, fill: Hsla) -> Hsla {
        if self.contrast { Hsla::from(rgb(SOLID)).blend(fill) } else { fill }
    }

    /// What takes the keyboard for a control.
    pub fn focus<'b>(&'b self, control: &'b FocusHandle) -> &'b FocusHandle {
        self.gone.unwrap_or(control)
    }

    pub fn is_live(&self) -> bool {
        self.gone.is_none()
    }

    /// Round whatever has the keyboard.
    pub fn ring(&self, focus: &FocusHandle, radius: Pixels) -> Option<Div> {
        let shell = &self.style.shell;
        focus.is_focused(self.window).then(|| {
            if self.contrast {
                nd_adwaita::ring::outline(shell.look.grid, shell.focus, radius, px(-3.), px(3.))
            } else {
                shell.focus_ring(false, radius)
            }
        })
    }
}

/// Where the list is, and how much of it.
pub(super) struct Room {
    top: Pixels,
    row: Pixels,
    pub(super) rows: usize,
    wide: Pixels,
}

impl Screen {
    pub fn new(greeter: Entity<Greeter>, display: DisplayId, window: &mut Window, cx: &mut App) -> Entity<Self> {
        cx.new(|cx| {
            cx.observe_in(&greeter, window, Self::follow).detach();
            let [focus, submit, switch, desktop, layout, access, power, cancel, confirm, read, text, close] =
                [(); 12].map(|()| cx.focus_handle().tab_stop(true));
            window.focus(&focus, cx);
            cx.observe_window_activation(window, |screen: &mut Self, window, cx| {
                if window.is_window_active() {
                    let display = screen.display;
                    screen.greeter.update(cx, |greeter, cx| greeter.has_keyboard(display, cx));
                }
            })
            .detach();
            let begins = Beginning::new(greeter.read(cx).is_boot);
            let mut screen = Self {
                greeter,
                display,
                focus,
                submit,
                switch,
                desktop,
                layout,
                access,
                power,
                cancel,
                confirm,
                read,
                text,
                close,
                scroll: ScrollHandle::new(),
                grab: None,
                tip: Tip::default(),
                menu: None,
                turned: 0.,
                hints: false,
                idle: None,
                gone: cx.focus_handle(),
                middle: Middle::default(),
                past: Past::default(),
                flight: None,
                rows: None,
                menus: Fade::default(),
                tips: Fade::default(),
                notes: Fade::default(),
                busy: Fade::default(),
                corner: Fade::default(),
                veil: Fade::default(),
                begins,
                steps: Fade::default(),
                wash: Fade::default(),
            };
            screen.rests(cx);
            screen
        })
    }

    /// The keyboard goes to what is there now. A button that is gone takes no more keys.
    fn follow(&mut self, _: Entity<Greeter>, window: &mut Window, cx: &mut Context<Self>) {
        let greeter = self.greeter.read(cx);
        let owns = greeter.owner == Some(self.display);
        let prompts = greeter.prompt && owns;
        let is_at = |all: &[&FocusHandle]| all.iter().any(|at| at.is_focused(window));
        let at_prompt = is_at(&[&self.submit, &self.read, &self.switch, &self.desktop]);
        let at_corner = is_at(&[&self.layout, &self.access, &self.power]);
        let at_question = is_at(&[&self.cancel, &self.confirm]);
        let at_message = is_at(&[&self.text, &self.close]);
        let page = self.page(window, cx).filter(|_| owns);
        let to = if greeter.asks.is_some() && owns {
            (!at_question).then_some(&self.cancel)
        } else if let Some(page) = page {
            let to = if page.hidden() > px(0.) { &self.text } else { &self.close };
            (!at_message).then_some(to)
        } else if at_question || at_message || (at_prompt && !prompts) || (at_corner && !owns) {
            Some(&self.focus)
        } else if prompts && greeter.failed.is_some() && !at_prompt && !at_corner && self.menu.is_none() {
            // Another desktop is what most likely works.
            Some(if greeter.desktops.len() > 1 { &self.desktop } else { &self.submit })
        } else {
            None
        };
        if let Some(to) = to.cloned() {
            window.focus(&to, cx);
        }
        if let Some(menu) = self.menu_of(Open::Access).cloned() {
            let sheet = self.access_sheet(window, cx);
            menu.update(cx, |menu, cx| menu.set(sheet, window, cx));
        }
        self.rests(cx);
        cx.notify();
    }

    /// Has the hint come once the time was there alone for a moment.
    fn rests(&mut self, cx: &mut Context<Self>) {
        let greeter = self.greeter.read(cx);
        if greeter.prompt || greeter.over.is_some() {
            (self.hints, self.idle) = (false, None);
        } else if self.idle.is_none() {
            self.idle = Some(cx.spawn(async move |screen, cx| {
                cx.background_executor().timer(HINTS).await;
                screen
                    .update(cx, |screen, cx| {
                        screen.hints = true;
                        cx.notify();
                    })
                    .ok();
            }));
        }
    }

    /// The first row that is shown and what is behind the one in use, in rows.
    fn rows_now(&self, list: &List) -> (f64, [(f64, f32); 2]) {
        let still = (list.first as f64, [(list.at as f64, 1.), (0., 0.)]);
        self.rows.as_ref().map_or(still, |rows| (rows.first(motion::now()), rows.fills(motion::now())))
    }

    /// The picture of a row, if all of that is seen.
    fn circle_of(&self, person: &Person, list: &List, style: &Style, window: &Window, cx: &App) -> Option<Circle> {
        let at = self.greeter.read(cx).people.iter().position(|other| other.id == person.id)?;
        let room = self.room(window, cx);
        let above = at as f64 - self.rows_now(list).0;
        if above < 0. || above > (room.rows - 1) as f64 {
            return None;
        }
        let wide = window.viewport_size().width;
        let x = (wide - room.wide) / 2. + style.em(12.) + px(ROW_FACE / 2.);
        let x = if style.is_rtl() { wide - x } else { x };
        let y = room.top + (room.row + GAP) * above as f32 + room.row / 2.;
        Some(Circle { x, y, across: px(ROW_FACE) })
    }
}

/// The picture above the name, which begins here.
fn circle_above(below: Pixels, style: &Style, window: &Window) -> Circle {
    let across = px(face(window));
    Circle { x: window.viewport_size().width / 2., y: below - style.em(12.) - across / 2., across }
}

/// The picture or the initials of somebody, or a sign for whoever is not known.
fn portrait(person: Option<&Person>, size: f32, style: &Style) -> impl IntoElement + use<> {
    let fill: Hsla = rgb(person.map_or(NOBODY, |person| SWATCHES[person.id as usize % SWATCHES.len()])).into();
    let face = div().flex_none().size(px(size)).rounded_full().bg(fill).flex().items_center().justify_center();
    let face = face.text_color(white());
    let picture = person.and_then(|person| person.look.as_ref()?.face.clone());
    if let Some(picture) = picture {
        return face.child(img(picture).size_full().rounded_full());
    }
    match person {
        Some(person) => face.child(
            div()
                .font_family(style.font())
                .font_weight(FontWeight::BOLD)
                .text_size(px(size * 0.375))
                .line_height(px(size * 0.5))
                .child(person.initials()),
        ),
        None => face.child(glyph(
            Glyph::symbolic(Icon::User, "avatar-default-symbolic"),
            px(size / 2.),
            white(),
            nd_adwaita::button::STROKE,
        )),
    }
}

/// The sign of what goes on from here.
fn onward(style: &Style) -> impl IntoElement + use<> {
    let sign = if style.is_rtl() {
        Glyph::symbolic(Icon::ChevronLeft, "go-previous-symbolic")
    } else {
        Glyph::symbolic(Icon::ChevronRight, "go-next-symbolic")
    };
    glyph(sign, style.em(16.), white(), nd_adwaita::button::STROKE)
}

/// A menu or a name in its place, on its way in or out about a point of it.
pub(super) fn opening(
    id: &'static str,
    place: Div,
    inner: impl IntoElement,
    about: Point<f32>,
    share: f32,
    is_there: bool,
    style: &Style,
) -> AnyElement {
    let place = place.when(share < 1., |place| place.opacity(share));
    let place = place.child(scaled(motion::size(share, style.time().is_none()), about, inner));
    if is_there { place.into_any_element() } else { picture(id, place).into_any_element() }
}

/// How large the picture of whoever logs in is.
/// Something that can be pressed, over the wallpaper.
fn pill(
    id: &'static str,
    label: SharedString,
    icons: [Option<Glyph>; 2],
    focus: &FocusHandle,
    paper: &Paper,
) -> Stateful<Div> {
    filled(id, label, icons, focus, [paper.behind(black().opacity(0.32)), white()], paper)
}

/// The one that most likely helps.
fn light_pill(id: &'static str, label: SharedString, focus: &FocusHandle, paper: &Paper) -> Stateful<Div> {
    // The usual ring is as light as this.
    let mut style = paper.style.clone();
    style.shell.focus = rgb(0x18_56_9b).into();
    let colours = [0xfa_fa_fb, 0x22_22_26].map(|colour| rgb(colour).into());
    filled(id, label, [None, None], focus, colours, &Paper { style: &style, ..*paper })
}

/// Filled with the first of two colours, and written in the second.
fn filled(
    id: &'static str,
    label: SharedString,
    icons: [Option<Glyph>; 2],
    focus: &FocusHandle,
    [rest, ink]: [Hsla; 2],
    paper: &Paper,
) -> Stateful<Div> {
    let style = paper.style;
    let high = style.em(38.);
    let [hover, press] = [0.07, 0.11].map(|share| rest.blend(ink.opacity(share)));
    let icon = |icon| glyph(icon, style.em(16.), ink, nd_adwaita::button::STROKE);
    let [first, last] = icons.map(|of| of.map(icon));
    let end = style.em(if last.is_some() { 12. } else { 16. });
    let ring = paper.ring(focus, high / 2.);
    let button = style.text(div().id(id), Type::Title).role(Name::Button).track_focus(focus);
    let row = Pointer::Own.style(button.bg(rest), move |s| s.bg(hover), move |s| s.bg(press)).relative().flex();
    let row =
        if style.is_rtl() { row.flex_row_reverse().pr(style.em(16.)).pl(end) } else { row.pl(style.em(16.)).pr(end) };
    row.flex_none()
        .items_center()
        .text_color(ink)
        .gap(style.em(8.))
        .h(high)
        .rounded(high / 2.)
        .children(first)
        .child(label)
        .children(last)
        .children(ring)
}

/// The time, as the session of whoever logs in has it: large text and what else is for this screen alone does not change it.
pub(super) struct Time {
    /// Where it begins, unless there is no room for it.
    at: Option<Pixels>,
    style: Style,
}

impl Time {
    /// Where something can begin that is below it.
    pub fn below(&self) -> Pixels {
        self.at.map_or(px(0.), |at| at + self.style.em(180.)) + EDGE
    }
}

impl Greeter {
    pub(super) fn time(&self, window: &Window, style: &Style) -> Time {
        let theirs = self.clock.on(window);
        let place = |style| places(window.viewport_size().height, face(window), style).0;
        // Larger text below it begins higher.
        let at = place(&theirs).zip(place(style)).map(|(theirs, ours)| theirs.min(ours));
        Time { at, style: theirs }
    }
}

/// Room for as many whole rows as there can be, in the middle of what is below the time.
fn room(size: Size<Pixels>, above: Pixels, count: usize, style: &Style) -> Room {
    let row = (style.em(19.) * 2. + px(12.)).ceil().max(px(72.));
    let footer = FOOTER + style.em(38.);
    let below = size.height - EDGE;
    let fits = ((below - above - footer + GAP) / (row + GAP)).floor().max(1.) as usize;
    let rows = count.min(fits).min(ROWS);
    let all = row * rows as f32 + GAP * rows.saturating_sub(1) as f32 + footer;
    let top = (size.height * MIDDLE - all / 2.).min(below - all).max(above);
    Room { top, row, rows, wide: style.em(370.).min(size.width - px(32.)) }
}

impl Screen {
    pub(super) fn room(&self, window: &Window, cx: &App) -> Room {
        let style = Look::of(cx).overview.on(window);
        let greeter = self.greeter.read(cx);
        room(window.viewport_size(), greeter.time(window, &style).below(), greeter.people.len(), &style)
    }

    /// A row, whose top is this far from that of the list, and that is seen this well.
    fn person(
        &self,
        at: usize,
        list: &List,
        room: &Room,
        [top, share]: [f32; 2],
        paper: &Paper,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let style = paper.style;
        let people = &self.greeter.read(cx).people;
        let person = &people[at];
        let is_at = at == list.at;
        let twins = people.iter().filter(|other| other.name == person.name).count() > 1;
        let arrow = is_at.then(|| onward(style));
        let open = self.greeter.read(cx).of(&person.login).is_some();
        let detail = match (twins, open) {
            (true, true) => Some(format!("{} · {}", person.login, words::LOGGED_IN)),
            (true, false) => Some(person.login.clone()),
            (false, true) => Some(words::LOGGED_IN.to_owned()),
            _ => None,
        };
        let spoken = detail.as_ref().map_or_else(|| person.name.clone(), |line| format!("{}, {line}", person.name));
        let lines = if detail.is_some() { 1 } else { 2 };
        let name = style.text(div(), Type::Title).line_clamp(lines).child(person.name.clone());
        let login = detail.map(|line| style.text(div(), Type::Caption).truncate().child(line));
        let names = div().flex_1().min_w_0().flex().flex_col().child(name).children(login);
        let row = style
            .row()
            .id(("person", at))
            .role(Name::ListBoxOption)
            .aria_label(spoken)
            .aria_selected(is_at)
            .absolute()
            .left_0()
            .top(px(top))
            .when(share < 1., |row| row.opacity(share))
            .w(room.wide)
            .h(room.row)
            .px(style.em(12.))
            .gap(style.em(14.))
            .rounded(ROW_RADIUS)
            .cursor_default()
            .child(if self.flight.as_ref().is_some_and(|flight| flight.of == person.id) {
                div().flex_none().size(px(ROW_FACE)).into_any_element()
            } else {
                portrait(Some(person), ROW_FACE, style).into_any_element()
            })
            .child(if style.is_rtl() { names.text_right() } else { names })
            .child(div().flex_none().size(style.em(16.)).children(arrow))
            .on_click(cx.listener(move |screen, _, _, cx| {
                screen.greeter.update(cx, |greeter, cx| greeter.choose(at, cx));
            }));
        if is_at {
            row.child(style.shell.focus_ring(false, ROW_RADIUS))
        } else {
            row.hover(|row| row.bg(black().opacity(0.2))).active(|row| row.bg(black().opacity(0.5)))
        }
    }

    fn people(&self, list: &List, paper: &Paper, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (style, window) = (paper.style, paper.window);
        let count = self.greeter.read(cx).people.len();
        let room = self.room(window, cx);
        let mut list = list.clone();
        list.first = list.first.min(count.saturating_sub(room.rows));
        let (first, fills) = self.rows_now(&list);
        // From the top of the list, and how much of a row there is in it.
        let place = |at: f64| {
            let above = at - first;
            let share = (1. + above).min(room.rows as f64 - above).clamp(0., 1.) as f32;
            [f32::from(room.row + GAP) * above as f32, share]
        };
        let shown = first.floor() as usize..count.min((first + room.rows as f64).ceil() as usize);
        let rows: Vec<_> = shown.map(|at| self.person(at, &list, &room, place(at as f64), paper, cx)).collect();
        let high = room.row * room.rows as f32 + GAP * room.rows.saturating_sub(1) as f32;
        let fills = fills.map(|(at, seen)| {
            let [top, share] = place(at);
            let fill = div().absolute().left_0().top(px(top)).w(room.wide).h(room.row).rounded(ROW_RADIUS);
            (share * seen > 0.).then(|| fill.bg(black().opacity(0.44 * share * seen)))
        });
        let around = |inner: Div| inner.absolute().top(BESIDE).left(BESIDE).w(room.wide).h(high);
        let rows = around(div()).children(fills.into_iter().flatten()).children(rows);
        let rows = div().absolute().inset(-BESIDE).when(first.fract() != 0., |rows| rows.overflow_hidden()).child(rows);
        // How much there is, beside the rows.
        let hidden = count.saturating_sub(room.rows);
        let thumb = (hidden > 0).then(|| {
            let (share, at) = (room.rows as f32 / count as f32, first as f32 / hidden as f32);
            Self::thumb(high, share, at, style.is_rtl(), cx)
        });
        let list = div()
            .id("people")
            .role(Name::ListBox)
            .aria_label(words::USERS)
            .relative()
            .w(room.wide)
            .h(high)
            .child(rows)
            .children(thumb)
            .on_scroll(cx.listener(|screen, event: &ScrollEvent, window, cx| {
                let room = screen.room(window, cx);
                let lines = match event.delta {
                    ScrollDelta::Lines(lines) => lines.y * 3.,
                    ScrollDelta::Pixels(pixels) => {
                        return screen.fingers(-pixels.y / (room.row + GAP), event.touch_phase, room.rows, cx);
                    }
                };
                screen.turned -= lines;
                let whole = screen.turned.trunc();
                screen.turned -= whole;
                screen.greeter.update(cx, |greeter, cx| greeter.scroll(whole as isize, room.rows, cx));
            }));
        let other = pill("unlisted", words::NOT_LISTED.into(), [None, None], paper.focus(&self.switch), paper);
        let other = other.on_click(cx.listener(|screen, _, window, cx| {
            window.focus(&screen.focus, cx);
            screen.greeter.update(cx, Greeter::unlisted);
        }));
        div()
            .absolute()
            .top(room.top)
            .left_0()
            .w_full()
            .flex()
            .flex_col()
            .items_center()
            .gap(FOOTER)
            .child(list)
            .child(other)
    }

    /// Fingers on a touchpad move the list by so many rows.
    fn fingers(&mut self, by: f32, phase: TouchPhase, shown: usize, cx: &mut Context<Self>) {
        let most = self.greeter.read(cx).people.len().saturating_sub(shown);
        let Some(rows) = &mut self.rows else { return };
        let first = rows.drag(f64::from(by), most, motion::now());
        if phase == TouchPhase::Ended {
            rows.let_go();
        }
        self.greeter.update(cx, |greeter, cx| {
            if let Who::Choosing(list) = &greeter.who {
                greeter.scroll(first as isize - list.first as isize, shown, cx);
            }
        });
        cx.notify();
    }

    /// The desktop that is opened, and the others when it is pressed.
    fn desktop(&self, form: &Form, below: Pixels, paper: &Paper, cx: &mut Context<Self>) -> Option<Div> {
        let (style, window) = (paper.style, paper.window);
        let greeter = self.greeter.read(cx);
        let at = form.choice?;
        let label: SharedString =
            at.map_or(words::CHOOSE_DESKTOP.into(), |at| greeter.desktops[at].name.clone().into());
        let icons = [None, Some(Glyph::symbolic(Icon::ChevronDown, "pan-down-symbolic"))];
        let says = if at.is_some() { words::desktop(&label) } else { label.clone() };
        let pill = pill("desktop", label, icons, paper.focus(&self.desktop), paper)
            .aria_label(says)
            .aria_expanded(self.menu_of(Open::Desktop).is_some())
            .on_click(cx.listener(move |screen, _, window, cx| screen.choose_desktop(below, window, cx)));
        let now = motion::now();
        let menus = self.menus.seen(now).filter(|(open, ..)| **open == Open::Desktop && paper.is_live());
        let menu = menus.map(|(_, menu, share, is_there)| {
            let size = menu.read(cx).size();
            let high = style.em(38.) + px(6.);
            // Where there is more room.
            let is_above = window.viewport_size().height - below - high < size.height + px(12.);
            let place = div().absolute().left(relative(0.5)).ml(size.width / -2.).occlude();
            let place = if is_above { place.bottom(high) } else { place.top(high) };
            let about = point(0.5, if is_above { 1. } else { 0. });
            // A press beside it closes it, and one on it is not beside it.
            let place = place.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
            let place = place.on_key_down(|_, _, cx| cx.stop_propagation());
            deferred(opening("desktops", place, menu.clone(), about, share, is_there, style))
        });
        let menu: Vec<_> = menu.collect();
        Some(div().relative().child(pill).children(menu))
    }

    /// Opens the choice of desktop, or closes it. `below` is where the button is.
    fn choose_desktop(&mut self, below: Pixels, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu.take().is_some_and(|(open, _)| open == Open::Desktop) {
            return cx.notify();
        }
        let Some((desktops, at)) = self.greeter.read(cx).choice() else { return };
        let names = &self.greeter.read(cx).desktops;
        let rows = desktops.into_iter().map(|desktop| {
            let (greeter, focus, window) = (self.greeter.clone(), self.focus.clone(), window.window_handle());
            let choose = move |cx: &mut App| {
                greeter.update(cx, |greeter, cx| greeter.open_into(desktop, cx));
                let focus = focus.clone();
                cx.defer(move |cx| {
                    window.update(cx, |_, window, cx| window.focus(&focus, cx)).ok();
                });
            };
            let name = names[desktop].name.clone();
            // After one that did not start none of them is the one there is.
            if at.is_some() { Row::one_of(name, Some(desktop) == at, choose) } else { Row::new(name, choose) }
        });
        let high = window.viewport_size().height;
        let room = Box::new(move |style: &Style| {
            let below = high - below - style.em(38.) - px(18.);
            below.max(high - below - style.em(38.)).min(style.em(44.) * 5.5)
        });
        let sheet = Sheet::new(vec![rows.collect()], |look| &look.overview, room, window, cx);
        self.show_menu(Open::Desktop, words::DESKTOP, sheet, window, cx);
    }
}

impl Screen {
    /// In place of the prompt, after a desktop that did not start.
    fn failed(&self, form: &Form, below: Pixels, paper: &Paper, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (style, window) = (paper.style, paper.window);
        let greeter = self.greeter.read(cx);
        let failed = form.failed;
        let name = failed.map(|failed| greeter.desktops[failed].name.clone());
        let says = name.map_or(words::NO_SESSION.into(), |name| words::did_not_start(&name));
        let others: Vec<_> = (0..greeter.desktops.len()).filter(|other| Some(*other) != failed).collect();
        let person = form.person();
        let has_others = greeter.people.len() > 1;
        let title = div().relative().child(style.text(div(), Type::Title).child(form.title.clone()));
        let above = div().absolute().bottom(relative(1.)).left_0().w_full().pb(style.em(12.)).flex().justify_center();
        let title = title.child(above.child(portrait(person, face(window), style)));
        let again = |screen: &mut Self, into, window: &mut Window, cx: &mut Context<Self>| {
            window.focus(&screen.focus, cx);
            screen.greeter.update(cx, |greeter, cx| greeter.begin_again(into, cx));
        };
        let same = pill("again", words::TRY_AGAIN.into(), [None, None], paper.focus(&self.submit), paper);
        let same = same.on_click(cx.listener(move |screen, _, window, cx| again(screen, None, window, cx)));
        let other = match others[..] {
            [other] => {
                let label = words::use_desktop(&self.greeter.read(cx).desktops[other].name);
                let pill = light_pill("other", label, paper.focus(&self.desktop), paper);
                let into = Some(other);
                Some(pill.on_click(cx.listener(move |screen, _, window, cx| again(screen, into, window, cx))))
            }
            _ => None,
        };
        let choice = self.desktop(form, below + style.em(CHOICE_FAILED), paper, cx);
        let icon = Glyph::symbolic(Icon::User, "system-switch-user-symbolic");
        let switch = has_others.then(|| {
            let pill = pill("switch", words::SWITCH_USER.into(), [Some(icon), None], paper.focus(&self.switch), paper);
            pill.on_click(cx.listener(|screen, _, window, cx| {
                window.focus(&screen.focus, cx);
                screen.greeter.update(cx, Greeter::switch);
            }))
        });
        let buttons = style.row().justify_center().gap(px(12.)).child(same).children(other).children(choice);
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(style.em(12.))
            .child(title)
            .child(style.text(div().id("failed"), Type::Body).role(Name::Alert).child(says))
            .child(buttons.mt(style.em(6.)))
            .children(switch)
    }

    /// Whether the question has no room in the entry, and how wide what is below that can be.
    fn is_long(form: &Form, style: &Style, window: &Window) -> (bool, Pixels) {
        // The arrow has room of its own in it.
        let line = style.entry_size().width - style.em(24. + 37.) - px(34.);
        let one = style.text_height(&"A".into(), Type::Body, line, window);
        let is_long =
            form.who != Who::Unlisted && style.text_height(&form.question, Type::Body, line, window) > one * 1.5;
        (is_long, style.em(500.).min(window.viewport_size().width - px(32.)))
    }

    /// What is to be known below the entry, which something is written in or not.
    fn notes_of(form: &Form, is_written: bool, style: &Style, window: &Window) -> Notes {
        let (is_long, wide) = Self::is_long(form, style, window);
        let question = &form.question;
        let says: Option<SharedString> = match (is_long, form.note.clone()) {
            (true, Some(note)) => Some(format!("{question}\n{note}").into()),
            (true, None) => Some(question.clone()),
            (false, note) => note,
        };
        let line = says.as_ref().and_then(|says| first_line(says, wide, style, window));
        let more = says.clone().filter(|_| line.is_some());
        // Which of several passwords it is has to be known also while it is written.
        let step = (form.is_expired && is_written).then(|| question.clone());
        let caps = (window.capslock().on && form.is_secret()).then(|| words::CAPS_LOCK.into());
        let expired = form.is_expired.then(|| words::EXPIRED.into());
        let lines = [step, expired, caps, line.or(says)].into_iter().flatten().collect();
        Notes { lines, more }
    }

    fn note_lines(notes: &Notes, wide: Pixels, style: &Style) -> Div {
        let last = notes.lines.len().saturating_sub(1);
        let lines = notes.lines.iter().enumerate().map(|(at, line)| {
            let line = style.text(div(), Type::Body).text_center().max_w(wide).child(line.clone());
            if at == last && notes.more.is_some() { line.truncate() } else { line }
        });
        div().flex().flex_col().items_center().children(lines.collect::<Vec<_>>())
    }

    fn prompt(&self, form: &Form, below: Pixels, paper: &Paper, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (style, window) = (paper.style, paper.window);
        let greeter = self.greeter.read(cx);
        let written = if paper.is_live() { greeter.secret.text() } else { "" };
        let names = form.who == Who::Unlisted;
        let (is_secret, is_busy) = (form.is_secret(), form.is_busy());
        let shown = match form.stage {
            _ if !is_secret => written.to_owned(),
            // What was sent stays there until it is known to be wrong.
            Stage::Looks | Stage::Opens if written.is_empty() => dots(form.sent),
            _ => dots(written.chars().count()),
        };
        let wide = Self::is_long(form, style, window).1;
        let (now, step) = (motion::now(), Step::of(form, style, window));
        let (mut before, mut fresh) = (Vec::new(), 1.);
        for (other, is_written, share, is_there) in self.steps.seen(now).filter(|_| paper.is_live()) {
            if is_there { fresh = share } else { before.push((other, share, *is_written)) }
        }
        let share = 1. - (1. - BUSY) * self.busy.most(now);
        let entry = Entry {
            asks: step.asks(fresh),
            // What is written was over the question, which is not to be seen on its way out then.
            before: before.iter().map(|(step, share, hid)| step.asks(if *hid { 0. } else { *share })).collect(),
            shown,
            is_secret,
            share,
        };
        let person = form.person();
        let of = |title: &SharedString, share: f32| {
            let title = style.text(div(), Type::Title).child(title.clone());
            title.when(share < 1., |title| title.opacity(share))
        };
        let (mut left, mut comes) = (Vec::new(), 1.);
        for (step, share, _) in before.into_iter().filter(|(before, ..)| before.title != form.title) {
            // As wide as it likes, around the middle of the new one.
            let place = div().absolute().top_0().left(relative(0.5)).ml(wide / -2.).w(wide).flex().justify_center();
            left.push(place.child(of(&step.title, share)));
            comes = fresh;
        }
        let title = div().relative().child(of(&form.title, comes)).children(left);
        // It hangs from the name, which stays where the lock has it.
        let flies = person.is_some_and(|person| self.flight.as_ref().is_some_and(|flight| flight.of == person.id));
        let face_of = (!flies).then(|| portrait(person, face(window), style));
        let above = div().absolute().bottom(relative(1.)).left_0().w_full().pb(style.em(12.)).flex().justify_center();
        let still = Self::notes_of(form, false, style, window);
        let shown: Vec<_> = if paper.is_live() {
            self.notes.seen(now).map(|(notes, (), share, is_there)| (notes, share, is_there)).collect()
        } else {
            vec![(&still, 1., true)]
        };
        let read = shown.iter().find(|(.., is_there)| *is_there).and_then(|(notes, ..)| notes.more.clone());
        // What goes takes no room from what comes.
        let lines = shown.into_iter().map(|(notes, share, is_there)| {
            let lines = Self::note_lines(notes, wide, style).when(share < 1., |lines| lines.opacity(share));
            if is_there { lines } else { lines.absolute().top_0().left(relative(0.5)).ml(wide / -2.).w(wide) }
        });
        let notes = div().relative().flex().flex_col().items_center().min_h(style.em(60.));
        let notes = notes.children(lines.collect::<Vec<_>>());
        let read = read.map(|says| {
            let focus = paper.focus(&self.read);
            let pill = pill("read", words::READ_MESSAGE.into(), [None, None], focus, paper);
            // The next try begins with a press beside it, and the message is gone with that.
            let pill = pill.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
            pill.on_click(cx.listener(move |screen, _, _, cx| screen.read_all(says.clone(), cx)))
        });
        let several = greeter.people.len() > 1;
        let back = |label| (label, Glyph::symbolic(Icon::ArrowLeft, "go-previous-symbolic"));
        let other = |label| (label, Glyph::symbolic(Icon::User, "system-switch-user-symbolic"));
        let switch = match &form.who {
            _ if is_busy || form.is_expired => None,
            Who::Listed(_) => Some(other(if several { words::SWITCH_USER } else { words::OTHER_USER })),
            Who::Unlisted if greeter.people.is_empty() => None,
            Who::Unlisted | Who::Named(_) => Some(back(words::BACK)),
            Who::Choosing(_) => None,
        };
        let is_back = !matches!(form.who, Who::Listed(_));
        let does = match () {
            () if form.is_expired && form.question == words::CONFIRM_PASSWORD => words::CHANGE_PASSWORD,
            () if form.is_expired || names => words::GO_ON,
            () => words::LOGIN,
        };
        let cancel = (form.is_expired && !is_busy).then(|| {
            let pill = pill("cancel", words::CANCEL.into(), [None, None], paper.focus(&self.switch), paper);
            pill.on_click(cx.listener(|screen, _, window, cx| {
                window.focus(&screen.focus, cx);
                screen.greeter.update(cx, Greeter::cancel);
            }))
        });
        let tip = self.tips.seen(now).find(|(of, ..)| **of == Of::Submit && paper.is_live());
        let name = tip.map(|(_, (), share, is_there)| {
            let (name, wide) = tip::tip(&does.into(), style, window);
            let place = div().absolute().left(relative(0.5)).ml(wide / -2.);
            let place = place.top(relative(1.)).mt(tip::AWAY);
            deferred(opening("name", place, name, point(0.5, 0.), share, is_there, style))
        });
        let submit = div()
            .id("submit")
            .role(Name::Button)
            .aria_label(does)
            .track_focus(paper.focus(&self.submit))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .w(style.em(37.).max(px(40.)))
            .h_full()
            .relative()
            .cursor_default()
            .child(onward(style))
            .children(paper.ring(&self.submit, style.em(37.) / 2.))
            .children(name)
            .on_hover(cx.listener(|screen, on, _, cx| screen.hovers(Of::Submit, *on, cx)))
            .on_click(cx.listener(|screen, _, window, cx| {
                screen.no_tip();
                window.focus(&screen.focus, cx);
                screen.greeter.update(cx, Greeter::enter);
            }));
        // It goes to the end of the entry, which leaves room there.
        let submit = if style.is_rtl() { submit.ml(px(-9.)) } else { submit.mr(px(-9.)) };
        let switch = switch.map(|(label, icon)| {
            let pill = pill("switch", label.into(), [Some(icon), None], paper.focus(&self.switch), paper);
            pill.on_click(cx.listener(move |screen, _, window, cx| {
                window.focus(&screen.focus, cx);
                let does = if is_back { Greeter::back } else { Greeter::switch };
                screen.greeter.update(cx, does);
            }))
        });
        let desktop = self.desktop(form, below + style.em(CHOICE), paper, cx);
        let actions = style
            .row()
            .justify_center()
            .gap(px(12.))
            .children(read)
            .children(cancel)
            .children(switch)
            .children(desktop);
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(style.em(12.))
            .child(title.child(above.children(face_of)))
            .child(entry.show(style).when(paper.contrast, |entry| entry.border_1().border_color(white())).child(submit))
            .child(div().flex().flex_col().items_center().child(notes).child(actions))
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let is_at = |button: &FocusHandle| button.is_focused(window);
        let on_button = [&self.submit, &self.read, &self.switch, &self.desktop].into_iter().any(is_at);
        let greeter = self.greeter.read(cx);
        if greeter.ending.is_some() {
            return;
        }
        if greeter.asks.is_some() {
            return match event.keystroke.key.as_str() {
                "tab" => window.focus(if is_at(&self.cancel) { &self.confirm } else { &self.cancel }, cx),
                "escape" => self.greeter.update(cx, Greeter::asks_no_more),
                _ => {}
            };
        }
        if greeter.reads.is_some() {
            self.greeter.update(cx, |greeter, cx| greeter.stays(cx));
            return self.read_key(event.keystroke.key.as_str(), window, cx);
        }
        let corner = [(&self.layout, Open::Layout), (&self.access, Open::Access), (&self.power, Open::Power)]
            .into_iter()
            .find(|(at, _)| is_at(at));
        match (event.keystroke.key.as_str(), corner) {
            ("down", Some((_, open))) => return self.open_corner(open, window, cx),
            ("f6", Some(_)) => return window.focus(&self.focus, cx),
            ("f6", None) => return window.focus(&self.access, cx),
            _ => {}
        }
        let on_button = on_button || corner.is_some();
        let (prompts, has_failed) = (greeter.prompt, greeter.failed.is_some());
        if event.keystroke.key == "down" && is_at(&self.desktop) && greeter.choice().is_some() {
            let style = Look::of(cx).overview.on(window);
            let (_, below) = places(window.viewport_size().height, face(window), &style);
            let below = below + style.em(if has_failed { CHOICE_FAILED } else { CHOICE });
            return self.choose_desktop(below, window, cx);
        }
        if prompts && has_failed {
            // What is written here is for no entry, and only a button goes on.
            return match event.keystroke.key.as_str() {
                "tab" if event.keystroke.modifiers.shift => window.focus_prev(cx),
                "tab" => window.focus_next(cx),
                "escape" => {
                    window.focus(&self.focus, cx);
                    self.greeter.update(cx, |greeter, cx| greeter.begin_again(None, cx));
                }
                _ => {}
            };
        }
        match event.keystroke.key.as_str() {
            "tab" if event.keystroke.modifiers.shift => return window.focus_prev(cx),
            "tab" => return window.focus_next(cx),
            // The button hears it as a press.
            "enter" | "space" if on_button => return,
            _ => {}
        }
        if on_button {
            window.focus(&self.focus, cx);
        }
        let (display, rows) = (self.display, self.room(window, cx).rows);
        self.greeter.update(cx, |greeter, cx| greeter.key(event, display, rows, cx));
    }
}

/// What a display shows now.
struct Now {
    kind: Option<Kind>,
    form: Form,
    page: Option<Page>,
    has_corner: bool,
}

impl Screen {
    /// Has everything go to where it is to be now.
    fn moves(&mut self, now: &Now, style: &Style, window: &Window, cx: &App) {
        let time = motion::now();
        let greeter = self.greeter.read(cx);
        let is_still = style.time().is_none();
        let is_written = !greeter.secret.text().is_empty();
        let is_over = greeter.over.is_some() || greeter.ending.is_some();
        let (_, below) = places(window.viewport_size().height, face(window), style);
        let list = if let Who::Choosing(list) = &greeter.who { Some(list) } else { None };
        if let Some(list) = list.filter(|_| now.kind == Some(Kind::People)) {
            let room = self.room(window, cx);
            let first = list.first.min(greeter.people.len().saturating_sub(room.rows));
            let was_there = self.middle.has(Kind::People);
            let rows = self.rows.take().filter(|_| was_there).unwrap_or_else(|| Rows::new(first, list.at));
            let rows = self.rows.insert(rows);
            rows.go(first, list.at, is_still, time);
        }

        // One picture goes between a row and the form. It is where it was drawn last until it is on its way.
        let above = circle_above(below, style, window);
        let of = match now.kind {
            Some(Kind::Form) => now.form.person(),
            Some(Kind::People) => self.past.form.as_ref().and_then(Form::person),
            _ => None,
        };
        let row = list.or(self.past.list.as_ref());
        let row = of.zip(row).and_then(|(of, list)| self.circle_of(of, list, style, window, cx));
        let change = Change { to: now.kind, is_over, is_written, is_still };
        let before = self.middle.there();
        self.middle.go(change, time);
        let begins = match (before, now.kind) {
            _ if is_still => None,
            (Some(Kind::People), Some(Kind::Form)) => row,
            (Some(Kind::Form), Some(Kind::People)) => row.map(|_| above),
            _ => None,
        };
        if let Some((of, from, to)) = of.zip(begins).zip(now.kind).map(|((of, from), to)| (of, from, to)) {
            let mut flight = self.flight.take().filter(|flight| flight.of == of.id);
            flight.get_or_insert_with(|| Flight::new(of.id, from, to)).to = to;
            self.flight = flight;
        }
        if let Some(flight) = &mut self.flight {
            match (flight.to, row) {
                (Kind::Form, _) => flight.go(above, time),
                (_, Some(row)) => flight.go(row, time),
                _ => {}
            }
            let is_lost = flight.to == Kind::People && now.kind == Some(Kind::People) && row.is_none();
            if flight.has_landed(time) || is_still || is_lost || !self.middle.has(flight.to) {
                self.flight = None;
            }
        }

        let menu = self.menu.clone().filter(|_| !is_over);
        let opens = if is_over { motion::GOES } else { motion::OPENS };
        self.menus.go(menu, opens, is_still && !is_over, time);
        let tip = self.tip.of().filter(|_| self.menu.is_none() && !is_over);
        self.tips.go(tip.map(|of| (of, ())), opens, is_still && !is_over, time);
        self.corner.go(now.has_corner.then_some(((), ())), motion::CORNER, is_still, time);
        self.veil.go(greeter.ending.is_some().then_some(((), ())), motion::VEIL, false, time);
        self.begins.go(greeter.prompt, time);
        let wash = (greeter.access.high_contrast && !is_over).then_some(((), ()));
        self.wash.go(wash, motion::GOES, false, time);
        if now.kind == Some(Kind::Form) {
            let notes = Self::notes_of(&now.form, is_written, style, window);
            let notes = (!notes.lines.is_empty()).then_some((notes, ()));
            self.notes.go(notes, motion::NOTES, is_still, time);
            let step = Step::of(&now.form, style, window);
            if before == now.kind {
                self.steps.go(Some((step, is_written)), motion::STEPS, is_still, time);
            } else {
                self.steps = Fade::at(step, is_written);
            }
            self.busy.go(now.form.is_busy().then_some(((), ())), motion::BUSY, is_still, time);
        }
        match now.kind {
            Some(Kind::Form | Kind::Failed) => self.past.form = Some(now.form.clone()),
            Some(Kind::People) => self.past.list = list.cloned(),
            Some(Kind::Page) => self.past.message = greeter.reads.clone(),
            Some(Kind::Question) => self.past.asks = greeter.asks,
            Some(Kind::Hint) | None => {}
        }
    }

    fn is_moving(&self) -> bool {
        let now = motion::now();
        self.middle.is_moving(now)
            || self.flight.is_some()
            || self.rows.as_ref().is_some_and(|rows| rows.is_moving(now))
            || self.menus.is_moving(now)
            || self.tips.is_moving(now)
            || self.notes.is_moving(now)
            || self.busy.is_moving(now)
            || self.corner.is_moving(now)
            || self.veil.is_moving(now)
            || self.wash.is_moving(now)
            || self.begins.is_moving(now)
            || self.steps.is_moving(now)
    }

    /// One of the things in the middle, which can be on its way.
    fn thing(
        &self,
        kind: Kind,
        (seen, is_there): (Seen, bool),
        page: Option<Page>,
        paper: &Paper,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (_, below) = places(paper.window.viewport_size().height, face(paper.window), paper.style);
        let at = |top| div().absolute().top(top).left_0().w_full().flex().justify_center();
        let paper = &Paper { gone: (!is_there).then_some(&self.gone), scale: seen.scale, ..*paper };
        let form = self.past.form.as_ref();
        let thing = match kind {
            Kind::Hint => at(below).child(hint(paper.style)).into_any_element(),
            Kind::People => self.people(self.past.list.as_ref()?, paper, cx).into_any_element(),
            Kind::Form => at(below).child(self.prompt(form?, below, paper, cx)).into_any_element(),
            Kind::Failed => at(below).child(self.failed(form?, below, paper, cx)).into_any_element(),
            Kind::Page => {
                let page = page.filter(|_| is_there);
                let above = self.greeter.read(cx).time(paper.window, paper.style).below();
                let page =
                    page.or_else(|| Some(Page::new(self.past.message.as_ref()?, above, paper.style, paper.window)));
                self.reader(page?, paper, cx).into_any_element()
            }
            Kind::Question => self.question(self.past.asks?, paper, cx).into_any_element(),
        };
        let place = div().absolute().top(seen.below).left_0().size_full();
        let place = place.when(seen.share < 1., |place| place.opacity(seen.share)).child(thing);
        let id = match kind {
            Kind::Hint => "hint",
            Kind::People => "list",
            Kind::Form => "form",
            Kind::Failed => "failure",
            Kind::Page => "page",
            Kind::Question => "end",
        };
        Some(if is_there { place.into_any_element() } else { picture(id, place).into_any_element() })
    }

    /// The picture between a row and the form.
    fn flying(&self, paper: &Paper, cx: &App) -> Option<Div> {
        let flight = self.flight.as_ref()?;
        let now = motion::now();
        let person = self.greeter.read(cx).people.iter().find(|person| person.id == flight.of)?;
        // It goes with what it goes to when that is left.
        let goes = self.middle.seen(now).into_iter().find(|(kind, ..)| *kind == flight.to);
        let share = goes.filter(|(.., is_there)| !is_there).map_or(1., |(_, seen, _)| seen.share);
        let (across, at) = (face(paper.window), flight.at(now));
        let picture = scaled(at.across / px(across), point(0.5, 0.5), portrait(Some(person), across, paper.style));
        let place = div().absolute().left(at.x - px(across / 2.)).top(at.y - px(across / 2.)).size(px(across));
        Some(place.when(share < 1., |place| place.opacity(share)).child(picture))
    }
}

impl Render for Screen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let style = Look::of(cx).overview.on(window);
        let display = self.display;
        let page = self.page(window, cx);
        let greeter = self.greeter.read(cx);
        let owns = greeter.owner == Some(display);
        let kind = match () {
            // The last frame is the time alone, which the session begins with.
            () if !owns || greeter.over.is_some() || greeter.ending.is_some() => None,
            () if greeter.asks.is_some() => Some(Kind::Question),
            () if page.is_some() => Some(Kind::Page),
            () if !greeter.prompt => self.hints.then_some(Kind::Hint),
            () if matches!(greeter.who, Who::Choosing(_)) => Some(Kind::People),
            () if greeter.failed.is_some() => Some(Kind::Failed),
            () => Some(Kind::Form),
        };
        let has_corner = owns && greeter.can_leave() && greeter.ending.is_none();
        let (is_first, contrast) = (greeter.has_modal(), greeter.access.high_contrast);
        let now = Now { kind, form: Form::of(greeter), page, has_corner };
        self.moves(&now, &style, window, cx);
        if self.is_moving() {
            window.request_animation_frame();
        }

        let paper = Paper { style: &style, window, contrast, gone: None, scale: 1. };
        let mut page = now.page;
        let (mut middle, time) = (Vec::new(), motion::now());
        for (kind, seen, is_there) in self.middle.seen(time) {
            let page = if kind == Kind::Page { page.take() } else { None };
            middle.extend(self.thing(kind, (seen, is_there), page, &paper, cx));
        }
        middle.extend(self.flying(&paper, cx).map(IntoElement::into_any_element));
        let corner = self.corner.most(time);
        let corner = (corner > 0. || now.has_corner).then(|| {
            let paper = Paper { gone: (!now.has_corner).then_some(&self.gone), ..paper };
            let row = self.corner(&paper, cx);
            let row = div().absolute().top_0().left_0().w_full().opacity(corner).child(row);
            if now.has_corner { row.into_any_element() } else { picture("corner", row).into_any_element() }
        });
        let [paper_share, clock_share] = self.begins.seen(time);
        let (veil, wash) = (self.veil.most(time).max(1. - paper_share), self.wash.most(time));
        let veil = (veil > 0.).then(|| div().absolute().inset_0().occlude().bg(black().opacity(veil)));
        let corner = Vec::from_iter(corner);
        // The keyboard goes through them in this order, and what has to be answered first is over the corner.
        let [first, last] = if is_first { [corner, middle] } else { [middle, corner] };
        let greeter = self.greeter.read(cx);
        let at = |top| div().absolute().top(top).left_0().w_full().flex().justify_center();
        let (time, clocks) = (dwerg_services::clock::now(), greeter.time(window, &style));
        div()
            .id("login")
            .role(Name::Group)
            .aria_label(words::LOGIN)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|screen, event, window, cx| screen.key(event, window, cx)))
            .on_modifiers_changed(cx.listener(|_, _, _, cx| cx.notify()))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |screen, _, _, cx| {
                    if screen.menu.take().is_some() {
                        cx.notify();
                    }
                    if screen.greeter.read(cx).has_modal() {
                        return screen.greeter.update(cx, |greeter, cx| greeter.stays(cx));
                    }
                    screen.greeter.update(cx, |greeter, cx| greeter.touched(display, cx));
                }),
            )
            .size_full()
            .relative()
            .text_color(white())
            .when(wash > 0., |all| all.bg(black().opacity(0.45 * wash)))
            .children(clocks.at.map(|above| {
                let place = at(above).when(clock_share < 1., |place| place.opacity(clock_share));
                place.child(clock(&greeter.format, &time, &clocks.style))
            }))
            .children(first)
            .children(last)
            .children(veil)
    }
}

#[cfg(test)]
mod tests {
    use dwerg_ui::gpui::size;

    use super::*;

    #[test]
    fn the_list_is_in_the_middle_and_shows_whole_rows() {
        let style = Style::new(&dwerg_ui::style::StyleOptions::default());
        let of = |high: f32, count| {
            let room = room(size(px(1920.), px(high)), px(high * 0.14) + style.em(180.) + EDGE, count, &style);
            (f32::from(room.top), room.rows)
        };
        assert_eq!(of(1200., 2), (573., 2));
        assert_eq!(of(1200., 5), (459., 5));
        assert_eq!(of(1200., 12), (421., 6));
        let (top, rows) = of(800., 12);
        assert!(rows == 5 && top >= 800. * 0.14 + 180. + 24., "{top} {rows}");
        assert_eq!(of(300., 12).1, 1);
    }
}
