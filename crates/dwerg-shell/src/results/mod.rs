//! Local results. The order and selection are ready before the next key, even if the shell has yet to draw.

mod calc;
mod index;
mod more;
mod preview;
pub(crate) mod providers;
mod system;

const SYSTEM_ACTIONS: bool = true;

use dwerg_services::{apps::Start, machine::Ask};
use dwerg_ui::{
    gpui::{
        App, Bounds, ClickEvent, Context, Div, Entity, InteractiveElement, KeyDownEvent, MouseButton, ParentElement,
        Pixels, Role, SharedString, StatefulInteractiveElement, Styled, WeakEntity, Window, div, point,
        prelude::FluentBuilder, px, size,
    },
    style::{Style, Type, all_of},
};
use nd_adwaita::{Glyph, glyph};
use nd_icons::Icon;

use crate::{
    apps::{Apps, Offer},
    icon::AppIcon,
    machine::Machine,
    menu::{self, Place, Row},
    model::Desktop,
    search::Search,
    words,
};

pub(crate) use index::Item;
use index::{History, catalog, fold, now};
use providers::{Outside, Stage};

pub(crate) struct Results {
    apps: Entity<Apps>,
    preview: std::rc::Rc<std::cell::RefCell<preview::Preview>>,
    listing: Option<dwerg_ui::gpui::Task<()>>,
    history: History,
    desktop: Entity<Desktop>,
    machine: Entity<Machine>,
    /// Those of the shell itself, and after them what came from outside.
    more: Vec<more::Row>,
    local: usize,
    text: String,
    /// Whether others are asked for this text, now or in a moment.
    asks: bool,
    outside: Outside,
    items: Vec<Item>,
    found: Vec<usize>,
    selected: usize,
    navigating: bool,
}

impl Results {
    pub fn new(apps: Entity<Apps>, desktop: Entity<Desktop>, machine: Entity<Machine>, cx: &App) -> Self {
        let items = catalog(apps.read(cx).found());
        Self {
            apps,
            desktop,
            machine,
            more: Vec::new(),
            local: 0,
            text: String::new(),
            asks: false,
            outside: Outside::new(cx),
            preview: Default::default(),
            listing: None,
            history: History::load(),
            items,
            found: Vec::new(),
            selected: 0,
            navigating: false,
        }
    }

    pub fn ask_capabilities(&self, cx: &mut App) {
        if SYSTEM_ACTIONS {
            self.machine.update(cx, |machine, cx| machine.ask(Ask::Able, cx));
        }
    }

    // Only redraw for a change to the actions that match this query. The machine also
    // reports things like battery levels while the user is moving through results.
    pub fn capabilities(&mut self, text: &str, cx: &App) -> bool {
        if !SYSTEM_ACTIONS || text.is_empty() {
            return false;
        }
        let able = &self.machine.read(cx).known().able;
        if system::System::matching(&fold(text), Some(able)).eq(self.more.iter().filter_map(more::Row::system)) {
            return false;
        }
        self.find(text, cx);
        true
    }

    pub fn refresh(&mut self, text: &str, cx: &App) {
        let current = self.at(self.selected).map(|app| app.id.clone());
        // Opening the viewer changes the dock. Its caller must keep both the files and the selection.
        let row = self.selected.checked_sub(self.found.len()).filter(|&i| i < self.more.len());
        self.items = catalog(self.apps.read(cx).found());
        self.find_apps(&fold(text));
        if let Some(id) = current {
            self.selected = self.found.iter().position(|&i| self.items[i].id == id).unwrap_or_default();
        } else if let Some(i) = row {
            self.selected = self.found.len() + i;
        }
    }

    pub fn find(&mut self, text: &str, cx: &App) {
        self.navigating = false;
        let query = fold(text);
        let mut outside = self.more.split_off(self.local);
        if self.text != text {
            text.clone_into(&mut self.text);
            outside.retain(|row| providers::is_question(text, &query) && row.fits(&query));
        }
        self.more = more::find(text, &query, SYSTEM_ACTIONS.then_some(&self.machine.read(cx).known().able));
        self.local = self.more.len();
        self.asks = !self.is_answer() && providers::is_question(text, &query);
        if !self.is_answer() {
            self.more.append(&mut outside);
        }
        self.find_apps(&query);
    }

    fn is_answer(&self) -> bool {
        self.more.first().is_some_and(more::Row::answer)
    }

    fn find_apps(&mut self, query: &str) {
        self.selected = 0;
        self.found.clear();
        if query.is_empty() || self.is_answer() {
            return;
        }
        let time = now();
        let mut matches: Vec<_> = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(i, app)| {
                let rank = app.words.score(query)? + self.history.bonus(&app.id, time);
                Some((-rank, i))
            })
            .collect();
        matches.sort_unstable();
        let exact_app = matches.first().is_some_and(|(_, i)| self.items[*i].words.exact(query));
        self.found.extend(matches.into_iter().map(|(_, i)| i));
        if !exact_app && self.more[..self.local].first().is_some_and(|row| row.exact(query)) {
            self.selected = self.found.len();
        }
    }

    fn at(&self, index: usize) -> Option<&Item> {
        self.items.get(*self.found.get(index)?)
    }

    /// Whether there is room for both. What may still come has it from the start, so that it moves nothing.
    pub fn has_both_sections(&self) -> bool {
        (self.asks || !self.more.is_empty()) && !self.found.is_empty()
    }

    /// The apps of the grid. Games are only found.
    pub fn items(&self) -> &[Item] {
        &self.items[..self.items.partition_point(|item| !item.is_game)]
    }

    pub fn start(&mut self, id: &SharedString, another: bool, cx: &mut App) {
        let Some(app) = self.apps.read(cx).found().find(|app| app.id == id.as_str()) else { return };
        let new = another && app.opens_windows();
        self.history.choose(id, cx);
        self.apps.update(cx, |apps, cx| {
            if new {
                apps.take(id, &Offer::Start(Start::NewWindow), cx);
            } else {
                apps.open(id, cx);
            }
        });
    }

    pub fn key(&mut self, event: &KeyDownEvent, rtl: bool, cx: &mut Context<Search>) -> bool {
        if self.file_key(event, rtl, cx) {
            return true;
        }
        let total = self.found.len() + self.more.len();
        if total == 0 {
            return false;
        }
        let key = &event.keystroke;
        let direction = if rtl { -1 } else { 1 };
        let by = match key.key.as_str() {
            "enter" => {
                if let Some(app) = self.at(self.selected) {
                    self.start(&app.id.clone(), key.modifiers.control, cx);
                } else {
                    self.take(self.selected - self.found.len(), cx);
                }
                return true;
            }
            "tab" => {
                if key.modifiers.shift {
                    -1
                } else {
                    1
                }
            }
            "down" => 1,
            "up" => -1,
            "right" if self.navigating => direction,
            "left" if self.navigating => -direction,
            _ => return false,
        };
        self.navigating = true;
        self.selected = (self.selected as isize + by).rem_euclid(total as isize) as usize;
        cx.notify();
        true
    }

    /// The first section has a fixed origin. Later sections can append below it.
    pub fn draw(&mut self, top: Pixels, style: &Style, window: &Window, cx: &Context<Search>) -> Div {
        if !self.navigating || self.selected_file().is_none() {
            self.preview.borrow_mut().place(None, cx);
        }
        let wide = window.viewport_size().width;
        let mut row = div()
            .absolute()
            .top(top)
            .w_full()
            .h(window.viewport_size().height - top)
            .text_center()
            .text_color(style.shell.text);
        let high = window.viewport_size().height - top;
        if self.found.is_empty() && self.more.is_empty() {
            let said = match self.outside.stage {
                Stage::Done => words::NO_RESULTS,
                Stage::Asked => "",
                Stage::Slow => words::SEARCHING,
            };
            return style.text(row.pt(style.em(40.)), Type::Heading).child(said);
        }
        if self.found.is_empty() {
            return row.child(self.rows(wide, high, style, window, cx));
        }
        // Reserve room for at least one setting and its page controls on short displays.
        let apps_high = if self.has_both_sections() {
            (style.em(310.) - top).min(high - style.em(52.) - px(36.)).max(px(0.))
        } else {
            high
        };
        let tile = style.em(145.).min(wide);
        let pitch = tile + px(30.);
        let columns = (((wide + px(6.)) / pitch).floor() as usize).max(1);
        let start = if self.selected < self.found.len() { self.selected / columns * columns } else { 0 };
        let count = columns.min(self.found.len() - start);
        let inset = (wide - pitch * count as f32 + px(30.)) / 2.;
        let paging = self.found.len() > columns;
        let space = if paging { apps_high - px(46.) } else { apps_high - px(12.) };
        let height = tile.min(space).max(px(1.));
        // Keep the arrows still across pages of one and two line names.
        let mut lines = style.em(if paging { 38. } else { 19. });
        if paging || self.has_both_sections() {
            let width = (tile - px(16.)).max(px(1.));
            for &i in &self.found[start..start + count] {
                lines = lines.max(style.text_height(&self.items[i].name, Type::Body, width, window));
            }
        }
        let icon = (space - lines - px(30.)).clamp(px(1.), px(96.));
        for pos in 0..count {
            let i = start + pos;
            let col = if style.is_rtl() { count - pos - 1 } else { pos };
            let left = (inset + pitch * col as f32).round();
            let origin = point(left, top);
            let area = Bounds::new(origin, size(tile, height));
            let app = &self.items[self.found[i]];
            let selected = i == self.selected;
            let state = (selected, selected && self.navigating);
            row =
                row.child(button(app, area, icon, state, style, window, (cx.weak_entity(), cx)).absolute().left(left));
        }
        // The surface can be taller than this page. Start the next section just after
        // the tiles and any controls, without moving the first row as results change.
        let mut below = height.max(icon + px(30.) + lines) + px(12.);
        if paging {
            let turn = turns(0, start, columns, self.found.len(), style, cx);
            row = row.child(turn.top(below.min(apps_high - px(34.))));
            below += px(34.);
        }
        if !self.more.is_empty() {
            row = row.child(self.rows(wide, high - below.min(apps_high), style, window, cx));
        }
        row
    }
}

fn turns(offset: usize, start: usize, count: usize, total: usize, style: &Style, cx: &Context<Search>) -> Div {
    let ink = style.shell.text;
    let label = words::range(start + 1, (start + count).min(total), total);
    let mut turns = style.row().absolute().w_full().justify_center().gap(px(8.));
    for next in [false, true] {
        if next {
            turns = turns.child(style.text(div(), Type::Caption).text_color(ink.opacity(0.8)).child(label.clone()));
        }
        let destination = if next { start + count } else { start.saturating_sub(count) };
        let enabled = destination != start && destination < total;
        let id = if next { words::NEXT_PAGE } else { words::PREVIOUS_PAGE };
        let icon = if next != style.is_rtl() { Icon::ChevronRight } else { Icon::ChevronLeft };
        let turn = div()
            .id((id, offset))
            .role(Role::Button)
            .aria_label(id)
            .rounded_full()
            .size(px(34.))
            .flex()
            .items_center()
            .justify_center()
            .child(glyph(
                Glyph::of(icon),
                px(16.),
                ink.opacity(if enabled { 1. } else { 0.25 }),
                nd_adwaita::button::STROKE,
            ))
            .when(enabled, |d| {
                d.hover(|h| h.bg(ink.opacity(0.1))).on_click(cx.listener(move |view, _, _, cx| {
                    if offset + destination < view.results.found.len() + view.results.more.len() {
                        view.results.selected = offset + destination;
                        view.results.navigating = true;
                        cx.notify();
                    }
                }))
            });
        turns = turns.child(turn);
    }
    turns
}

pub(crate) fn icon(app: &Item, area: Bounds<Pixels>, side: Pixels, window: &Window, cx: &App) -> AppIcon {
    AppIcon::new(&app.icon, side.min(area.size.width - px(16.)).max(px(1.)), window, cx)
}

pub(crate) fn button(
    app: &Item,
    area: Bounds<Pixels>,
    side: Pixels,
    (selected, focused): (bool, bool),
    style: &Style,
    window: &Window,
    (search, cx): (WeakEntity<Search>, &App),
) -> impl Styled + dwerg_ui::gpui::IntoElement + use<> {
    let icon = icon(app, area, side, window, cx);
    let name = all_of(&app.name);
    let id = app.id.clone();
    let press = |another: bool| {
        let id = id.clone();
        let search = search.clone();
        move |event: &ClickEvent, _: &mut Window, cx: &mut App| {
            let _ = search.update(cx, |view, cx| view.results.start(&id, another || event.modifiers().control, cx));
        }
    };
    let (click, middle) = (press(false), press(true));
    let ink = style.shell.text;
    let label = style.text(div(), Type::Body).w_full().text_center().text_color(ink).child(name.clone());
    div()
        .id(id.clone())
        .role(Role::Button)
        .aria_label(name.clone())
        .aria_selected(selected)
        .when(focused, |tile| tile.aria_focused())
        .flex()
        .flex_col()
        .items_center()
        .w(area.size.width)
        .min_h(area.size.height)
        .rounded(px(24.))
        .px(px(6.))
        .py(px(10.))
        .gap(px(6.))
        .when(selected, |tile| tile.bg(ink.opacity(0.13)).border_2().border_color(style.shell.focus))
        .when(!selected, |tile| tile.border_2().border_color(ink.opacity(0.)).hover(|s| s.bg(ink.opacity(0.09))))
        .active(|tile| tile.bg(ink.opacity(0.22)))
        .child(icon.draw())
        .child(label)
        .on_click(click)
        .on_aux_click(move |event, window, cx| {
            if event.is_middle_click() {
                middle(event, window, cx);
            }
        })
        .on_mouse_down(MouseButton::Right, move |_, window, cx| {
            let Some(search) = search.upgrade() else { return };
            let apps = &search.read(cx).results.apps.clone();
            let sections = apps.read(cx).offers(&id, cx);
            let row = |(label, offer): (SharedString, Offer)| {
                let (apps, id) = (apps.clone(), id.clone());
                Row::new(label, move |cx| apps.update(cx, |apps, cx| apps.take(&id, &offer, cx)))
            };
            let sections = sections.into_iter().map(|section| section.into_iter().map(row).collect()).collect();
            let room = window.viewport_size().height;
            let place = Place { parent: window.window_handle(), over: area, room: Box::new(move |_| room) };
            if let Err(error) = menu::open(place, name.clone(), sections, |look| &look.overview, false, window, cx) {
                tracing::warn!("no app menu: {error:#}");
            }
        })
}
