//! What opens from the clock: the notifications that were kept, app by app, and the month beside them.
//!
//! [`list`] says where each card belongs and [`motion`] where it is on its way there. The popup is as high as the list
//! needs, so while that changes the shell says with every frame how much of its picture is the popup.

mod below;
mod list;
mod month;
mod motion;
mod world;

use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
};

use dwerg_plugin_api::{Row, Section};
use dwerg_services::{
    calendar::{Ago, Month},
    clock::{ClockFormat, Locale, Moment, NaiveDate, locale},
};
use dwerg_ui::{
    glide::Glide,
    gpui::{
        AnyElement, App, AppContext, Bounds, Context, Div, Entity, FocusHandle, InteractiveElement, IntoElement,
        KeyDownEvent, ParentElement, Pixels, Render, Role as Name, ScrollDelta, ScrollEvent, ScrollHandle,
        SharedString, Size, StatefulInteractiveElement, Styled, Window, canvas, div, point, px, size,
    },
    style::{Style, Type, all_of},
};
use nd_adwaita::{Fades, Glyph, button::STROKE, glyph, scroll::page_fade};
use nd_icons::Icon;

pub(crate) use self::month::at;
use self::{
    list::{Pile, Spot, Thing},
    motion::Motion,
};
use crate::{
    focus,
    look::Look,
    model::Desktop,
    notifications::{
        Kept, LIST, Moved, Notifications, Sender,
        card::{self, Card, Cards, Hands, Key, On},
    },
    panel::{
        Clock,
        plugins::{self, Agenda, Board},
    },
    parts::{self, Driver, Kind, Part, Stop},
    surface::{Role, State, Surface, SurfaceEvent, SurfaceOptions, open_surface},
    words,
};

// Lengths of GNOME's at a font of 11 pt, from the popup's corner.
const RADIUS: f32 = 28.;
/// Round the list, how wide it is, and how much of the popup is under it.
const AROUND: f32 = 11.;
const LIST_WIDE: f32 = 413.;
const UNDER: f32 = 60.;
/// The line between the list and the month.
const LINE: f32 = 442.;
/// The button that clears the list: from the side, from the lower edge, and its size.
const CLEAR: (f32, f32, f32, f32) = (23., 48., 86., 28.);
/// In the heading of an app: its name, and the button that folds it.
const NAME: f32 = 10.;
const FOLD: (f32, f32, f32) = (375., 6., 32.);
/// The bell, its room, and that with the words under it, where there is nothing. GNOME's own bell has more round it.
const BELL: f32 = 80.;
const BELL_ROOM: f32 = 96.;
const NOTHING: f32 = 133.;
/// How far two fingers go for a month.
const TURN: f32 = 40.;

/// A button of the popup's own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Do {
    /// Stacks the cards of the open app again.
    Fold,
    /// Puts all notifications away.
    Clear,
    /// Goes to the month of today.
    Today,
    /// Goes to the month before.
    Before,
    /// Goes to the one after.
    After,
    /// Shows what is on a day. It is the day that is looked at, wherever that is.
    Day,
}

impl Do {
    fn id(self) -> &'static str {
        match self {
            Self::Fold => "fold",
            Self::Clear => "clear",
            Self::Today => "today",
            Self::Before => "before",
            Self::After => "after",
            Self::Day => "selected-day",
        }
    }

    /// Where the keyboard comes to it: the cards are between the first and the second.
    fn order(self) -> isize {
        match self {
            Self::Fold => 0,
            Self::Clear => isize::MAX - 5,
            Self::Today => isize::MAX - 4,
            Self::Before => isize::MAX - 3,
            Self::After => isize::MAX - 2,
            Self::Day => isize::MAX - 1,
        }
    }
}

/// A length of the whole that goes to where it belongs.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Whole {
    Popup,
    List,
    /// How much is seen of the words for an empty list.
    Nothing,
}

/// The popup.
pub(crate) struct Calendar {
    notices: Entity<Notifications>,
    clock: Entity<Clock>,
    desktop: Entity<Desktop>,
    surface: Option<Surface>,
    locale: Locale,
    week_numbers: bool,
    first_day: Option<dwerg_services::calendar::Weekday>,
    world: world::Clocks,
    /// The user's events, if a plugin shows them, and the day that they are shown of.
    agenda: Option<Rc<Agenda>>,
    selected: NaiveDate,
    format: ClockFormat,
    /// What plugins have to show, each with its name.
    sections: Vec<(SharedString, Vec<Row>)>,
    below: ScrollHandle,
    /// GPUI draws a view again for whatever it has read, and the clock can go every second.
    now: Moment,
    today: NaiveDate,
    month: Month,
    is_open: bool,
    /// It still can be while it closes.
    is_seen: bool,
    /// The largest that the display has room for.
    most: Size<Pixels>,
    /// The app whose cards are not in a stack.
    open_app: Option<SharedString>,
    /// Cards that show all of their text.
    expanded: HashSet<u64>,
    /// What is on the cards that can be seen, which some that are gone still are for a moment.
    shown: HashMap<u64, (Kept, Sender)>,
    motion: Motion,
    whole: Glide<Whole>,
    hands: Hands<Key>,
    own: Hands<Do>,
    all: FocusHandle,
    scroll: ScrollHandle,
    /// How far two fingers have gone on the month.
    turned: f32,
    /// How long ago each notification was, as it is written.
    ages: Vec<Ago>,
    parts: Vec<Part>,
}

/// How the user has times written.
fn format_of(wanted: &dwerg_settings::Clock) -> ClockFormat {
    let format = ClockFormat::of_region(locale(|name| std::env::var(name).ok()));
    let hours_24 = wanted.format.map_or(format.hours_24, |hours| hours == dwerg_settings::Hours::Day);
    ClockFormat { hours_24, ..format }
}

/// Makes it, closed.
pub(crate) fn open(
    notices: Entity<Notifications>,
    clock: Entity<Clock>,
    desktop: Entity<Desktop>,
    wanted: &dwerg_settings::Clock,
    cx: &mut App,
) -> anyhow::Result<Entity<Calendar>> {
    let week_numbers = wanted.week_numbers;
    let calendar = cx.new(|cx| {
        cx.observe(&notices, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&notices, |calendar: &mut Calendar, _, Moved, cx| calendar.hang(cx)).detach();
        cx.observe(&clock, |calendar, _, cx| calendar.read_clock(cx)).detach();
        let board = plugins::board(cx);
        cx.observe(&board, |calendar, board, cx| calendar.read_board(&board, cx)).detach();
        let now = clock.read(cx).now();
        let today = now.date_naive();
        Calendar {
            notices,
            clock,
            desktop,
            surface: None,
            locale: locale(|name| std::env::var(name).ok()),
            week_numbers,
            first_day: world::first(wanted.first_day),
            world: world::Clocks::new(wanted, now),
            agenda: None,
            selected: today,
            format: format_of(wanted),
            sections: Vec::new(),
            below: ScrollHandle::new(),
            now,
            today,
            month: Month::of(today),
            is_open: false,
            is_seen: false,
            most: size(Pixels::MAX, Pixels::MAX),
            open_app: None,
            expanded: HashSet::new(),
            shown: HashMap::new(),
            motion: Motion::default(),
            whole: Glide::default(),
            hands: Hands::default(),
            own: Hands::default(),
            all: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            turned: 0.,
            ages: Vec::new(),
            parts: Vec::new(),
        }
    });
    let style = &Look::of(cx).desktop;
    let height = month::HIGH + calendar.read(cx).below();
    let first = size(style.em(LINE) + month::wide(week_numbers, style), style.em(height));
    let options = SurfaceOptions { role: Role::Popup, name: LIST.into(), display: None, size: first };
    let (view, heard) = (calendar.clone(), calendar.downgrade());
    let listener = move |event, cx: &mut App| {
        heard.update(cx, |calendar, cx| calendar.hear(event, cx)).ok();
    };
    let surface = open_surface(cx, options, listener, move |_, _| view)?;
    calendar.update(cx, |calendar, cx| {
        calendar.surface = Some(surface);
        calendar.hang(cx);
    });
    Ok(calendar)
}

impl Calendar {
    fn hear(&mut self, event: SurfaceEvent, cx: &mut Context<Self>) {
        match event {
            SurfaceEvent::Bounds(most) => {
                self.most = most;
                cx.notify();
            }
            SurfaceEvent::Opened(_) => {
                (self.is_open, self.is_seen) = (true, true);
                let in_use = self.desktop.read(cx).popup_display(cx);
                self.notices.update(cx, |notices, cx| {
                    notices.seats.opened(in_use);
                    notices.set_listed(true, cx);
                });
                self.focus_on(self.all.clone(), cx);
            }
            SurfaceEvent::Closed(_) => {
                self.is_open = false;
                self.notices.update(cx, |notices, cx| {
                    notices.seats.closed();
                    notices.set_listed(false, cx);
                });
            }
            // Until then it can be seen, and it opens with what it was drawn with last.
            SurfaceEvent::Settled(State::Closed) if !self.is_open => {
                self.is_seen = false;
                (self.month, self.open_app) = (Month::of(self.today), None);
                self.selected = self.today;
                self.below.set_offset(point(px(0.), px(0.)));
                self.look_at_month(cx);
                self.expanded.clear();
                self.scroll.set_offset(point(px(0.), px(0.)));
                cx.notify();
            }
            _ => {}
        }
    }

    /// Opens from the clock of every bar.
    fn hang(&self, cx: &mut Context<Self>) {
        let Some(surface) = &self.surface else { return };
        self.notices.update(cx, |notices, _| notices.seats.hang(surface));
    }

    pub fn configure(&mut self, wanted: &dwerg_settings::Clock, cx: &mut Context<Self>) {
        self.week_numbers = wanted.week_numbers;
        self.first_day = world::first(wanted.first_day);
        self.world = world::Clocks::new(wanted, self.now);
        self.format = format_of(wanted);
        cx.notify();
    }

    fn read_board(&mut self, board: &Entity<Board>, cx: &mut Context<Self>) {
        let board = board.read(cx);
        self.agenda = board.agenda.clone();
        let section = |(_, section): (&String, &Section)| (section.title.clone().into(), section.rows.clone());
        self.sections = board.sections().filter(|(_, section)| !section.rows.is_empty()).map(section).collect();
        cx.notify();
    }

    /// Has the events of the month that is shown read, unless they are.
    fn look_at_month(&self, cx: &mut Context<Self>) {
        let month = self.month;
        plugins::board(cx).update(cx, |board, _| board.look_at(month));
    }

    fn select(&mut self, day: NaiveDate, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = day;
        if self.month != Month::of(day) {
            self.month = Month::of(day);
            self.look_at_month(cx);
        }
        self.below.set_offset(point(px(0.), px(0.)));
        window.focus(&self.own.focus(Do::Day, cx), cx);
        cx.notify();
    }

    /// The arrows go from day to day while one has the keyboard.
    fn step_day(&mut self, key: &str, rtl: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.agenda.is_none() || self.own.focused(window) != Some(Do::Day) {
            return false;
        }
        let days = match key {
            "left" => {
                if rtl {
                    1
                } else {
                    -1
                }
            }
            "right" => {
                if rtl {
                    -1
                } else {
                    1
                }
            }
            "up" => -7,
            "down" => 7,
            _ => return false,
        };
        let steps = self.selected.iter_days().nth(usize::try_from(days).unwrap_or_default());
        let back = || self.selected.iter_days().rev().nth(usize::try_from(-days).unwrap_or_default());
        if let Some(day) = if days < 0 { back() } else { steps } {
            self.select(day, window, cx);
        }
        true
    }

    /// Shows the time that it is, when that makes a difference.
    fn read_clock(&mut self, cx: &mut Context<Self>) {
        let now = self.clock.read(cx).now();
        if self.world.update(now) {
            cx.notify();
        }
        self.now = now;
        let today = now.date_naive();
        if self.today != today {
            if self.month == Month::of(self.today) {
                self.month = Month::of(today);
            }
            if self.selected == self.today {
                self.selected = today;
            }
            self.today = today;
            cx.notify();
        }
        let groups = self.notices.read(cx).groups();
        let ages: Vec<_> =
            groups.iter().flat_map(|group| &group.all).map(|kept| Ago::of(kept.notice.at, now)).collect();
        if self.ages != ages {
            self.ages = ages;
            cx.notify();
        }
    }

    /// Gives the keyboard to something once the view is no longer in use.
    fn focus_on(&self, handle: FocusHandle, cx: &mut App) {
        let Some(surface) = self.surface.clone() else { return };
        cx.defer(move |cx| {
            if let Err(error) = surface.window().update(cx, |_, window, cx| window.focus(&handle, cx)) {
                tracing::debug!("the calendar went before it had the keyboard: {error}");
            }
        });
    }

    fn press_own(&mut self, what: Do, window: &mut Window, cx: &mut Context<Self>) {
        match what {
            Do::Fold => {
                self.open_app = None;
                window.focus(&self.all, cx);
            }
            Do::Clear => {
                self.open_app = None;
                window.focus(&self.all, cx);
                self.notices.update(cx, Notifications::clear);
            }
            Do::Today => (self.month, self.selected) = (Month::of(self.today), self.today),
            // The day goes along, so that the keyboard has one to come to.
            Do::Before | Do::After => {
                self.month = self.month.step(if what == Do::Before { -1 } else { 1 });
                self.selected = if self.month == Month::of(self.today) { self.today } else { self.month.first() };
            }
            Do::Day => {}
        }
        if matches!(what, Do::Today | Do::Before | Do::After) {
            self.below.set_offset(point(px(0.), px(0.)));
            self.look_at_month(cx);
        }
        cx.notify();
    }

    fn key(&mut self, event: &KeyDownEvent, rtl: bool, window: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            key if self.step_day(key, rtl, window, cx) => {}
            "escape" => self.surface.iter().for_each(Surface::close),
            "pageup" => self.press_own(Do::Before, window, cx),
            "pagedown" => self.press_own(Do::After, window, cx),
            "up" => window.focus_prev(cx),
            "down" => window.focus_next(cx),
            _ if focus::step(event, rtl, window, cx) => {}
            _ => return,
        }
        self.reveal(window, cx);
        cx.stop_propagation();
    }

    /// Scrolls to the card that has the keyboard.
    fn reveal(&self, window: &Window, cx: &mut Context<Self>) {
        let Some((number, ..)) = self.hands.focused(window) else { return };
        let style = self.style(window, cx);
        let (places, _) = list::places(&self.piles(&style, window, cx), |length| style.em(length));
        let Some((_, spot)) = places.iter().find(|(thing, _)| *thing == Thing::Card(number)) else { return };
        let beside = style.em(AROUND);
        let seen = window.viewport_size().height - style.em(AROUND + UNDER);
        let to = (-self.scroll.offset().y).min(spot.top - beside).max(spot.top + spot.high + beside - seen);
        self.scroll.set_offset(point(px(0.), -to.max(px(0.))));
        cx.notify();
    }

    fn turn(&mut self, event: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.turned += match event.delta {
            ScrollDelta::Lines(lines) => (lines.y + lines.x).signum() * TURN,
            ScrollDelta::Pixels(pixels) => (pixels.y + pixels.x).as_f32(),
        };
        if self.turned.abs() >= TURN {
            self.press_own(if self.turned > 0. { Do::Before } else { Do::After }, window, cx);
            self.turned = 0.;
        }
    }

    /// How wide it is.
    fn wide(&self, style: &Style) -> Pixels {
        style.em(LINE) + month::wide(self.week_numbers, style)
    }

    /// The style of the moment, in which all of it has room on the display.
    fn style(&self, window: &Window, cx: &App) -> Style {
        let style = Look::of(cx).desktop.on(window);
        let wide = self.wide(&style);
        let style = style.fitted(wide, self.most.width);
        let minimum = style.em(month::HIGH + self.below().min(88.));
        style.fitted(minimum, self.most.height)
    }

    fn is_open_app(&self, name: &SharedString, count: usize) -> bool {
        count > 1 && self.open_app.as_ref() == Some(name)
    }

    /// The apps with the heights that their cards have.
    fn piles(&self, style: &Style, window: &Window, cx: &App) -> Vec<Pile> {
        let wide = style.em(LIST_WIDE);
        let notices = self.notices.read(cx);
        let pile = |group: &crate::notifications::Group| {
            let is_open = self.is_open_app(&group.name, group.all.len());
            let is_stack = group.all.len() > 1 && !is_open;
            let high = |kept: &Kept| {
                let expanded = !is_stack && self.expanded.contains(&kept.number);
                (kept.number, card::height(kept, wide, expanded, style, window))
            };
            Pile { name: group.name.clone(), is_open, cards: group.all.iter().map(high).collect() }
        };
        notices.groups().iter().map(pile).collect()
    }

    /// Has the compositor show this much of the picture, from the commit on that this frame ends with.
    fn cut(&mut self, size: Size<Pixels>, visible: Size<Pixels>, radius: Pixels) {
        let Some(surface) = &self.surface else { return };
        let all = Bounds { origin: point(px(0.), px(0.)), size };
        let frame = Bounds { size: visible, ..all };
        let part =
            |kind, rect: Bounds<Pixels>| Part::new(kind, Driver::Track, rect.size, vec![(0, Stop::picture(rect))]);
        let parts = vec![part(Kind::Frame, frame), part(Kind::Picture, all)];
        if self.parts != parts {
            surface.role().set_radius(radius.into());
            parts::set(surface.role(), &parts);
            self.parts = parts;
        }
    }

    /// What stands over the cards of the open app.
    fn heading(&self, name: &SharedString, spot: &Spot, style: &Style, window: &Window, cx: &Context<Self>) -> Div {
        let wide = style.em(LIST_WIDE);
        let room = |left: f32, top: f32, wide_: f32, high: f32| {
            let origin = point(style.em(left), spot.top + style.em(top));
            at(Bounds { origin, size: size(style.em(wide_), style.em(high)) }, wide, style)
        };
        let (left, top, side) = FOLD;
        let said = self.app_name(name, cx);
        let line = style.text(room(NAME, top, left - NAME, side), Type::Heading).flex().items_center();
        let line = if style.is_rtl() { line.flex_row_reverse() } else { line };
        let line = line.text_color(style.shell.text).child(div().truncate().child(all_of(&said)));
        let chevron = |icon, name, lower: f32| {
            let shape = glyph(Glyph::symbolic(icon, name), style.em(16.), style.shell.text, STROKE);
            div().absolute().left_0().top(style.em(lower)).child(shape)
        };
        let icon = div().relative().size(style.em(16.));
        let icon = icon.child(chevron(Icon::ChevronDown, "pan-down-symbolic", -4.)).child(chevron(
            Icon::ChevronUp,
            "pan-up-symbolic",
            4.,
        ));
        let fold = room(left, top, side, side);
        let fold = self.button(Do::Fold, fold, false, style.em(side / 2.), style, window, cx);
        let fold = fold.flex().items_center().justify_center().aria_label(words::COLLAPSE).child(icon);
        div().absolute().inset_0().opacity(spot.seen).child(line).child(fold)
    }

    fn app_name(&self, name: &SharedString, cx: &App) -> SharedString {
        let notices = self.notices.read(cx);
        let group = notices.groups().iter().find(|group| group.name == *name);
        let first = group.and_then(|group| group.all.first());
        first.map_or_else(|| name.clone(), |kept| notices.sender(&kept.notice, cx).name)
    }

    /// The words for an empty list, which are this much there.
    fn nothing(&self, seen: f32, high: Pixels, style: &Style) -> Div {
        let [bell, text] = style.calendar().empty;
        let icon = Glyph::symbolic(Icon::BellOff, "preferences-system-notifications-symbolic");
        let icon = glyph(icon, style.em(BELL), bell, STROKE * (BELL / 24.));
        let room = Bounds {
            origin: point(style.em(AROUND), style.shell.look.grid.snap((high - style.em(NOTHING)) / 2.)),
            size: size(style.em(LIST_WIDE + AROUND), style.em(NOTHING)),
        };
        let whole = self.wide(style);
        let words = style.text(div(), Type::Heading).text_color(text).child(words::NO_NOTIFICATIONS);
        let column = at(room, whole, style).flex().flex_col().items_center().justify_between();
        let icon = div().h(style.em(BELL_ROOM)).flex().items_center().child(icon);
        column.opacity(seen).child(icon).child(words)
    }
}

impl Cards for Calendar {
    fn fades(&mut self) -> &mut Fades<Key> {
        &mut self.hands.fades
    }

    fn press(&mut self, (number, on, _): Key, window: &mut Window, cx: &mut Context<Self>) {
        let notices = self.notices.read(cx);
        let group = notices.groups().iter().find(|group| group.all.iter().any(|kept| kept.number == number));
        // One that is on its way out does nothing any more.
        let Some((name, count)) = group.map(|group| (group.name.clone(), group.all.len())) else { return };
        let next = group.and_then(|group| {
            let at = group.all.iter().position(|kept| kept.number == number)?;
            group.all.get(at + 1).or_else(|| group.all.get(at.checked_sub(1)?)).map(|kept| kept.number)
        });
        match on {
            On::Card if count > 1 && !self.is_open_app(&name, count) => self.open_app = Some(name),
            On::Card => {
                self.surface.iter().for_each(Surface::close);
                self.notices.update(cx, |notices, cx| notices.open(number, cx));
            }
            On::Expand => {
                if !self.expanded.remove(&number) {
                    self.expanded.insert(number);
                }
            }
            On::Close => {
                let had_keyboard = self.hands.focused(window).is_some_and(|(of, ..)| of == number);
                if had_keyboard {
                    let next = next.map(|next| self.hands.focus((next, On::Card, 0), cx));
                    window.focus(&next.unwrap_or_else(|| self.all.clone()), cx);
                }
                self.notices.update(cx, |notices, cx| notices.dismiss(number, cx));
            }
            On::Button(button) => {
                self.surface.iter().for_each(Surface::close);
                self.notices.update(cx, |notices, cx| notices.press(number, button, cx));
            }
        }
        cx.notify();
    }
}

impl Render for Calendar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let style = self.style(window, cx);
        // What nobody sees is where it belongs, for the next time.
        let time = style.time().filter(|_| self.is_seen);
        let piles = self.piles(&style, window, cx);
        let (places, list_high) = list::places(&piles, |length| style.em(length));
        let shown = self.motion.go(&places, time);

        let notices = self.notices.read(cx);
        for kept in notices.groups().iter().flat_map(|group| &group.all) {
            self.shown.insert(kept.number, (kept.clone(), notices.sender(&kept.notice, cx)));
        }
        let motion = &self.motion;
        self.shown.retain(|number, _| motion.has(&Thing::Card(*number)));
        self.expanded.retain(|number| motion.has(&Thing::Card(*number)));
        self.hands.keep(|(number, ..)| motion.has(&Thing::Card(*number)));

        let [around, under] = [AROUND, UNDER].map(|length| style.em(length));
        let month_height = style.em(month::HIGH + self.below());
        let wanted = month_height.max(around + list_high + under).min(self.most.height.max(px(1.)));
        let is_empty = piles.is_empty() && !self.motion.is_leaving();
        let high = self.whole.sample(Whole::Popup, wanted, time);
        let list_now = self.whole.sample(Whole::List, list_high, time);
        let nothing = self.whole.sample(Whole::Nothing, px(if is_empty { 100. } else { 0. }), time).as_f32() / 100.;
        if time.is_some_and(|now| self.motion.is_moving(now) || self.whole.moving(now)) {
            window.request_animation_frame();
        }

        let whole = self.wide(&style);
        let now = window.viewport_size();
        // While it moves the picture is as high as the popup gets, and it is cut.
        let picture = size(whole, if high == wanted { wanted } else { wanted.max(now.height.min(self.most.height)) });
        if let Some(surface) = self.surface.as_ref().filter(|s| s.asked() != crate::surface::viewport(picture)) {
            let surface = surface.clone();
            window.defer(cx, move |window, _| {
                surface.fit(window, picture);
            });
        }
        let high = high.min(now.height);

        let wide = style.em(LIST_WIDE);
        let mut things: Vec<AnyElement> = Vec::new();
        for (order, (thing, spot)) in (1..).zip(&shown) {
            if spot.seen <= 0. {
                continue;
            }
            let number = match thing {
                Thing::Heading(name) => {
                    things.push(self.heading(name, spot, &style, window, cx).into_any_element());
                    continue;
                }
                Thing::Card(number) => number,
            };
            let Some((kept, sender)) = self.shown.get(number) else { continue };
            let is_first = piles.iter().any(|pile| !pile.is_open && pile.cards.len() > 1 && pile.cards[0].0 == *number);
            let is_under = spot.depth > 0.;
            let expanded = !is_first && !is_under && self.expanded.contains(number);
            let card = Card {
                kept,
                sender: sender.clone(),
                hands: &self.hands,
                now: self.now,
                expanded,
                expands: !is_first && card::has_more(kept, wide, &style, window),
                depth: spot.depth,
                dim: spot.dim,
                copy: usize::from(is_under),
                content: (1. - spot.depth).max(0.),
                order,
            };
            let room = card::room(spot.inset, spot.top, wide - spot.inset * 2., spot.high);
            things.push(
                div()
                    .absolute()
                    .inset_0()
                    .opacity(spot.seen)
                    .child(card.draw(room, &style, window, cx))
                    .into_any_element(),
            );
        }
        // The first card of a stack is over those that come after it.
        things.reverse();

        let view = (high - around - under).max(px(0.));
        let past = -self.scroll.offset().y;
        let shade = |hidden, top| page_fade(style.shell.surface, px(0.), view, hidden, top);
        let list = div()
            .id("list")
            .role(Name::List)
            .aria_label(words::NOTIFICATIONS)
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .on_scroll(cx.listener(|_, _, _, cx| cx.notify()))
            .child(div().relative().w(wide).h(list_now).children(things));
        let list = at(Bounds { origin: point(around, around), size: size(wide, view) }, whole, &style)
            .child(list)
            .children(shade(past.max(px(0.)), true))
            .children(shade((list_now - view - past).max(px(0.)), false));

        let (left, from_edge, clear_wide, clear_high) = CLEAR;
        let clear = (!piles.is_empty()).then(|| {
            let origin = point(style.em(left), high - style.em(from_edge));
            let words = SharedString::from(words::CLEAR);
            let wide = style.em(clear_wide).max(style.text_width(&words, Type::Title, window) + style.em(48.));
            let place = at(Bounds { origin, size: size(wide, style.em(clear_high)) }, whole, &style);
            let place = style.text(place, Type::Title).text_color(style.shell.text);
            let button = self.button(Do::Clear, place, false, style.em(clear_high / 2.), &style, window, cx);
            button.flex().items_center().justify_center().aria_label(words.clone()).child(words)
        });

        let hair = style.shell.look.grid.hair();
        let line = Bounds { origin: point(style.em(LINE), around), size: size(hair, high - around * 2.) };
        let radius = style.em(RADIUS);
        let month_wide = month::wide(self.week_numbers, &style);
        let column = Bounds { origin: point(style.em(LINE) + hair, px(0.)), size: size(month_wide - hair, high) };
        let column = at(column, whole, &style)
            .id("month")
            .role(Name::Grid)
            .aria_label(words::CALENDAR)
            .on_scroll(cx.listener(|calendar, event, window, cx| calendar.turn(event, window, cx)));
        let visible = size(whole.min(now.width), high);
        let edge = div().absolute().top_0().left_0().w(visible.width).h(high).rounded(radius).border(hair);
        let calendar = cx.entity();
        let cut = canvas(
            |_, _, _| {},
            move |_, (), window, cx| {
                let size = window.viewport_size();
                calendar.update(cx, |calendar, _| calendar.cut(size, visible, radius));
            },
        );
        let rtl = style.is_rtl();
        div()
            .id("calendar")
            .role(Name::Dialog)
            .aria_label(words::CALENDAR)
            .track_focus(&self.all)
            .on_key_down(cx.listener(move |calendar, event, window, cx| calendar.key(event, rtl, window, cx)))
            .relative()
            .size_full()
            .bg(style.shell.surface)
            .child(edge.border_color(style.shell.border))
            .children((nothing > 0.).then(|| self.nothing(nothing, high, &style)))
            .child(list)
            .children(clear)
            .child(at(line, whole, &style).bg(style.calendar().line))
            .child(column)
            .children(self.month(style.em(LINE), whole, &style, window, cx))
            .children(self.draw_below(whole, month_wide, high, &style, cx))
            .child(cut.absolute().size_0())
    }
}
