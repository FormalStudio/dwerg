//! A menu that hangs from a surface: rows in sections, for the pointer and for the keyboard.

use std::rc::Rc;

use dwerg_ui::{
    gpui::{
        AnyWindowHandle, App, AppContext, Bounds, Context, Div, FocusHandle, InteractiveElement, IntoElement,
        KeyDownEvent, MouseMoveEvent, ParentElement, Pixels, Point, Render, Role as Name, ScrollHandle, SharedString,
        Size, StatefulInteractiveElement, Styled, Window, WindowHandle, WindowKind, WindowOptions, div,
        linear_color_stop, linear_gradient, point,
        popup::{PopupAnchor, PopupConstraintAdjustment, PopupGravity, PopupOptions},
        px, size,
    },
    style::{Style, Type},
};
use nd_adwaita::{Pointer, scroll::PAGE_FADE, selection::track_at, shell::MENU_RADIUS};

use crate::{look::Look, surface};

/// One thing that a menu offers.
#[derive(Clone)]
pub struct Row {
    /// What it says.
    pub label: SharedString,
    /// Does it.
    pub run: Rc<dyn Fn(&mut App)>,
}

/// Where a menu opens.
pub struct Place {
    /// The window it hangs from.
    pub parent: AnyWindowHandle,
    /// What it is for, in that window. The menu is over it.
    pub over: Bounds<Pixels>,
    /// The most height it can have in a style. A longer one scrolls.
    pub room: Box<dyn Fn(&Style) -> Pixels>,
}

/// Between a menu and what it is for.
const GAP: Pixels = px(8.);
/// Round the menu, for its shadow.
const SHADOW: Pixels = px(8.);
/// Between the menu's edge and its rows.
const PADDING: Pixels = px(6.);
/// Beside the text of a row, and above and below it.
const ROW: Size<Pixels> = Size { width: px(12.), height: px(9.) };
const WIDEST: f32 = 400.;
const NARROWEST: f32 = 220.;

/// An open menu. It closes after a row was chosen, at Escape and at a press outside of it.
pub struct Menu {
    /// The rows, with nothing for each line between two sections.
    lines: Vec<Option<Row>>,
    name: SharedString,
    room: Box<dyn Fn(&Style) -> Pixels>,
    of: fn(&Look) -> &Style,
    style: Style,
    size: Size<Pixels>,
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
    let style = of(Look::of(cx)).on(window);
    let mut lines = Vec::new();
    for section in sections.into_iter().filter(|section| !section.is_empty()) {
        lines.extend((!lines.is_empty()).then_some(None));
        lines.extend(section.into_iter().map(Some));
    }
    let menu_size = measure(&lines, (place.room)(&style), &style, window);
    let kind = WindowKind::AnchoredPopup(PopupOptions {
        parent: place.parent,
        anchor_rect: place.over,
        anchor: PopupAnchor::Top,
        gravity: PopupGravity::Top,
        constraint_adjustment: PopupConstraintAdjustment::SLIDE_X | PopupConstraintAdjustment::SLIDE_Y,
        offset: point(px(0.), SHADOW - GAP),
        grab: true,
    });
    let options = WindowOptions { focus: true, ..surface::window(kind, with_shadow(menu_size)) };
    cx.open_window(options, |window, cx| {
        cx.new(|cx| {
            let focus = lines.iter().map(|_| cx.focus_handle()).collect();
            let all = cx.focus_handle();
            let scroll = ScrollHandle::new();
            cx.observe_global_in::<Look>(window, Menu::follow).detach();
            let mut menu = Menu {
                lines,
                name,
                room: place.room,
                of,
                style,
                size: menu_size,
                focus,
                all,
                at: None,
                jumps: true,
                rest: None,
                by_key,
                scroll,
            };
            menu.go(by_key.then_some(0), window, cx);
            menu
        })
    })
}

/// The size of a menu with these lines.
fn measure(lines: &[Option<Row>], room: Pixels, style: &Style, window: &Window) -> Size<Pixels> {
    let widest =
        lines.iter().flatten().map(|row| style.text_width(&row.label, Type::Body, window)).fold(px(0.), Pixels::max);
    let beside = (ROW.width + PADDING + style.shell.look.grid.hair()) * 2.;
    let width = (widest.ceil() + beside).clamp(style.em(NARROWEST), style.em(WIDEST));
    let height = height(&heights(lines, style), room - around(style)) + around(style);
    size(width.ceil(), height.ceil())
}

fn with_shadow(menu: Size<Pixels>) -> Size<Pixels> {
    menu + size(SHADOW * 2., SHADOW * 2.)
}

/// Where each line ends, from the top of the first.
fn heights(lines: &[Option<Row>], style: &Style) -> Vec<Pixels> {
    let [row, line] = [style.shell.look.line_height, style.shell.look.grid.hair()].map(|high| high + ROW.height * 2.);
    let ends = lines.iter().scan(px(0.), |end, one| {
        *end += if one.is_some() { row } else { line };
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
    /// Becomes one of the shell's new look.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.style = (self.of)(Look::of(cx)).on(window);
        self.size = measure(&self.lines, (self.room)(&self.style), &self.style, window);
        self.jumps = true;
        window.resize(with_shadow(self.size));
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
            "escape" => return window.remove_window(),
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
        let to = next.find(|line| self.lines[*line].is_some());
        self.jumps = event.is_held;
        self.go(to, window, cx);
        self.reveal();
        cx.stop_propagation();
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

    fn row(&self, line: usize, row: &Row, cx: &Context<Self>) -> impl IntoElement + use<> {
        let style = &self.style;
        let run = row.run.clone();
        let ink = style.shell.text;
        let element = div()
            .id(line)
            .role(Name::MenuItem)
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
                window.remove_window();
                run(cx);
            });
        let label = style.text(div(), Type::Body).flex_1().min_w_0().truncate();
        let label = if style.is_rtl() { label.text_right() } else { label };
        let element = style.shell.menu_row(element, &Pointer::REST);
        element.active(move |row| row.bg(ink.opacity(0.03))).child(label.child(row.label.clone()))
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
        window.set_input_region(Some(&[Bounds { origin: point(SHADOW, SHADOW), size: self.size }]));
        let style = &self.style;
        let rows = self.lines.iter().enumerate().map(|(line, row)| match row {
            Some(row) => self.row(line, row, cx).into_any_element(),
            None => style.shell.menu_separator().into_any_element(),
        });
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
            .p(SHADOW)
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
