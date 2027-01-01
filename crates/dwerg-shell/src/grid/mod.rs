//! The page below the workspace strip. Only the pages crossing the screen have elements.

mod page;
mod slide;

use dwerg_ui::{
    gpui::{
        App, AppContext, Context, DispatchPhase, DisplayId, Entity, InteractiveElement, IntoElement, KeyDownEvent,
        ParentElement, Pixels, Point, Render, Role as Name, ScrollDelta, ScrollEvent, ScrollSource, Size,
        StatefulInteractiveElement, Styled, TouchDragEvent, TouchPhase, WeakEntity, Window, canvas, div,
        prelude::FluentBuilder, px, size,
    },
    style::Type,
};
use nd_adwaita::{Glyph, glyph};
use nd_icons::Icon;

use crate::{
    look::Look,
    results::{Item, button, icon},
    search::Search,
    surface::{Role, Surface, SurfaceOptions, open_surface},
    words,
};
use page::{DOTS, Page};
use slide::Slide;

/// What the compositor leaves of a display above and below the grid's surface.
const ABOVE: Pixels = px(200.);

pub(crate) struct Grid {
    search: WeakEntity<Search>,
    surface: Option<Surface>,
    items: Vec<Item>,
    layout: Option<Page>,
    selected: usize,
    keyboard: bool,
    slide: Slide,
    touch: Option<(Point<Pixels>, bool)>,
}

pub(crate) fn open(
    display: DisplayId,
    search: WeakEntity<Search>,
    items: Vec<Item>,
    cx: &mut App,
) -> anyhow::Result<Entity<Grid>> {
    let grid = cx.new(|_| Grid {
        search,
        surface: None,
        items,
        layout: None,
        selected: 0,
        keyboard: false,
        slide: Slide::default(),
        touch: None,
    });
    let options =
        SurfaceOptions { role: Role::GridPage, name: "0".into(), display: Some(display), size: size(px(0.), px(0.)) };
    let view = grid.clone();
    let surface = open_surface(cx, options, |_, _| {}, move |_, _| view)?;
    grid.update(cx, |grid, cx| {
        grid.surface = Some(surface);
        cx.notify();
    });
    Ok(grid)
}

/// Has the icons of the first page read before the grid is there. Else its first frames have names without icons.
pub(crate) fn read_ahead(items: &[Item], screen: Size<Pixels>, window: &Window, cx: &mut App) {
    let style = Look::of(cx).overview.on(window);
    let room = size(screen.width, screen.height - ABOVE);
    let page = Page::new(room, screen.height, style.bar_height(), style.em(19.));
    for (i, item) in items.iter().take(page.count()).enumerate() {
        icon(item, page.at(i, 0., false), page.icon, window, cx).read_ahead(cx);
    }
}

impl Grid {
    pub fn remove(&mut self, cx: &mut App) {
        if let Some(surface) = self.surface.take() {
            let _ = surface.window().update(cx, |_, window, _| window.remove_window());
        }
    }

    pub fn replace(&mut self, items: Vec<Item>, cx: &mut Context<Self>) {
        let active = self.items.get(self.selected);
        let at = active.and_then(|app| items.iter().position(|item| item.id == app.id));
        self.selected = at.unwrap_or_else(|| self.selected.min(items.len().saturating_sub(1)));
        self.items = items;
        if let Some(page) = self.layout {
            self.slide.reset(self.selected / page.count());
        }
        cx.notify();
    }

    fn go(&mut self, index: usize, keyboard: bool, cx: &mut Context<Self>) {
        let Some(layout) = self.layout else { return };
        let index = index.min(self.items.len().saturating_sub(1));
        let page = self.selected / layout.count();
        if index / layout.count() != page {
            self.slide.go(index / layout.count(), Look::of(cx).overview.time());
        }
        self.selected = index;
        self.keyboard = keyboard;
        cx.notify();
    }

    pub fn key(&mut self, event: &KeyDownEvent, rtl: bool, cx: &mut Context<Self>) -> bool {
        let Some(page) = self.layout else { return false };
        let Some(last) = self.items.len().checked_sub(1) else { return false };
        let direction = if rtl { -1 } else { 1 };
        let key = &event.keystroke;
        let delta = match key.key.as_str() {
            "home" => {
                self.go(0, true, cx);
                return true;
            }
            "end" => {
                self.go(last, true, cx);
                return true;
            }
            "tab" | "up" | "down" | "left" | "right" | "pageup" | "pagedown" if !self.keyboard => {
                self.go(self.selected / page.count() * page.count(), true, cx);
                return true;
            }
            "pageup" => -(page.count() as isize),
            "pagedown" => page.count() as isize,
            "right" => direction,
            "left" => -direction,
            "down" => page.columns as isize,
            "up" => -(page.columns as isize),
            "tab" if key.modifiers.shift => -1,
            "tab" => 1,
            _ => return false,
        };
        let index = self.selected.saturating_add_signed(delta);
        self.go(index, true, cx);
        true
    }

    pub fn chosen(&self) -> Option<&Item> {
        self.items.get(self.selected).filter(|_| self.keyboard)
    }

    // A scroll from the touch recognizer includes its own momentum. Take the raw drag so that the
    // workspace tracker has the finger's speed at release, and a pan can never become a tap.
    fn hand(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let grid = cx.entity();
        canvas(
            |_, _, _| (),
            move |_, (), window, _| {
                window.on_mouse_event(move |event: &TouchDragEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble {
                        grid.update(cx, |grid, cx| grid.drag(event, window, cx));
                    }
                });
            },
        )
        .absolute()
        .size_0()
    }

    fn drag(&mut self, event: &TouchDragEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(layout) = self.layout else { return };
        let at = event.position;
        if event.phase == TouchPhase::Started {
            let area = layout.area;
            // Keep the dots and arrows ordinary buttons.
            if at.y >= area.origin.y + area.size.height - DOTS || at.x < px(46.) || at.x > area.size.width - px(46.) {
                return;
            }
            self.touch = Some((at, false));
            window.prevent_default();
            return;
        }
        let Some((last, moved)) = self.touch.take() else { return };
        let moved = moved || (at - event.start_position).magnitude() >= 8.;
        if event.phase == TouchPhase::Moved {
            self.touch = Some((at, moved));
        }
        if moved {
            let step = ScrollEvent {
                delta: ScrollDelta::Pixels(at - last),
                source: ScrollSource::Touch,
                touch_phase: event.phase,
                ..ScrollEvent::default()
            };
            self.scroll(&step, cx);
        } else if event.phase == TouchPhase::Ended {
            let style = &Look::of(cx).overview;
            let position = self.slide.sample(self.selected / layout.count(), style.time());
            let start = (position.floor() as usize) * layout.count();
            let end = ((position.ceil() as usize + 1) * layout.count()).min(self.items.len());
            if let Some(i) = (start..end).find(|&i| layout.at(i, position, style.is_rtl()).contains(&at)) {
                let id = &self.items[i].id;
                let _ = self.search.update(cx, |search, cx| search.results.start(id, false, cx));
            }
        }
    }

    fn scroll(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let Some(layout) = self.layout else { return };
        let count = layout.count();
        let last = self.items.len().saturating_sub(1) / count;
        if last == 0 {
            return;
        }
        let style = &Look::of(cx).overview;
        let page = self.slide.scroll(
            event,
            self.selected / count,
            last,
            layout.area.size.width.as_f32(),
            style.is_rtl(),
            style.time(),
        );
        self.selected = page * count;
        self.keyboard = false;
        cx.notify();
    }
}

impl Render for Grid {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let style = Look::of(cx).overview.on(window);
        let room = window.viewport_size();
        let layout = Page::new(room, room.height + ABOVE, style.bar_height(), style.em(19.));
        if self.layout.is_none_or(|old| old.count() != layout.count()) {
            self.slide.reset(self.selected / layout.count());
        }
        self.layout = Some(layout);
        window.set_input_region(Some(&[layout.area]));
        let area = layout.area;
        let count = layout.count();
        let page = self.selected / count;
        let pages = self.items.len().div_ceil(count);
        let rtl = style.is_rtl();
        let position = self.slide.sample(page, style.time());
        let ink = style.shell.text;
        let mut root = div()
            .size_full()
            .overflow_hidden()
            .text_color(ink)
            .child(self.hand(cx))
            .on_scroll(cx.listener(|grid, event, _, cx| grid.scroll(event, cx)));
        if self.items.is_empty() {
            return root.child(
                style
                    .text(div(), Type::Heading)
                    .absolute()
                    .top(area.origin.y + area.size.height / 2.)
                    .w_full()
                    .text_center()
                    .child(words::NO_APPS),
            );
        }
        if self.slide.moving(style.time()) {
            window.request_animation_frame();
        }
        let start = (position.floor() as usize) * count;
        let end = ((position.ceil() as usize + 1) * count).min(self.items.len());
        for i in start..end {
            let at = layout.at(i, position, rtl);
            // The search surface has the focus, and says there which app is chosen.
            let state = (self.keyboard && self.selected == i, false);
            let tile = button(&self.items[i], at, layout.icon, state, &style, window, (self.search.clone(), cx));
            let tile = tile.line_clamp(2).text_ellipsis().max_h(at.size.height);
            root = root.child(tile.absolute().left(at.origin.x).top(at.origin.y));
        }
        if pages > 1 {
            let step = (room.width / pages as f32).min(px(24.));
            for i in 0..pages {
                let col = if rtl { pages - 1 - i } else { i };
                let x = room.width / 2. + step * (col as f32 - pages as f32 / 2.);
                let active = (1. - (position - i as f32).abs()).max(0.);
                let dot = div().size(px(7. + 3. * active).min(step)).rounded_full().bg(ink.opacity(0.5 + 0.5 * active));
                root = root.child(
                    div()
                        .id(("page", i))
                        .role(Name::Button)
                        .aria_label(words::page(i + 1))
                        .aria_selected(i == page)
                        .absolute()
                        .left(x)
                        .top(area.origin.y + area.size.height - DOTS)
                        .w(step)
                        .h(DOTS)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(dot)
                        .on_click(cx.listener(move |grid, _, _, cx| grid.go(i * count, false, cx))),
                );
            }
            for next in [false, true] {
                if next && page + 1 == pages || !next && page == 0 {
                    continue;
                }
                let right = next != rtl;
                let id = if next { words::NEXT_PAGE } else { words::PREVIOUS_PAGE };
                let icon = if right { Icon::ChevronRight } else { Icon::ChevronLeft };
                let to = if next { page + 1 } else { page - 1 };
                let arrow = div()
                    .id(id)
                    .role(Name::Button)
                    .aria_label(id)
                    .absolute()
                    .size(px(40.))
                    .rounded_full()
                    .when(right, |d| d.right(px(4.)))
                    .when(!right, |d| d.left(px(4.)))
                    .top(area.origin.y + area.size.height / 2. - px(20.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .hover(|d| d.bg(ink.opacity(0.1)))
                    .active(|d| d.bg(ink.opacity(0.2)))
                    .child(glyph(Glyph::of(icon), px(20.), ink, nd_adwaita::button::STROKE))
                    .on_click(cx.listener(move |grid, _, _, cx| grid.go(to * count, false, cx)));
                root = root.child(arrow);
            }
        }
        root
    }
}
