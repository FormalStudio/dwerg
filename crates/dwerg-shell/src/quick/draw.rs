//! Draws the quick settings, from where [`super::layout`] has put them.

mod headphones;
pub(super) use headphones::Art;
pub(crate) use headphones::Silhouette;

use std::f32::consts::PI;

use dwerg_ui::{
    gpui::{
        AnyElement, App, Bounds, ClickEvent, Context, Div, Entity, Hsla, InteractiveElement, IntoElement, MouseButton,
        MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Role as Name, ScrollDelta, ScrollEvent,
        SharedString, Stateful, StatefulInteractiveElement, Styled, Window, canvas, div, point, prelude::FluentBuilder,
        px, size,
    },
    quick::QuickPaint,
    style::{Style, Type, all_of},
};
use nd_adwaita::{Glyph, button::STROKE, glyph, icon::arc, morph, scroll::page_fade};
use nd_icons::Icon;

use super::{
    Key, Quick, Unfolded,
    layout::{AROUND, AWAY, Band, GAP, INSIDE, LEVEL, Layout, Level, ROUND, TILE, WIDE},
    menu::{Line, Mark, Menu, Row},
    tiles::{Tile, What, battery_icon},
};
use crate::{
    calendar::at,
    face,
    held::{follow, held},
    icon::AppIcon,
    words,
};

// Lengths of GNOME's at a font of 11 pt.
/// An icon in a tile and the text after it.
const ICON: (f32, f32) = (15., 16.);
const TEXT: f32 = 40.;
/// What opens a tile's menu, and what is free before that.
const ARROW: f32 = 36.;
const BEFORE_ARROW: f32 = 6.;
/// The lines of a tile's text.
const LINES: (f32, f32) = (19., 15.);
/// After the text of the battery.
const AFTER: f32 = 13.;
/// The bar of a slider: where it begins, up to where it goes, how thick it is and its handle.
const BAR: (f32, f32) = (40., 358.);
const THICK: f32 = 4.;
const KNOB: f32 = 16.;
/// The corners of a menu and of its rows, what is round these, and how high its title is.
const RADIUS: f32 = 24.;
const ROW_RADIUS: f32 = 12.;
pub(super) const HEADER: (f32, f32) = (54., 13.);
/// The circle with the menu's icon, that icon, and the title after it.
const CIRCLE: (f32, f32) = (42., 24.);
const TITLE: f32 = 54.;
/// In a row: its icon, the lock beside that and what comes after it.
const ROW_ICON: f32 = 12.;
const LOCK: (f32, f32, f32) = (29., 20., 8.);
const LABEL: (f32, f32) = (37., 42.);
/// Between a name and the mark after it.
const MARK: f32 = 7.;
/// Of an app without a window: its icon, its name after that, and what is beside the button that ends it.
const APP: (f32, f32, f32) = (32., 56., 6.);
/// The least of a menu that is worth a look: its title and two rows.
pub(super) const LEAST: f32 = HEADER.0 + HEADER.1 * 2. + 74.;

/// How high a menu with these lines is where there is so much room. One that goes on ends in the middle of a line, or it
/// would look like all of it.
pub(super) fn card_height(lines: &[Line], room: Pixels, style: &Style) -> Pixels {
    let around = style.em(HEADER.0) + style.em(HEADER.1) * 2.;
    let all: Pixels = lines.iter().map(|line| style.em(line.high())).sum();
    if around + all <= room {
        return around + all;
    }
    let mut top = around;
    let mut ends = around;
    for line in lines {
        let middle = top + style.em(line.high() / 2.);
        if middle > room {
            break;
        }
        ends = middle;
        top += style.em(line.high());
    }
    ends
}

/// What the parts are drawn with.
pub(super) struct Draw<'a, 'b> {
    pub quick: &'a Quick,
    pub style: &'a Style,
    pub paint: QuickPaint,
    pub time: Option<f64>,
    pub window: &'a Window,
    pub cx: &'a Context<'b, Quick>,
}

/// Something in the popup or in a menu: what holds it is so wide, and is there.
#[derive(Clone, Copy)]
struct Room {
    wide: Pixels,
    /// Where it begins in the popup, for the arrow keys.
    from: dwerg_ui::gpui::Point<Pixels>,
}

impl Draw<'_, '_> {
    fn em(&self, length: f32) -> Pixels {
        self.style.em(length)
    }

    fn place(&self, room: Room, place: Bounds<Pixels>) -> Div {
        at(place, room.wide, self.style)
    }

    /// A button there. Its colour is what `fill` makes of what the pointer does.
    #[allow(clippy::too_many_arguments, reason = "all of it is needed to draw one button")]
    fn button(
        &self,
        key: Key,
        order: usize,
        label: SharedString,
        room: Room,
        place: Bounds<Pixels>,
        radius: Pixels,
        fill: impl Fn(nd_adwaita::fade::Held) -> Hsla,
    ) -> Stateful<Div> {
        self.quick.places.borrow_mut().push((key, Bounds { origin: room.from + place.origin, size: place.size }));
        let to = fill(held(&self.quick.hands.fades, key, self.window));
        let fill = self.quick.hands.fill(key, to, self.style, self.window);
        let handle = self.quick.hands.focus(key, self.cx).tab_index(order as isize);
        let ring = self.window.last_input_was_keyboard() && handle.is_focused(self.window);
        let button = self
            .place(room, place)
            .id(SharedString::from(format!("{key:?}")))
            .role(Name::Button)
            .aria_label(label)
            .track_focus(&handle)
            .rounded(radius)
            .bg(fill)
            .cursor_default()
            .on_click(self.cx.listener(move |quick, event: &ClickEvent, window, cx| {
                quick.press(key, matches!(event, ClickEvent::Keyboard(_)), window, cx);
            }))
            .children(ring.then(|| self.style.shell.focus_ring(false, radius)));
        follow(button, key, |quick: &mut Quick| &mut quick.hands.fades, self.cx)
    }

    /// Where something so high begins to be in the middle of what is `outer` high.
    fn middle(&self, high: Pixels, outer: Pixels) -> Pixels {
        self.style.shell.look.grid.round((outer - high) / 2.)
    }

    fn glyph(&self, icon: Glyph, side: f32, ink: Hsla) -> AnyElement {
        glyph(icon, self.em(side), ink, STROKE)
    }

    /// Each button has its own stable ID, including the per-app volume buttons.
    fn changing(&self, icon: Glyph, side: f32, ink: Hsla) -> AnyElement {
        morph("symbol", icon, self.em(side), ink, STROKE, self.time)
    }

    /// An icon in the middle of a room that is so high.
    fn icon(&self, icon: Glyph, side: f32, left: f32, high: Pixels, wide: Pixels, ink: Hsla) -> Div {
        let side_ = self.em(side);
        let top = self.middle(side_, high);
        let place = Bounds { origin: point(self.em(left), top), size: size(side_, side_) };
        at(place, wide, self.style).child(self.changing(icon, side, ink))
    }

    /// Everything but the menus.
    pub fn rows(&self, layout: &Layout, tiles: &[Tile]) -> Vec<AnyElement> {
        let mut all = Vec::new();
        for (row, (band, top)) in layout.bands.iter().enumerate() {
            let order = row * 1000;
            match band {
                Band::Head => self.head(*top, order, &mut all),
                Band::Level(level) => {
                    let room = Room { wide: self.em(WIDE), from: point(px(0.), px(0.)) };
                    let from = point(self.em(AROUND), *top);
                    self.level(*level, room, from, self.em(INSIDE), order, &mut all);
                }
                Band::Away => all.push(self.away(*top, order).into_any_element()),
                Band::Tiles(two) => {
                    for (column, what) in two.iter().enumerate() {
                        let left = self.em(AROUND) + (self.em(TILE.0) + self.em(GAP)) * column as f32;
                        let tile = tiles.iter().find(|tile| tile.what == *what);
                        tile.into_iter()
                            .for_each(|tile| self.tile(tile, point(left, *top), order + column * 2, &mut all));
                    }
                }
            }
        }
        all
    }

    /// The battery, and the buttons at the other end.
    fn head(&self, top: Pixels, order: usize, all: &mut Vec<AnyElement>) {
        let room = Room { wide: self.em(WIDE), from: point(px(0.), px(0.)) };
        let side = self.em(ROUND);
        let ink = self.paint.ink(false);
        if let Some(battery) = self.quick.facts.machine.battery {
            let percent = words::percent(battery.charge);
            let long = self.style.text_width(&percent, Type::Title, self.window).ceil();
            let place =
                Bounds { origin: point(self.em(AROUND), top), size: size(self.em(TEXT) + long + self.em(AFTER), side) };
            let fill = |held| self.paint.tile(false, held);
            let pill = self
                .button(Key::Battery, order, words::battery(battery), room, place, side / 2., fill)
                .child(self.icon(battery_icon(battery), ICON.1, ICON.0, side, place.size.width, ink));
            let text = Bounds { origin: point(self.em(TEXT), px(0.)), size: size(long, side) };
            let text = self.style.text(at(text, place.size.width, self.style), Type::Title);
            all.push(pill.child(text.flex().items_center().text_color(ink).child(percent)).into_any_element());
        }
        let settings = (Key::Settings, words::SETTINGS, Glyph::symbolic(Icon::Settings, "emblem-system-symbolic"));
        let buttons = [
            (Key::Lock, words::LOCK, Glyph::symbolic(Icon::Lock, "system-lock-screen-symbolic")),
            (Key::Power, words::POWER_MENU, Glyph::symbolic(Icon::Circle, "system-shutdown-symbolic")),
        ];
        let shot = if self.quick.capture.read(self.cx).recording() {
            (Key::Screenshot, "Stop Recording", Glyph::of(Icon::Square))
        } else {
            (Key::Screenshot, "Take Screenshot", Glyph::symbolic(Icon::Image, "camera-photo-symbolic"))
        };
        let buttons =
            [shot].into_iter().chain(self.quick.has_settings.then_some(settings)).chain(buttons).collect::<Vec<_>>();
        let last = buttons.len() - 1;
        for (at, (key, label, icon)) in buttons.into_iter().enumerate() {
            let from_end = self.em(AROUND) + side + (side + self.em(GAP)) * (last - at) as f32;
            let place = Bounds { origin: point(self.em(WIDE) - from_end, top), size: size(side, side) };
            let fill = |held| self.paint.tile(false, held);
            let button = self.button(key, order + 1 + at, label.into(), room, place, side / 2., fill);
            let button = button.flex().items_center().justify_center().child(self.glyph(icon, ICON.1, ink));
            let is_open = self.quick.menu == Some(Menu::Power);
            all.push(button.when(key == Key::Power, |button| button.aria_expanded(is_open)).into_any_element());
        }
    }

    fn tile(&self, tile: &Tile, from: dwerg_ui::gpui::Point<Pixels>, order: usize, all: &mut Vec<AnyElement>) {
        let room = Room { wide: self.em(WIDE), from: point(px(0.), px(0.)) };
        let (wide, high) = (self.em(TILE.0), self.em(TILE.1));
        let hair = self.style.shell.look.grid.hair();
        let (radius, ink) = (high / 2., self.paint.ink(tile.is_on));
        let arrow = if tile.has_menu { self.em(ARROW) } else { px(0.) };
        let own = if tile.has_menu { wide - arrow - hair } else { wide };
        let place = Bounds { origin: from, size: size(own, high) };
        let says = tile.line.as_ref().map_or_else(|| tile.title.clone(), |line| words::with(&tile.title, line));
        let fill = |held| self.paint.tile(tile.is_on, held);
        let button = self.button(Key::Tile(tile.what), order, says, room, place, radius, fill);
        let rtl = self.style.is_rtl();
        // The two halves of one tile.
        let half = |button: Stateful<Div>, at_start: bool| match (tile.has_menu, at_start != rtl) {
            (false, _) => button,
            (true, true) => button.rounded_tr(px(0.)).rounded_br(px(0.)),
            (true, false) => button.rounded_tl(px(0.)).rounded_bl(px(0.)),
        };
        let free = if tile.has_menu { BEFORE_ARROW } else { ICON.0 };
        let long = own - self.em(TEXT) - self.em(free);
        let lines = self.em(LINES.0) + if tile.line.is_some() { self.em(LINES.1) } else { px(0.) };
        let top = self.middle(lines, high);
        let line = |top: Pixels, high: Pixels, step, text: &SharedString| {
            let place = Bounds { origin: point(self.em(TEXT), top), size: size(long, high) };
            let line = self.style.text(at(place, own, self.style), step).text_color(ink);
            let line = if rtl { line.text_right() } else { line };
            line.child(div().truncate().child(all_of(text)))
        };
        let title = line(top, self.em(LINES.0), Type::Title, &tile.title);
        let second = tile.line.as_ref().map(|text| line(top + self.em(LINES.0), self.em(LINES.1), Type::Caption, text));
        let button = half(button, true)
            .role(Name::Switch)
            .aria_selected(tile.is_on)
            .child(self.icon(tile.icon, ICON.1, ICON.0, high, own, ink))
            .child(title)
            .children(second);
        all.push(button.into_any_element());
        if !tile.has_menu {
            return;
        }
        let between = Bounds { origin: from + point(own, px(0.)), size: size(hair, high) };
        all.push(self.place(room, between).bg(self.paint.line(tile.is_on)).into_any_element());
        let place = Bounds { origin: from + point(own + hair, px(0.)), size: size(arrow, high) };
        let fill = |held| self.paint.arrow(tile.is_on, held);
        let label = words::menu_of(&tile.title);
        let button = self.button(Key::Arrow(tile.what), order + 1, label, room, place, radius, fill);
        let chevron = self.chevron();
        let button = half(button, false).flex().items_center().justify_center();
        let is_open = self.quick.menu == Some(Menu::Of(tile.what));
        all.push(button.aria_expanded(is_open).child(self.glyph(chevron, ICON.1, ink)).into_any_element());
    }

    /// How many apps run without a window, which opens their menu.
    fn away(&self, top: Pixels, order: usize) -> Stateful<Div> {
        let room = Room { wide: self.em(WIDE), from: point(px(0.), px(0.)) };
        let place = Bounds { origin: point(self.em(AROUND), top), size: size(self.em(INSIDE), self.em(AWAY)) };
        let (wide, high, ink) = (place.size.width, place.size.height, self.style.shell.text);
        let says = words::background_apps(self.quick.facts.away.len());
        let flat = |held| self.paint.flat(held);
        let button = self.button(Key::Away, order, says.clone(), room, place, high / 2., flat);
        let long = self.em(INSIDE - ICON.0 * 2. - ICON.1 - GAP);
        let text = Bounds { origin: point(self.em(ICON.0), px(0.)), size: size(long, high) };
        let text = self.style.text(at(text, wide, self.style), Type::Title).flex().items_center().text_color(ink);
        let text = if self.style.is_rtl() { text.justify_end() } else { text };
        let chevron = self.icon(self.chevron(), ICON.1, INSIDE - ICON.0 - ICON.1, high, wide, ink);
        let is_open = self.quick.menu == Some(Menu::Away);
        button.aria_expanded(is_open).child(text.child(div().truncate().child(all_of(&says)))).child(chevron)
    }

    /// What says that something opens a menu.
    fn chevron(&self) -> Glyph {
        match self.style.is_rtl() {
            false => Glyph::symbolic(Icon::ChevronRight, "go-next-symbolic"),
            true => Glyph::symbolic(Icon::ChevronLeft, "go-previous-symbolic"),
        }
    }

    /// A slider with the button that mutes, and one for its menu.
    fn level(
        &self,
        level: Level,
        room: Room,
        from: dwerg_ui::gpui::Point<Pixels>,
        wide: Pixels,
        order: usize,
        all: &mut Vec<AnyElement>,
    ) {
        let Some((share, icon, name)) = self.quick.level(level, self.style.is_rtl()) else { return };
        let side = self.em(LEVEL);
        let ink = self.style.shell.text;
        let flat = |held| self.paint.flat(held);
        let place = Bounds { origin: from, size: size(side, side) };
        if matches!(level, Level::Light | Level::Keys) {
            let spot = self.place(room, place).flex().items_center().justify_center();
            all.push(spot.child(self.glyph(icon, ICON.1, ink)).into_any_element());
        } else {
            let label = words::mute(&name);
            let button = self.button(Key::Mute(level), order, label, room, place, side / 2., flat);
            let button = button.flex().items_center().justify_center().child(self.changing(icon, ICON.1, ink));
            all.push(button.into_any_element());
        }
        let has_more = self.quick.facts.has_more(level);
        let end = if has_more { side + self.em(BAR.0 - LEVEL) } else { self.em(INSIDE - BAR.1) };
        let bar =
            Bounds { origin: from + point(self.em(BAR.0), px(0.)), size: size(wide - self.em(BAR.0) - end, side) };
        all.push(self.slider(level, share as f32, name, room, bar, order + 1).into_any_element());
        if has_more {
            let place = Bounds { origin: from + point(wide - side, px(0.)), size: size(side, side) };
            let label = words::menu_of(&self.quick.level(level, false).map(|(.., name)| name).unwrap_or_default());
            let button = self.button(Key::More(level), order + 2, label, room, place, side / 2., flat);
            let chevron = self.chevron();
            let is_open = self.quick.menu == Some(if level == Level::In { Menu::In } else { Menu::Out });
            let button = button.flex().items_center().justify_center().aria_expanded(is_open);
            all.push(button.child(self.glyph(chevron, ICON.1, ink)).into_any_element());
        }
    }

    fn slider(
        &self,
        level: Level,
        share: f32,
        name: SharedString,
        room: Room,
        bar: Bounds<Pixels>,
        order: usize,
    ) -> Stateful<Div> {
        let key = Key::Level(level);
        self.quick.places.borrow_mut().push((key, Bounds { origin: room.from + bar.origin, size: bar.size }));
        let (wide, high) = (bar.size.width, bar.size.height);
        let (knob, thick) = (self.em(KNOB), self.em(THICK));
        let rtl = self.style.is_rtl();
        let grid = self.style.shell.look.grid;
        let end = grid.round(knob / 2. + (wide - knob) * share);
        let line = |from: Pixels, to: Pixels, colour: Hsla| {
            let place = Bounds { origin: point(from, self.middle(thick, high)), size: size(to - from, thick) };
            at(place, wide, self.style).rounded(thick / 2.).bg(colour)
        };
        // What is louder than full is told apart, as it is over the other windows.
        let most = self.quick.most(level) as f32;
        let full = if most > 1. { grid.round(knob / 2. + (wide - knob) / most) } else { wide };
        let over = full + self.em(crate::osd::GAP);
        let (track, fill) = (self.style.shell.track, self.paint.tile(true, Default::default()));
        let loud = (most > 1.).then(|| line(over, wide, track));
        let louder = (end > over).then(|| line(over, end, crate::osd::loud(self.style)));
        let handle = Bounds { origin: point(end - knob / 2., self.middle(knob, high)), size: size(knob, knob) };
        let handle = at(handle, wide, self.style).rounded(knob / 2.).bg(self.style.shell.knob);
        let share_at = move |room: Bounds<Pixels>, x: Pixels| {
            let from = if rtl { room.right() - x } else { x - room.left() };
            f64::from(((from - knob / 2.) / (room.size.width - knob)).clamp(0., 1.))
        };
        let quick = self.cx.entity();
        let pointer = canvas(
            |bounds, _, _| bounds,
            move |bounds, _, window, _| {
                let pressed = quick.clone();
                window.on_mouse_event(move |event: &MouseDownEvent, phase, _, cx| {
                    if phase.bubble() && event.button == MouseButton::Left && bounds.contains(&event.position) {
                        pressed.update(cx, |quick, cx| {
                            quick.drag_to(level, share_at(bounds, event.position.x), cx);
                        });
                    }
                });
                // These are there before it is held: a quick press has gone before anything is drawn again.
                let is_held =
                    move |quick: &Entity<Quick>, cx: &App| quick.read(cx).drag.is_some_and(|it| it.0 == level);
                let moved = quick.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if !phase.capture() || !is_held(&moved, cx) {
                        return;
                    }
                    // The button can have gone up over somebody else's window.
                    moved.update(cx, |quick, cx| match event.pressed_button {
                        Some(MouseButton::Left) => quick.drag_to(level, share_at(bounds, event.position.x), cx),
                        _ => quick.drop_slider(cx),
                    });
                });
                window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                    if phase.capture() && is_held(&quick, cx) {
                        quick.update(cx, |quick, cx| quick.drop_slider(cx));
                    }
                });
            },
        );
        let handle_ = self.quick.hands.focus(key, self.cx).tab_index(order as isize);
        let ring = self.window.last_input_was_keyboard() && handle_.is_focused(self.window);
        self.place(room, bar)
            .id(SharedString::from(format!("{key:?}")))
            .role(Name::Slider)
            .aria_label(name)
            .aria_numeric_value(f64::from(share * 100.).round())
            .aria_min_numeric_value(0.)
            .aria_max_numeric_value(100.)
            .track_focus(&handle_)
            .rounded(high / 2.)
            .child(line(px(0.), full, track))
            .children(loud)
            .child(line(px(0.), end.min(full), fill))
            .children(louder)
            .child(handle)
            .child(pointer.absolute().inset_0().size_full())
            .children(ring.then(|| self.style.shell.focus_ring(false, high / 2.)))
            .on_scroll(self.cx.listener(move |quick, event: &ScrollEvent, _, cx| {
                let lines = match event.delta {
                    ScrollDelta::Lines(lines) => lines.y,
                    ScrollDelta::Pixels(pixels) => pixels.y.as_f32() / 40.,
                };
                quick.change(level, dwerg_services::audio::Wish::Step(f64::from(lines) * super::STEP), cx);
                cx.stop_propagation();
            }))
    }

    /// A menu, of which `place` is what is seen.
    pub fn card(&self, menu: Menu, row: usize, place: Bounds<Pixels>, of: &Unfolded, looks: bool) -> AnyElement {
        let whole = Room { wide: self.em(WIDE), from: point(px(0.), px(0.)) };
        let wide = place.size.width;
        let [around, header] = [HEADER.1, HEADER.0].map(|length| self.em(length));
        // It is there before what is on it.
        let seen = ((of.share - 0.5) * 2.).clamp(0., 1.);
        let view = (of.high - header - around * 2.).max(px(0.));
        let long: Pixels = of.lines.iter().map(|line| self.em(line.high())).sum();
        let scroll = self.quick.scroll(menu);
        let past = -scroll.offset().y;
        let from = place.origin + point(around, around + header);
        let body = Room { wide: wide - around * 2., from: from - point(px(0.), past) };
        let (mut top, mut rows) = (px(0.), Vec::new());
        let before = self.quick.places.borrow().len();
        for (at, line) in of.lines.iter().enumerate() {
            let place = Bounds { origin: point(px(0.), top), size: size(body.wide, self.em(line.high())) };
            self.line(line, body, place, row * 1000 + 100 + at * 5, &mut rows);
            top += place.size.height;
        }
        // One that closes takes no keys any more.
        if self.quick.menu != Some(menu) {
            self.quick.places.borrow_mut().truncate(before);
        }
        let shade = |hidden, top| page_fade(self.paint.card, px(0.), view, hidden, top);
        let list = div()
            .id("menu")
            .role(Name::Group)
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .on_scroll(self.cx.listener(|_, _, _, cx| cx.notify()))
            .child(div().relative().w(body.wide).h(long).children(rows));
        let list_at = Bounds { origin: point(around, around + header), size: size(body.wide, view) };
        let list = at(list_at, wide, self.style)
            .child(list)
            .children(shade(past.max(px(0.)), true))
            .children(shade((long - view - past).max(px(0.)), false));
        let inner = div().absolute().top_0().left_0().w(wide).h(of.high).opacity(seen);
        self.place(whole, place)
            .id(menu.title())
            .role(Name::Menu)
            .aria_label(menu.title())
            .overflow_hidden()
            .rounded(self.em(RADIUS).min(place.size.height / 2.))
            .bg(self.paint.card)
            // What is under it takes no press.
            .occlude()
            .child(inner.child(self.header(menu, wide, looks)).child(list))
            .into_any_element()
    }

    /// The title of a menu with its icon in a circle, and a sign that it looks for more.
    fn header(&self, menu: Menu, wide: Pixels, looks: bool) -> Div {
        let tiles = self.quick.tiles(self.cx);
        let tile = |what: What| tiles.iter().find(|tile| tile.what == what);
        let (icon, is_on) = match menu {
            Menu::Power => (Glyph::symbolic(Icon::Circle, "system-shutdown-symbolic"), false),
            Menu::Out => (Glyph::symbolic(Icon::Volume2, "audio-speakers-symbolic"), false),
            Menu::In => (Glyph::symbolic(Icon::MicVocal, "audio-input-microphone-symbolic"), false),
            Menu::Away => (Glyph::of(Icon::AppWindow), false),
            Menu::Of(what) => tile(what).map_or((Glyph::of(Icon::Circle), false), |tile| (tile.icon, tile.is_on)),
        };
        let (circle, side) = CIRCLE;
        let around = self.em(HEADER.1);
        let round = Bounds { origin: point(around, around), size: size(self.em(circle), self.em(circle)) };
        let fill = if is_on { self.paint.tile(true, Default::default()) } else { self.paint.circle };
        let round = at(round, wide, self.style).rounded(self.em(circle / 2.)).bg(fill);
        let ink = self.paint.ink(is_on);
        let round = round.flex().items_center().justify_center();
        let user = self.quick.user.as_ref().filter(|_| menu == Menu::Power);
        let round = match user {
            Some((picture, _)) => round.child(face::draw(Some(picture.clone()), self.em(circle), ink)),
            None => round.child(self.changing(icon, side, ink)),
        };
        let name = user.map_or_else(|| menu.title().into(), |(_, name)| name.clone());
        let place = Bounds {
            origin: point(around + self.em(TITLE), around),
            size: size(wide - around * 2. - self.em(TITLE), self.em(circle)),
        };
        let title = self.style.at_start(self.style.row()).size_full().gap(self.em(GAP));
        let title = title.text_color(self.style.shell.text).child(div().min_w_0().truncate().child(all_of(&name)));
        let title = title.children(looks.then(|| self.spinner(16.)));
        let title = self.style.text(at(place, wide, self.style), Type::Heading).child(title);
        div().absolute().inset_0().child(round).child(title)
    }

    /// Goes round while something is on its way.
    fn spinner(&self, side: f32) -> Div {
        let side = self.em(side);
        let ink = self.style.shell.text;
        let turn = self.time.map_or(0., |now| now.fract() as f32);
        if self.time.is_some() {
            self.window.request_animation_frame();
        }
        let stroke = self.style.shell.look.grid.snap(px(2.));
        let circle = div().absolute().inset_0().rounded_full().border(stroke).border_color(ink.opacity(0.15));
        let part = arc(side, turn * 2. * PI, 0.5 * PI, ink, stroke);
        div().relative().flex_none().size(side).child(circle).child(div().absolute().inset_0().child(part))
    }

    fn line(&self, line: &Line, room: Room, place: Bounds<Pixels>, order: usize, all: &mut Vec<AnyElement>) {
        let ink = self.style.shell.text;
        let inset = self.em(ROW_ICON);
        match line {
            Line::Headphones(row, set) => all.push(self.headset_row(row, set, room, place, order)),
            Line::Noise(set) => {
                let track =
                    Bounds { origin: place.origin + point(px(0.), self.em(6.)), size: size(room.wide, self.em(40.)) };
                self.noise(set, room, track, order, true, all);
            }
            Line::Row(row) => all.push(self.row(row, room, place, order).into_any_element()),
            Line::Rule => {
                let hair = self.style.shell.look.grid.hair();
                let rule = Bounds {
                    origin: place.origin + point(inset, self.em((line.high() - 1.) / 2.)),
                    size: size(place.size.width - inset * 2., hair),
                };
                all.push(self.place(room, rule).bg(self.paint.rule).into_any_element());
            }
            Line::Words(words) => {
                let text = Bounds { origin: place.origin + point(inset, px(0.)), ..place };
                let text = Bounds { size: size(place.size.width - inset * 2., place.size.height), ..text };
                let text = self.style.text(self.place(room, text), Type::Body).flex().items_center();
                let text = if self.style.is_rtl() { text.justify_end() } else { text };
                let text = text.text_color(self.style.shell.text_second);
                all.push(text.child(div().truncate().child(all_of(words))).into_any_element());
            }
            Line::App(app) => {
                let level = Level::App(app.id);
                let from = place.origin + point(self.em(6.), self.em(LINES.0));
                let name = Bounds {
                    origin: place.origin + point(self.em(6. + BAR.0 + KNOB / 2.), self.em(5.)),
                    size: size(place.size.width - self.em(BAR.0 + KNOB), self.em(LINES.1)),
                };
                let name = self.style.text(self.place(room, name), Type::Caption).text_color(ink);
                let name = if self.style.is_rtl() { name.text_right() } else { name };
                all.push(name.child(div().truncate().child(all_of(&app.name))).into_any_element());
                self.level(level, room, from, place.size.width - self.em(12.), order, all);
                let side = self.em(ICON.1);
                let icon = self.quick.apps.read(self.cx).icon_of_stream(app);
                let mark = Bounds {
                    origin: place.origin + point(self.em(12.), self.em(5.) - self.em(0.5)),
                    size: size(side, side),
                };
                let icon = AppIcon::new(&icon, side, self.window, self.cx).ink(ink).by_anyone().draw();
                all.push(self.place(room, mark).child(icon).into_any_element());
            }
            Line::Level(level) => {
                let from = place.origin + point(self.em(6.), self.em((line.high() - LEVEL) / 2.));
                self.level(*level, room, from, place.size.width - self.em(12.), order, all);
            }
            Line::Password => all.push(self.password(room, place, order).into_any_element()),
            Line::Away { icon, opens, quits } => self.app(icon, opens, quits, room, place, order, all),
        }
    }

    /// An app without a window: its name with what it says under it, and the button that ends it.
    #[allow(clippy::too_many_arguments, reason = "all of it is needed to draw one app")]
    fn app(
        &self,
        icon: &SharedString,
        opens: &Row,
        quits: &Row,
        room: Room,
        place: Bounds<Pixels>,
        order: usize,
        all: &mut Vec<AnyElement>,
    ) {
        let ink = self.style.shell.text;
        let (side, from, beside) = (self.em(APP.0), self.em(APP.1), self.em(APP.2));
        let (round, high) = (self.em(LEVEL), place.size.height);
        let wide = place.size.width - round - beside * 2.;
        let label = opens.detail.as_ref().map_or_else(|| opens.label.clone(), |says| words::with(&opens.label, says));
        let own = Bounds { size: size(wide, high), ..place };
        let fill = |held| self.paint.row(held);
        let button = self.button(Key::Row(opens.does.number()), order, label, room, own, self.em(ROW_RADIUS), fill);
        let mark = Bounds { origin: point(self.em(ROW_ICON), self.middle(side, high)), size: size(side, side) };
        let icon = AppIcon::new(icon, side, self.window, self.cx).ink(ink).by_anyone().draw();
        let lines = self.em(LINES.0) + if opens.detail.is_some() { self.em(LINES.1) } else { px(0.) };
        let top = self.middle(lines, high);
        let line = |top: Pixels, high: Pixels, step, colour, text: &SharedString| {
            let place = Bounds { origin: point(from, top), size: size(wide - from - beside, high) };
            let line = self.style.text(at(place, wide, self.style), step).text_color(colour);
            let line = if self.style.is_rtl() { line.text_right() } else { line };
            line.child(div().truncate().child(all_of(text)))
        };
        let says = opens.detail.as_ref().map(|says| {
            line(top + self.em(LINES.0), self.em(LINES.1), Type::Caption, self.style.shell.text_second, says)
        });
        let button = button
            .child(at(mark, wide, self.style).child(icon))
            .child(line(top, self.em(LINES.0), Type::Title, ink, &opens.label))
            .children(says);
        all.push(button.into_any_element());
        let end = place.origin + point(wide + beside, self.middle(round, high));
        let end = Bounds { origin: end, size: size(round, round) };
        let flat = |held| self.paint.flat(held);
        let key = Key::Row(quits.does.number());
        let button = self.button(key, order + 1, quits.label.clone(), room, end, round / 2., flat);
        let button = button.flex().items_center().justify_center();
        all.push(match quits.mark {
            Mark::Busy => button.child(self.spinner(ICON.1)).into_any_element(),
            _ => button
                .child(self.glyph(Glyph::symbolic(Icon::X, "window-close-symbolic"), ICON.1, ink))
                .into_any_element(),
        });
    }

    fn row(&self, row: &Row, room: Room, place: Bounds<Pixels>, order: usize) -> Stateful<Div> {
        let (wide, high) = (place.size.width, place.size.height);
        let ink = self.style.shell.text;
        let fill = |held| self.paint.row(held);
        let label = match &row.detail {
            Some(detail) => words::with(&row.label, detail),
            None => row.label.clone(),
        };
        let button = self.button(Key::Row(row.does.number()), order, label, room, place, self.em(ROW_RADIUS), fill);
        let icon = row.icon.map(|icon| self.icon(icon, ICON.1, ROW_ICON, high, wide, ink));
        let (left, top, side) = LOCK;
        let lock = Bounds { origin: point(self.em(left), self.em(top)), size: size(self.em(side), self.em(side)) };
        let lock = row.is_locked.then(|| {
            let lock_icon = Glyph::symbolic(Icon::Lock, "network-wireless-encrypted-symbolic");
            at(lock, wide, self.style).child(self.glyph(lock_icon, side, ink))
        });
        let from = match (row.icon, row.is_locked) {
            (None, _) => ROW_ICON,
            (Some(_), false) => LABEL.0,
            (Some(_), true) => LABEL.1,
        };
        let text =
            Bounds { origin: point(self.em(from), px(0.)), size: size(wide - self.em(from) - self.em(ROW_ICON), high) };
        let line = self.style.at_start(self.style.row()).size_full().gap(self.em(MARK)).text_color(ink);
        let mark = match row.mark {
            Mark::None => None,
            Mark::Chosen => {
                let check = Glyph::symbolic(Icon::Check, "object-select-symbolic");
                Some(div().flex_none().child(self.glyph(check, ICON.1, ink)))
            }
            Mark::Busy => Some(self.spinner(ICON.1)),
        };
        let detail = row.detail.clone().map(|detail| {
            let detail = div().flex_none().child(detail).text_color(self.style.shell.text_second);
            let detail = self.style.text(detail, Type::Caption);
            if self.style.is_rtl() { detail.mr_auto() } else { detail.ml_auto() }
        });
        let line = line.child(div().min_w_0().truncate().child(all_of(&row.label))).children(mark).children(detail);
        let text = self.style.text(at(text, wide, self.style), Type::Body).child(line);
        button.aria_selected(row.mark == Mark::Chosen).children(icon).children(lock).child(text)
    }

    /// Where the password of a network is written, of which nobody sees more than how long it is.
    fn password(&self, room: Room, place: Bounds<Pixels>, order: usize) -> Stateful<Div> {
        let ink = self.style.shell.text;
        let inset = self.em(ROW_ICON);
        let high = self.em(37.);
        let place =
            Bounds { origin: place.origin + point(inset, px(0.)), size: size(place.size.width - inset * 2., high) };
        self.quick.places.borrow_mut().push((Key::Password, Bounds { origin: room.from + place.origin, ..place }));
        let handle = self.quick.hands.focus(Key::Password, self.cx).tab_index(order as isize);
        let focused = handle.is_focused(self.window);
        let count = self.quick.password.text().chars().count();
        let line = self.style.text(div(), Type::Body).flex().min_w_0().overflow_hidden().whitespace_nowrap();
        // The end is what somebody who writes looks at.
        let line = match count {
            0 => line.flex_1().text_color(self.style.shell.text_second).child(words::PASSWORD),
            _ => line.flex_initial().justify_end().child(div().flex_none().child("\u{25cf}".repeat(count))),
        };
        let caret = div().flex_none().w(px(1.)).h(self.em(19.)).bg(ink);
        let radius = self.em(ROW_RADIUS);
        self.place(room, place)
            .id("password")
            .role(Name::PasswordInput)
            .aria_label(words::PASSWORD)
            .track_focus(&handle)
            .rounded(radius)
            .bg(self.paint.circle)
            .flex()
            .items_center()
            .when(self.style.is_rtl(), |entry| entry.flex_row_reverse())
            .px(self.em(ROW_ICON))
            .text_color(ink)
            .on_mouse_down(
                MouseButton::Left,
                self.cx.listener(|quick, _, window, cx| window.focus(&quick.hands.focus(Key::Password, cx), cx)),
            )
            .child(line)
            .when(focused && count > 0, |entry| entry.child(caret))
            .children(focused.then(|| self.style.shell.focus_ring(false, radius)))
    }
}
