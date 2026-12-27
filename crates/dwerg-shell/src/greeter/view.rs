//! What a display shows of the login screen: the time everywhere, and the prompt on one of them.

use dwerg_ui::{
    gpui::{
        App, AppContext, Context, DisplayId, Div, Entity, FocusHandle, FontWeight, Hsla, InteractiveElement,
        IntoElement, KeyDownEvent, MouseButton, ParentElement, Pixels, Render, Role as Name, ScrollDelta, ScrollEvent,
        ScrollHandle, SharedString, Size, Stateful, StatefulInteractiveElement, Styled, Window, black, deferred, div,
        prelude::FluentBuilder, px, relative, rgb, white,
    },
    style::{Style, Type},
};
use nd_adwaita::{Glyph, Pointer, glyph};
use nd_icons::Icon;

use super::{
    Greeter, Person, Stage, Who,
    corner::Open,
    list::{List, ROWS},
    reader::first_line,
    thumb::Grab,
    tip::{self, Of, Tip},
};
use crate::{
    lock::view::{Entry, clock, dots, hint, notes, places},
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

/// The login screen on one display.
pub struct Screen {
    pub(super) greeter: Entity<Greeter>,
    display: DisplayId,
    /// What is written in, or the list.
    focus: FocusHandle,
    submit: FocusHandle,
    switch: FocusHandle,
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
}

/// What everything here is drawn on.
pub(super) struct Paper<'a> {
    pub style: &'a Style,
    pub window: &'a Window,
    /// The user needs more contrast than there is.
    contrast: bool,
}

impl Paper<'_> {
    /// A fill that lets the wallpaper through, where the user can do with that.
    pub fn behind(&self, fill: Hsla) -> Hsla {
        if self.contrast { Hsla::from(rgb(SOLID)).blend(fill) } else { fill }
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
struct Room {
    top: Pixels,
    row: Pixels,
    rows: usize,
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
            Self {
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
            }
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
        cx.notify();
    }

    fn paper<'a>(&self, style: &'a Style, window: &'a Window, cx: &App) -> Paper<'a> {
        Paper { style, window, contrast: self.greeter.read(cx).access.high_contrast }
    }
}

/// The initials of somebody, or a sign for whoever is not known.
fn portrait(person: Option<&Person>, size: f32, style: &Style) -> impl IntoElement + use<> {
    let fill: Hsla = rgb(person.map_or(NOBODY, |person| SWATCHES[person.id as usize % SWATCHES.len()])).into();
    let face = div().flex_none().size(px(size)).rounded_full().bg(fill).flex().items_center().justify_center();
    let face = face.text_color(white());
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

/// How large the picture of whoever logs in is.
pub(super) fn face(window: &Window) -> f32 {
    let room = window.viewport_size();
    if room.height < px(860.) || room.width < px(520.) { 72. } else { 96. }
}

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

/// Where something can begin that is below the time.
pub(super) fn above(clock: Option<Pixels>, style: &Style) -> Pixels {
    clock.map_or(px(0.), |clock| clock + style.em(180.)) + EDGE
}

/// Room for as many whole rows as there can be, in the middle of what is below the time.
fn room(size: Size<Pixels>, clock: Option<Pixels>, count: usize, style: &Style) -> Room {
    let row = (style.em(19.) * 2. + px(12.)).ceil().max(px(72.));
    let footer = FOOTER + style.em(38.);
    let above = above(clock, style);
    let below = size.height - EDGE;
    let fits = ((below - above - footer + GAP) / (row + GAP)).floor().max(1.) as usize;
    let rows = count.min(fits).min(ROWS);
    let all = row * rows as f32 + GAP * rows.saturating_sub(1) as f32 + footer;
    let top = (size.height * MIDDLE - all / 2.).min(below - all).max(above);
    Room { top, row, rows, wide: style.em(370.).min(size.width - px(32.)) }
}

impl Screen {
    fn room(&self, window: &Window, cx: &App) -> Room {
        let style = Look::of(cx).overview.on(window);
        let (clock, _) = places(window.viewport_size().height, face(window), &style);
        room(window.viewport_size(), clock, self.greeter.read(cx).people.len(), &style)
    }

    fn person(&self, at: usize, list: &List, room: &Room, style: &Style, cx: &mut Context<Self>) -> Stateful<Div> {
        let people = &self.greeter.read(cx).people;
        let person = &people[at];
        let is_at = at == list.at;
        let twins = people.iter().filter(|other| other.name == person.name).count() > 1;
        let arrow = is_at.then(|| onward(style));
        let name = style.text(div(), Type::Title).line_clamp(if twins { 1 } else { 2 }).child(person.name.clone());
        let login = twins.then(|| style.text(div(), Type::Caption).truncate().child(person.login.clone()));
        let names = div().flex_1().min_w_0().flex().flex_col().child(name).children(login);
        let row = style
            .row()
            .id(("person", at))
            .role(Name::ListBoxOption)
            .aria_label(if twins { format!("{}, {}", person.name, person.login) } else { person.name.clone() })
            .aria_selected(is_at)
            .relative()
            .flex_none()
            .w(room.wide)
            .h(room.row)
            .px(style.em(12.))
            .gap(style.em(14.))
            .rounded(ROW_RADIUS)
            .cursor_default()
            .child(portrait(Some(person), 48., style))
            .child(if style.is_rtl() { names.text_right() } else { names })
            .child(div().flex_none().size(style.em(16.)).children(arrow))
            .on_click(cx.listener(move |screen, _, _, cx| {
                screen.greeter.update(cx, |greeter, cx| greeter.choose(at, cx));
            }));
        if is_at {
            row.bg(black().opacity(0.44)).child(style.shell.focus_ring(false, ROW_RADIUS))
        } else {
            row.hover(|row| row.bg(black().opacity(0.2))).active(|row| row.bg(black().opacity(0.5)))
        }
    }

    fn people(&self, list: &List, style: &Style, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let paper = &self.paper(style, window, cx);
        let count = self.greeter.read(cx).people.len();
        let room = self.room(window, cx);
        let mut list = list.clone();
        list.first = list.first.min(count.saturating_sub(room.rows));
        let shown = list.first..count.min(list.first + room.rows);
        let rows: Vec<_> = shown.map(|at| self.person(at, &list, &room, style, cx)).collect();
        let high = room.row * room.rows as f32 + GAP * room.rows.saturating_sub(1) as f32;
        // How much there is, beside the rows.
        let hidden = count.saturating_sub(room.rows);
        let thumb = (hidden > 0).then(|| {
            let (share, at) = (room.rows as f32 / count as f32, list.first as f32 / hidden as f32);
            Self::thumb(high, share, at, style.is_rtl(), cx)
        });
        let list = div()
            .id("people")
            .role(Name::ListBox)
            .aria_label(words::USERS)
            .relative()
            .h(high)
            .flex()
            .flex_col()
            .gap(GAP)
            .children(rows)
            .children(thumb)
            .on_scroll(cx.listener(|screen, event: &ScrollEvent, window, cx| {
                let room = screen.room(window, cx);
                let lines = match event.delta {
                    ScrollDelta::Lines(lines) => lines.y * 3.,
                    ScrollDelta::Pixels(pixels) => pixels.y / (room.row + GAP),
                };
                screen.turned -= lines;
                let whole = screen.turned.trunc();
                screen.turned -= whole;
                screen.greeter.update(cx, |greeter, cx| greeter.scroll(whole as isize, room.rows, cx));
            }));
        let other = pill("unlisted", words::NOT_LISTED.into(), [None, None], &self.switch, paper);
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

    /// The desktop that is opened, and the others when it is pressed.
    fn desktop(&self, below: Pixels, style: &Style, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let paper = &self.paper(style, window, cx);
        let greeter = self.greeter.read(cx);
        let (_, at) = greeter.choice()?;
        let label: SharedString =
            at.map_or(words::CHOOSE_DESKTOP.into(), |at| greeter.desktops[at].name.clone().into());
        let icons = [None, Some(Glyph::symbolic(Icon::ChevronDown, "pan-down-symbolic"))];
        let says = if at.is_some() { words::desktop(&label) } else { label.clone() };
        let pill = pill("desktop", label, icons, &self.desktop, paper)
            .aria_label(says)
            .aria_expanded(self.menu_of(Open::Desktop).is_some())
            .on_click(cx.listener(move |screen, _, window, cx| screen.choose_desktop(below, window, cx)));
        let menu = self.menu_of(Open::Desktop).map(|menu| {
            let size = menu.read(cx).size();
            let high = style.em(38.) + px(6.);
            // Where there is more room.
            let is_above = window.viewport_size().height - below - high < size.height + px(12.);
            let place = div().absolute().left(relative(0.5)).ml(size.width / -2.).occlude();
            let place = if is_above { place.bottom(high) } else { place.top(high) };
            // A press beside it closes it, and one on it is not beside it.
            let place = place.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
            deferred(place.on_key_down(|_, _, cx| cx.stop_propagation()).child(menu.clone()))
        });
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
    fn failed(
        &self,
        below: Pixels,
        style: &Style,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let paper = &self.paper(style, window, cx);
        let greeter = self.greeter.read(cx);
        let failed = greeter.failed.flatten();
        let name = failed.map(|failed| greeter.desktops[failed].name.clone());
        let says = name.map_or(words::NO_SESSION.into(), |name| words::did_not_start(&name));
        let others: Vec<_> = (0..greeter.desktops.len()).filter(|other| Some(*other) != failed).collect();
        let person = if let Who::Listed(person) = &greeter.who { Some(person) } else { None };
        let has_others = greeter.people.len() > 1;
        let title = div().relative().child(style.text(div(), Type::Title).child(greeter.title()));
        let above = div().absolute().bottom(relative(1.)).left_0().w_full().pb(style.em(12.)).flex().justify_center();
        let title = title.child(above.child(portrait(person, face(window), style)));
        let again = |screen: &mut Self, into, window: &mut Window, cx: &mut Context<Self>| {
            window.focus(&screen.focus, cx);
            screen.greeter.update(cx, |greeter, cx| greeter.begin_again(into, cx));
        };
        let same = pill("again", words::TRY_AGAIN.into(), [None, None], &self.submit, paper);
        let same = same.on_click(cx.listener(move |screen, _, window, cx| again(screen, None, window, cx)));
        let other = match others[..] {
            [other] => {
                let label = words::use_desktop(&self.greeter.read(cx).desktops[other].name);
                let pill = light_pill("other", label, &self.desktop, paper);
                let into = Some(other);
                Some(pill.on_click(cx.listener(move |screen, _, window, cx| again(screen, into, window, cx))))
            }
            _ => None,
        };
        let choice = self.desktop(below + style.em(CHOICE_FAILED), style, window, cx);
        let icon = Glyph::symbolic(Icon::User, "system-switch-user-symbolic");
        let switch = has_others.then(|| {
            let pill = pill("switch", words::SWITCH_USER.into(), [Some(icon), None], &self.switch, paper);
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

    fn prompt(
        &self,
        below: Pixels,
        style: &Style,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let paper = &self.paper(style, window, cx);
        let greeter = self.greeter.read(cx);
        let written = greeter.secret.text();
        let names = greeter.who == Who::Unlisted;
        let is_secret = !names && greeter.stage != Stage::Asks { echo: true };
        let is_busy = matches!(greeter.stage, Stage::Looks | Stage::Opens);
        let shown = match greeter.stage {
            _ if !is_secret => written.to_owned(),
            // What was sent stays there until it is known to be wrong.
            Stage::Looks | Stage::Opens if written.is_empty() => dots(greeter.sent),
            _ => dots(written.chars().count()),
        };
        let icon =
            if names { (Icon::User, "avatar-default-symbolic") } else { (Icon::Lock, "system-lock-screen-symbolic") };
        let question = greeter.question.clone();
        // The arrow has room of its own in it.
        let line = style.entry_size().width - style.em(24. + 37.) - px(34.);
        let one = style.text_height(&"A".into(), Type::Body, line, window);
        let is_long = !names && style.text_height(&question, Type::Body, line, window) > one * 1.5;
        let wide = style.em(500.).min(window.viewport_size().width - px(32.));
        let says = match (is_long, greeter.note.clone()) {
            (true, Some(note)) => Some(format!("{question}\n{note}").into()),
            (true, None) => Some(question.clone()),
            (false, note) => note,
        };
        let more = says.as_ref().and_then(|says| first_line(says, wide, style, window));
        // Which of several passwords it is has to be known also while it is written.
        let step = (greeter.expired && !written.is_empty()).then(|| question.clone());
        let question = match is_long {
            true if is_secret => words::PASSWORD.into(),
            true => words::ANSWER.into(),
            false => question,
        };
        let entry = Entry { question, shown, is_secret, is_busy, icon };
        let person = if let Who::Listed(person) = &greeter.who { Some(person) } else { None };
        let title = div().relative().child(style.text(div(), Type::Title).child(greeter.title()));
        // It hangs from the name, which stays where the lock has it.
        let face_of = portrait(person, face(window), style);
        let above = div().absolute().bottom(relative(1.)).left_0().w_full().pb(style.em(12.)).flex().justify_center();
        let caps = (window.capslock().on && is_secret).then(|| words::CAPS_LOCK.into());
        let has_more = more.is_some();
        let notes = notes([step, greeter.expired.then(|| words::EXPIRED.into()), caps], style).min_h(style.em(60.));
        let note = |text| style.text(div(), Type::Body).text_center().max_w(wide).child(text);
        let notes = match more {
            Some(line) => notes.child(note(line).truncate()),
            None => notes.children(says.clone().map(note)),
        };
        let read = says.filter(|_| has_more).map(|says| {
            let pill = pill("read", words::READ_MESSAGE.into(), [None, None], &self.read, paper);
            // The next try begins with a press beside it, and the message is gone with that.
            let pill = pill.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
            pill.on_click(cx.listener(move |screen, _, _, cx| screen.read_all(says.clone(), cx)))
        });
        let several = greeter.people.len() > 1;
        let back = |label| (label, Glyph::symbolic(Icon::ArrowLeft, "go-previous-symbolic"));
        let other = |label| (label, Glyph::symbolic(Icon::User, "system-switch-user-symbolic"));
        let switch = match &greeter.who {
            _ if is_busy || greeter.expired => None,
            Who::Listed(_) => Some(other(if several { words::SWITCH_USER } else { words::OTHER_USER })),
            Who::Unlisted if greeter.people.is_empty() => None,
            Who::Unlisted | Who::Named(_) => Some(back(words::BACK)),
            Who::Choosing(_) => None,
        };
        let is_back = !matches!(greeter.who, Who::Listed(_));
        let does = match () {
            () if greeter.expired && greeter.question == words::CONFIRM_PASSWORD => words::CHANGE_PASSWORD,
            () if greeter.expired || names => words::GO_ON,
            () => words::LOGIN,
        };
        let cancel = (greeter.expired && !is_busy).then(|| {
            let pill = pill("cancel", words::CANCEL.into(), [None, None], &self.switch, paper);
            pill.on_click(cx.listener(|screen, _, window, cx| {
                window.focus(&screen.focus, cx);
                screen.greeter.update(cx, Greeter::cancel);
            }))
        });
        let name = (self.tip.of() == Some(Of::Submit)).then(|| {
            let (name, wide) = tip::tip(&does.into(), style, window);
            let place = div().absolute().left(relative(0.5)).ml(wide / -2.);
            deferred(place.top(relative(1.)).mt(tip::AWAY).child(name))
        });
        let submit = div()
            .id("submit")
            .role(Name::Button)
            .aria_label(does)
            .track_focus(&self.submit)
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
            let pill = pill("switch", label.into(), [Some(icon), None], &self.switch, paper);
            pill.on_click(cx.listener(move |screen, _, window, cx| {
                window.focus(&screen.focus, cx);
                let does = if is_back { Greeter::back } else { Greeter::switch };
                screen.greeter.update(cx, does);
            }))
        });
        let desktop = self.desktop(below + style.em(CHOICE), style, window, cx);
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
            .child(title.child(above.child(face_of)))
            .child(entry.show(style).when(paper.contrast, |entry| entry.border_1().border_color(white())).child(submit))
            .child(div().flex().flex_col().items_center().child(notes).child(actions))
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let is_at = |button: &FocusHandle| button.is_focused(window);
        let on_button = [&self.submit, &self.read, &self.switch, &self.desktop].into_iter().any(is_at);
        let greeter = self.greeter.read(cx);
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

impl Render for Screen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let style = Look::of(cx).overview.on(window);
        let display = self.display;
        let (above, below) = places(window.viewport_size().height, face(window), &style);
        let at = |top| div().absolute().top(top).left_0().w_full().flex().justify_center();
        let greeter = self.greeter.read(cx);
        let owns = greeter.owner == Some(display);
        let has_failed = greeter.failed.is_some();
        let list = if let Who::Choosing(list) = &greeter.who { Some(list.clone()) } else { None };
        let asks = greeter.asks.filter(|_| owns);
        let has_corner = owns && greeter.can_leave();
        let page = self.page(window, cx).filter(|_| owns);
        let paper = self.paper(&style, window, cx);
        let inside = match (greeter.prompt, list) {
            _ if asks.is_some() => asks.map(|asks| self.question(asks, &paper, cx).into_any_element()),
            _ if page.is_some() => page.map(|page| self.reader(page, &paper, cx).into_any_element()),
            (true, Some(list)) if owns => Some(self.people(&list, &style, window, cx).into_any_element()),
            (true, _) if owns && has_failed => {
                Some(at(below).child(self.failed(below, &style, window, cx)).into_any_element())
            }
            (true, None) if owns => Some(at(below).child(self.prompt(below, &style, window, cx)).into_any_element()),
            // The last frame is the time alone, which the session begins with.
            (false, _) if owns && greeter.over.is_none() => Some(at(below).child(hint(&style)).into_any_element()),
            _ => None,
        };
        let corner = has_corner.then(|| self.corner(&paper, cx).into_any_element());
        let greeter = self.greeter.read(cx);
        // The keyboard goes through them in this order, and what has to be answered first is over the corner.
        let [first, last] = if greeter.has_modal() { [corner, inside] } else { [inside, corner] };
        let now = dwerg_services::clock::now();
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
            .on_mouse_move(cx.listener(|screen, event, window, cx| {
                if screen.grab.is_some() {
                    let rows = screen.room(window, cx).rows;
                    screen.drag(event, rows, cx);
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::drops))
            .size_full()
            .relative()
            .text_color(white())
            .when(greeter.access.high_contrast, |all| all.bg(black().opacity(0.45)))
            .children(above.map(|above| at(above).child(clock(&greeter.format, &now, &style))))
            .children(first)
            .children(last)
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
            let room = room(size(px(1920.), px(high)), Some(px(high * 0.14)), count, &style);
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
