//! A menu that hangs from a surface: rows in sections, for the pointer and for the keyboard.

use std::rc::Rc;

use dwerg_ui::{
    gpui::{
        AnyWindowHandle, App, AppContext, Bounds, Context, Div, Entity, FocusHandle, InteractiveElement, IntoElement,
        KeyDownEvent, MouseMoveEvent, ParentElement, Pixels, Point, Render, Role as Name, ScrollHandle, SharedString,
        Size, StatefulInteractiveElement, Styled, Window, WindowHandle, WindowKind, WindowOptions, div,
        linear_color_stop, linear_gradient, point,
        popup::{PopupAnchor, PopupConstraintAdjustment, PopupGravity, PopupOptions},
        prelude::FluentBuilder,
        px, size,
    },
    style::{Style, Type},
};
use nd_adwaita::{
    Glyph, Pointer, glyph,
    menu::{self, COLUMN, Mark},
    scroll::PAGE_FADE,
    selection::track_at,
    shell::MENU_RADIUS,
};
use nd_icons::Icon;

use crate::{
    look::Look,
    picture::{self, Picture},
    surface,
};

/// Does what a row is for.
pub type Run = Rc<dyn Fn(&mut App)>;

/// One thing that a menu offers.
#[derive(Clone)]
pub struct Row {
    /// What it says.
    pub label: SharedString,
    /// Whether it can be chosen now.
    pub enabled: bool,
    /// Whether it is on, for one that is turned on and off.
    pub on: Option<bool>,
    /// What it is.
    pub kind: Kind,
    /// Before its text.
    pub picture: Option<Entity<Picture>>,
    /// How many menus of this one it is in.
    pub depth: u8,
    /// Opens a menu of its own in place of this one, for the other button of the pointer and for the menu key.
    pub menu: Option<Run>,
    /// Does it.
    pub run: Run,
}

/// What a row is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// It does something, or turns it on and off.
    Item,
    /// One of several, of which one is on.
    OneOf,
    /// Turned on and off, with the menu staying there.
    Switch,
    /// The title of those below it.
    Heading,
    /// A menu in this one, which is on while its rows are below it.
    Menu,
}

impl Row {
    /// One that can be chosen.
    pub fn new(label: impl Into<SharedString>, run: impl Fn(&mut App) + 'static) -> Self {
        let (label, run) = (label.into(), Rc::new(run));
        Self { label, enabled: true, on: None, kind: Kind::Item, picture: None, depth: 0, menu: None, run }
    }

    /// One of several, and whether it is the one.
    pub fn one_of(label: impl Into<SharedString>, on: bool, run: impl Fn(&mut App) + 'static) -> Self {
        Self { on: Some(on), kind: Kind::OneOf, ..Self::new(label, run) }
    }

    /// One that is turned on and off, and whether it is on.
    pub fn switch(label: impl Into<SharedString>, on: bool, run: impl Fn(&mut App) + 'static) -> Self {
        Self { on: Some(on), kind: Kind::Switch, ..Self::new(label, run) }
    }

    /// A title.
    pub fn heading(label: impl Into<SharedString>) -> Self {
        Self { enabled: false, kind: Kind::Heading, ..Self::new(label, |_| {}) }
    }
}

/// Where a menu opens.
pub struct Place {
    /// The window it hangs from.
    pub parent: AnyWindowHandle,
    /// What it is for, in that window. The menu is over it.
    pub over: Bounds<Pixels>,
    pub room: Room,
}

/// Between a menu and what it is for.
const GAP: Pixels = px(8.);
/// Round the menu, for its shadow.
const SHADOW: Pixels = px(8.);
/// Between the menu's edge and its rows.
const PADDING: Pixels = px(6.);
/// Beside the text of a row, and above and below it.
const ROW: Size<Pixels> = Size { width: px(12.), height: px(9.) };
/// How large a picture is, and an arrow at the end of a row, and what is between them and the text.
const PICTURE: f32 = 16.;
const BESIDE: f32 = 8.;
/// How much further in the rows of a menu in a menu are.
const DEPTH: f32 = 12.;
const WIDEST: f32 = 400.;
const NARROWEST: f32 = 220.;
/// How strong a row is that can not be chosen.
const FAINT: f32 = 0.5;

/// The most height that a menu can have in a style. A longer one scrolls.
pub type Room = Box<dyn Fn(&Style) -> Pixels>;

/// How a menu goes away.
pub type Close = Rc<dyn Fn(&mut Window, &mut App)>;

/// What is in a menu, and how large that makes it.
pub struct Sheet {
    /// The rows, with nothing for each line between two sections.
    lines: Vec<Option<Row>>,
    room: Room,
    of: fn(&Look) -> &Style,
    size: Size<Pixels>,
    style: Style,
}

impl Sheet {
    /// In one of the shell's styles, measured with the letters of a window, and no higher than there is room for.
    pub fn new(sections: Vec<Vec<Row>>, of: fn(&Look) -> &Style, room: Room, window: &Window, cx: &App) -> Self {
        let style = of(Look::of(cx)).on(window);
        let mut lines = Vec::new();
        for section in sections.into_iter().filter(|section| !section.is_empty()) {
            lines.extend((!lines.is_empty()).then_some(None));
            lines.extend(section.into_iter().map(Some));
        }
        let size = measure(&lines, room(&style), &style, window);
        Self { lines, room, of, size, style }
    }

    /// How large the menu is.
    pub fn size(&self) -> Size<Pixels> {
        self.size
    }
}

/// Whether there is a row that is turned on and off, so that all leave room for a mark.
fn has_marks(lines: &[Option<Row>]) -> bool {
    lines.iter().flatten().any(|row| !matches!(row.kind, Kind::Menu | Kind::Switch) && row.on.is_some())
}

/// Whether there is a row with a picture, so that all leave room for one.
fn has_pictures(lines: &[Option<Row>]) -> bool {
    lines.iter().flatten().any(|row| row.picture.is_some())
}

/// An open menu. It closes after a row was chosen, at Escape and at a press outside of it.
pub struct Menu {
    /// The rows, with nothing for each line between two sections.
    lines: Vec<Option<Row>>,
    name: SharedString,
    room: Room,
    of: fn(&Look) -> &Style,
    style: Style,
    size: Size<Pixels>,
    /// What is round it in a window of its own, for a shadow. None in the window of something else.
    margin: Option<Pixels>,
    close: Close,
    focus: Vec<FocusHandle>,
    /// The menu's own, while no row has it.
    all: FocusHandle,
    /// The line of the row in use.
    at: Option<usize>,
    /// Whether the fill is at that row at once.
    jumps: bool,
    /// Where the pointer was when the menu came up under it. Only one that moves takes over from the keyboard.
    rest: Option<Point<Pixels>>,
    by_key: bool,
    scroll: ScrollHandle,
}

/// Opens a menu in one of the shell's styles. After a key its first row is the one in use, after a press none.
pub fn open(
    place: Place,
    name: SharedString,
    sections: Vec<Vec<Row>>,
    of: fn(&Look) -> &Style,
    by_key: bool,
    window: &Window,
    cx: &mut App,
) -> anyhow::Result<WindowHandle<Menu>> {
    let sheet = Sheet::new(sections, of, place.room, window, cx);
    let kind = WindowKind::AnchoredPopup(PopupOptions {
        parent: place.parent,
        anchor_rect: place.over,
        anchor: PopupAnchor::Top,
        gravity: PopupGravity::Top,
        constraint_adjustment: PopupConstraintAdjustment::SLIDE_X | PopupConstraintAdjustment::SLIDE_Y,
        offset: point(px(0.), SHADOW - GAP),
        grab: true,
    });
    let options =
        WindowOptions { focus: true, ..surface::window(kind, surface::viewport(with_margin(sheet.size, SHADOW))) };
    cx.open_window(options, |window, cx| {
        let close: Close = Rc::new(|window, _| window.remove_window());
        cx.new(|cx| Menu::new(sheet, name, Some(SHADOW), close, by_key, window, cx))
    })
}

fn can_be_chosen(line: &Option<Row>) -> bool {
    line.as_ref().is_some_and(|row| row.enabled)
}

/// The size of a menu with these lines.
fn measure(lines: &[Option<Row>], room: Pixels, style: &Style, window: &Window) -> Size<Pixels> {
    let picture = style.em(PICTURE + BESIDE);
    let wide = |row: &Row| {
        let end = match row.kind {
            Kind::Menu => picture,
            Kind::Switch => style.shell.look.switch_width + style.em(DEPTH),
            _ => px(0.),
        };
        style.text_width(&row.label, Type::Body, window) + style.em(DEPTH) * f32::from(row.depth) + end
    };
    let widest = lines.iter().flatten().map(wide).fold(px(0.), Pixels::max);
    let widest = widest + if has_pictures(lines) { picture } else { px(0.) };
    let mark = if has_marks(lines) { COLUMN } else { px(0.) };
    let beside = (ROW.width + PADDING + style.shell.look.grid.hair()) * 2. + mark;
    let width = (widest.ceil() + beside).clamp(style.em(NARROWEST), style.em(WIDEST));
    let height = height(&heights(lines, style), room - around(style)) + around(style);
    size(width.ceil(), height.ceil())
}

fn with_margin(menu: Size<Pixels>, margin: Pixels) -> Size<Pixels> {
    menu + size(margin * 2., margin * 2.)
}

/// Where each line ends, from the top of the first.
fn heights(lines: &[Option<Row>], style: &Style) -> Vec<Pixels> {
    let look = &style.shell.look;
    let ends = lines.iter().scan(px(0.), |end, one| {
        let high = match one.as_ref().map(|row| &row.kind) {
            Some(Kind::Switch) => look.line_height.max(look.switch_height),
            Some(_) => look.line_height,
            None => look.grid.hair(),
        };
        *end += high + ROW.height * 2.;
        Some(*end)
    });
    ends.collect()
}

/// How much of the lines to show. One that is cut off is so in its middle, to be seen to go on.
fn height(ends: &[Pixels], room: Pixels) -> Pixels {
    let all = ends.last().copied().unwrap_or_default();
    let middles = ends.iter().scan(px(0.), |start, end| Some((std::mem::replace(start, *end) + *end) / 2.));
    if all <= room { all } else { middles.take_while(|middle| *middle <= room).last().unwrap_or(room) }
}

/// What is above and below the lines together.
fn around(style: &Style) -> Pixels {
    (PADDING + style.shell.look.grid.hair()) * 2.
}

impl Menu {
    /// With this much free round it in its window, or in the window of something else. When it is opened as if by a key its
    /// first row is the one in use, else none is. The menu of a window always is, as that of GNOME.
    pub fn new(
        sheet: Sheet,
        name: SharedString,
        margin: Option<Pixels>,
        close: Close,
        by_key: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let Sheet { lines, room, of, size, style } = sheet;
        let first = lines.iter().position(can_be_chosen).filter(|_| by_key);
        cx.observe_global_in::<Look>(window, Self::follow).detach();
        let mut menu = Self {
            focus: lines.iter().map(|_| cx.focus_handle()).collect(),
            all: cx.focus_handle(),
            lines,
            name,
            room,
            of,
            style,
            size,
            margin,
            close,
            at: None,
            jumps: true,
            rest: None,
            by_key,
            scroll: ScrollHandle::new(),
        };
        menu.go(first, window, cx);
        menu
    }

    /// Offers other things while it is open. The row in use stays that, also when it says something else now.
    pub fn set(&mut self, sheet: Sheet, window: &mut Window, cx: &mut Context<Self>) {
        let label = self.at.and_then(|at| Some(self.lines[at].as_ref()?.label.clone()));
        let same =
            |line: &Option<Row>| line.as_ref().is_some_and(|row| row.enabled && Some(&row.label) == label.as_ref());
        let there = self.at.filter(|at| sheet.lines.get(*at).is_some_and(can_be_chosen));
        let stays = there.filter(|at| same(&sheet.lines[*at]));
        let at = stays.or_else(|| sheet.lines.iter().position(same)).or(there);
        let before = self.size;
        Sheet { lines: self.lines, room: self.room, of: self.of, size: self.size, style: self.style } = sheet;
        self.focus = self.lines.iter().map(|_| cx.focus_handle()).collect();
        self.go(at, window, cx);
        self.resize(before, window, cx);
    }

    /// Becomes one of the shell's new look.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let before = self.size;
        self.style = (self.of)(Look::of(cx)).on(window);
        self.size = measure(&self.lines, (self.room)(&self.style), &self.style, window);
        self.resize(before, window, cx);
    }

    pub fn size(&self) -> Size<Pixels> {
        self.size
    }

    fn resize(&mut self, before: Size<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        self.jumps = true;
        if let Some(margin) = self.margin {
            // An anchored menu uses an XDG positioner instead of a shell role.
            let room = |size| surface::viewport(with_margin(size, margin));
            if room(before) != room(self.size) {
                window.resize(room(self.size));
            }
        }
        self.reveal();
        cx.notify();
    }

    fn go(&mut self, at: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        self.at = at;
        window.focus(at.map_or(&self.all, |at| &self.focus[at]), cx);
        cx.notify();
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.lines.len();
        let back = match event.keystroke.key.as_str() {
            "escape" => return self.close.clone()(window, cx),
            "left" | "right" => return self.fold((event.keystroke.key == "right") != self.style.is_rtl(), window, cx),
            "menu" => return self.open_menu(window, cx),
            "f10" if event.keystroke.modifiers.shift => return self.open_menu(window, cx),
            "down" | "home" => false,
            "up" | "end" => true,
            "tab" => event.keystroke.modifiers.shift,
            _ => return,
        };
        // The line before the first of the ones to look at.
        let from = match (event.keystroke.key.as_str(), self.at) {
            ("home", _) | (_, None) if !back => count - 1,
            ("end", _) | (_, None) => 0,
            (_, Some(at)) => at,
        };
        let mut next = (1..=count).map(|by| if back { from + count - by } else { from + by } % count);
        let to = next.find(|line| can_be_chosen(&self.lines[*line]));
        self.jumps = event.is_held;
        self.go(to, window, cx);
        self.reveal();
        cx.stop_propagation();
    }

    /// Shows the rows of the menu in this one that is in use, or takes them away, also from one of them.
    fn fold(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        let row = |at: usize| self.lines[at].as_ref();
        let Some(at) = self.at else { return };
        let Some(depth) = row(at).map(|row| row.depth) else { return };
        let of = (0..at).rfind(|above| row(*above).is_some_and(|row| row.kind == Kind::Menu && row.depth + 1 == depth));
        let is = |at: &usize| row(*at).is_some_and(|row| row.kind == Kind::Menu && row.on == Some(!open));
        let to = Some(at).filter(is).or_else(|| of.filter(|_| !open));
        let Some((to, run)) = to.and_then(|to| Some((to, row(to)?.run.clone()))) else { return };
        cx.stop_propagation();
        self.go(Some(to), window, cx);
        run(cx);
    }

    /// Has the row in use open its own menu.
    fn open_menu(&self, window: &mut Window, cx: &mut Context<Self>) {
        let menu = self.at.and_then(|at| self.lines[at].as_ref()?.menu.clone());
        if let Some(menu) = menu {
            cx.stop_propagation();
            self.close.clone()(window, cx);
            menu(cx);
        }
    }

    /// Scrolls to the row in use.
    fn reveal(&self) {
        let Some(at) = self.at else { return };
        let ends = heights(&self.lines, &self.style);
        let start = at.checked_sub(1).map_or(px(0.), |before| ends[before]);
        let seen = self.size.height - around(&self.style);
        let beside = if self.hidden() > px(0.) { PAGE_FADE } else { px(0.) };
        let to = (-self.scroll.offset().y).min(start - beside).max(ends[at] + beside - seen);
        self.scroll.set_offset(point(px(0.), -to.clamp(px(0.), self.hidden())));
    }

    /// How much of the lines there is no room for.
    fn hidden(&self) -> Pixels {
        let all = heights(&self.lines, &self.style).last().copied().unwrap_or_default();
        (all + around(&self.style) - self.size.height).max(px(0.))
    }

    fn row(&self, line: usize, row: &Row, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let style = &self.style;
        let ink = style.shell.text;
        let label = style.text(div(), Type::Body).flex_1().min_w_0().truncate();
        let label = if style.is_rtl() { label.text_right() } else { label };
        let label = label.child(row.label.clone());
        let mark = has_marks(&self.lines).then(|| {
            let mark = match (row.kind, row.on) {
                (Kind::OneOf, on) => Mark::Radio(on == Some(true)),
                (Kind::Menu, _) => Mark::Room,
                (_, Some(true)) => Mark::Check,
                _ => Mark::Room,
            };
            menu::mark(ink, style.shell.look.grid, mark)
        });
        let side = style.em(PICTURE);
        let beside = |of: Div| if style.is_rtl() { of.ml(style.em(BESIDE)) } else { of.mr(style.em(BESIDE)) };
        let picture = has_pictures(&self.lines).then(|| {
            let picture = row.picture.as_ref().map(|of| picture::draw(of, side, ink, window, cx));
            beside(div().flex_none().size(side)).children(picture)
        });
        let deeper = (row.depth > 0).then(|| div().flex_none().w(style.em(DEPTH) * f32::from(row.depth)));
        let arrow = (row.kind == Kind::Menu).then(|| {
            let arrow = match (row.on == Some(true), style.is_rtl()) {
                (true, _) => Glyph::symbolic(Icon::ChevronDown, "pan-down-symbolic"),
                (false, false) => Glyph::symbolic(Icon::ChevronRight, "pan-end-symbolic"),
                (false, true) => Glyph::symbolic(Icon::ChevronLeft, "pan-start-symbolic"),
            };
            glyph(arrow, side, ink, nd_adwaita::button::STROKE)
        });
        let switch = (row.kind == Kind::Switch).then(|| {
            let on = row.on == Some(true);
            let at = if on != style.is_rtl() { 1. } else { 0. };
            nd_adwaita::check::switch(&style.shell.look, at, on, &Pointer::REST)
        });
        let fill = |element| {
            let element = style.shell.menu_row(element, &Pointer::REST).gap_0();
            let element = element.children(deeper).children(mark).children(picture).child(label);
            let element = element.children(arrow).children(switch);
            if style.is_rtl() { element.flex_row_reverse() } else { element }
        };
        if row.kind == Kind::Heading {
            let high = style.shell.look.line_height + ROW.height * 2.;
            let heading = style.text(menu::heading(ink, row.label.clone()).px(ROW.width + COLUMN), Type::Body);
            let element =
                div().id(line).role(Name::Heading).aria_label(row.label.clone()).h(high).flex().items_center();
            return if style.is_rtl() { element.flex_row_reverse() } else { element }.child(heading);
        }
        if !row.enabled {
            let element = div().id(line).role(Name::MenuItem).aria_label(row.label.clone()).cursor_default();
            return fill(element).opacity(FAINT);
        }
        let (run, close) = (row.run.clone(), self.close.clone());
        let (stays, menu) =
            (matches!(row.kind, Kind::Menu | Kind::Switch), row.menu.clone().map(|menu| (menu, close.clone())));
        let element = div()
            .id(line)
            .role(match row.kind {
                Kind::OneOf => Name::MenuItemRadio,
                Kind::Switch => Name::MenuItemCheckBox,
                _ => Name::MenuItem,
            })
            .aria_label(row.label.clone())
            .track_focus(&self.focus[line])
            .cursor_default()
            .on_mouse_move(cx.listener(move |menu, event: &MouseMoveEvent, window, cx| {
                let moved = !menu.by_key || *menu.rest.get_or_insert(event.position) != event.position;
                if moved && menu.at != Some(line) {
                    menu.jumps = false;
                    menu.go(Some(line), window, cx);
                }
            }))
            .on_hover(cx.listener(move |menu, on: &bool, window, cx| {
                if !on && menu.at == Some(line) {
                    menu.go(None, window, cx);
                }
            }))
            .on_click(move |_, window, cx| {
                if !stays {
                    close(window, cx);
                }
                run(cx);
            })
            .when_some(menu, |element, (menu, close)| {
                element.on_aux_click(move |event, window, cx| {
                    if event.is_right_click() {
                        close(window, cx);
                        menu(cx);
                    }
                })
            });
        let element = match row.kind {
            Kind::OneOf | Kind::Switch => element.aria_toggled((row.on == Some(true)).into()),
            Kind::Menu => element.aria_expanded(row.on == Some(true)),
            _ => element,
        };
        fill(element).active(move |row| row.bg(ink.opacity(0.03)))
    }

    /// The shade over an end behind which there are more rows: none when there are none.
    fn shade(&self, top: bool) -> Option<Div> {
        let past = -self.scroll.offset().y;
        let hidden = if top { past } else { self.hidden() - past };
        let share = (hidden / PAGE_FADE).clamp(0., 1.);
        let hair = self.style.shell.look.grid.hair();
        let surface = self.style.shell.surface;
        // As high as the menu, since a lower one can not have its corners.
        let (angle, end) = (if top { 180. } else { 0. }, PAGE_FADE / self.size.height);
        let shade = linear_gradient(angle, linear_color_stop(surface, 0.), linear_color_stop(surface.opacity(0.), end));
        let over = || div().absolute().inset_0().rounded(MENU_RADIUS - hair).bg(shade).opacity(share);
        (share > 0.).then(over)
    }
}

impl Render for Menu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(margin) = self.margin {
            window.set_input_region(Some(&[Bounds { origin: point(margin, margin), size: self.size }]));
        }
        let style = &self.style;
        let row = |(line, row): (usize, &Option<Row>)| match row {
            Some(row) => self.row(line, row, window, cx).into_any_element(),
            None => style.shell.menu_separator().into_any_element(),
        };
        let rows: Vec<_> = self.lines.iter().enumerate().map(row).collect();
        let list = match self.at {
            Some(at) => {
                let time = style.time().filter(|_| !self.jumps);
                let fill = style.shell.highlight(style.shell.text, nd_adwaita::shell::ROW_RADIUS);
                track_at(at, fill, time, None, move |rows| rows.get(at).copied())
            }
            None => div(),
        };
        let menu = style.shell.menu().relative().w(self.size.width).h(self.size.height).p_0();
        let scrolled = div()
            .id("rows")
            .size_full()
            .p(PADDING)
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .on_scroll(cx.listener(|_, _, _, cx| cx.notify()))
            .child(list.flex().flex_col().children(rows));
        div()
            .id("menu")
            .role(Name::Menu)
            .aria_label(self.name.clone())
            .track_focus(&self.all)
            .on_key_down(cx.listener(|menu, event, window, cx| menu.key(event, window, cx)))
            .p(self.margin.unwrap_or_default())
            .child(menu.child(scrolled).children(self.shade(true)).children(self.shade(false)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_menu_without_room_for_all_ends_in_a_row() {
        let ends = [30., 60., 70., 100.].map(px);
        assert_eq!(height(&ends, px(100.)), px(100.));
        assert_eq!(height(&ends, px(99.)), px(85.));
        assert_eq!(height(&ends, px(60.)), px(45.));
        assert_eq!(height(&ends, px(10.)), px(10.));
        assert_eq!(height(&[], px(10.)), px(0.));
    }
}
