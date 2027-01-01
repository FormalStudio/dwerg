//! The dash: the pinned apps, those that run, and the button of the app grid.

mod carry;

use std::{
    collections::HashMap,
    rc::Rc,
    time::{Duration, Instant},
};

use dwerg_ui::{
    dash::Dash as Shape,
    glide::Glide,
    gpui::{
        AnyElement, App, AppContext, Bounds, ClickEvent, Context, DisplayId, Entity, EventEmitter, FocusHandle, Hsla,
        InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
        ParentElement, Pixels, Render, Role as Name, ScrollDelta, ScrollEvent, SharedString, Size,
        StatefulInteractiveElement, Styled, Task, Window, WindowHandle, canvas, div, point, prelude::FluentBuilder, px,
        size,
    },
    soft::soft,
    style::Style,
};
use nd_adwaita::{Fades, Glyph, Grid, ease::OUT_QUAD, glyph, selection::Slide};
use nd_icons::Icon;

use self::carry::{Carry, Press, Targets};
use crate::{
    apps::{Apps, Entry, Offer},
    focus,
    icon::AppIcon,
    label::{self, Label},
    look::Look,
    menu::{self, Menu, Place, Row},
    model::{Desktop, Overview, Seen},
    parts::{self, Driver, Kind, Part, Stop},
    surface::{Role, Surface, SurfaceOptions, open_surface},
    words,
};

/// How long the fill under an item takes to come and go.
const FADE: f64 = 0.15;

/// How long the pointer is on an item before its name is there. The name of the next one is there at once.
const LABEL_WAITS: Duration = Duration::from_millis(300);

/// The group of an item and its face.
const PRESSED: &str = "item";

/// Something of the dash.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Item {
    /// An app, by its id.
    App(SharedString),
    /// The button of the app grid.
    Grid,
}

/// What is free above and below a menu that is as high as it can be.
const MENU_FREE: Pixels = px(12.);

/// What goes to its new place when the row changes.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Spot {
    App(SharedString),
    /// The line between the pinned apps and the others.
    Line,
    /// The dash's end.
    End,
}

/// Where things are in the dash's window, from its left edge.
#[derive(Clone, Copy)]
struct Layout {
    /// With the place that is open for a carried app.
    shape: Shape,
    /// The app that this place is before.
    gap: Option<usize>,
    grid: Grid,
    rtl: bool,
    scrolled: Pixels,
    /// How wide the dash is now, which is more or less than its shape while that changes.
    wide: Pixels,
    /// Its left edge. The window is wider, for one more app, so that it stays as it is while there is a place open.
    left: Pixels,
}

impl Layout {
    /// The same with a dash that is this wide on this output, in a window that is as far from both edges of it.
    fn wide(self, wide: Pixels, output: Pixels, window: &Window) -> Self {
        let window = window.viewport_size().width;
        let wide = self.grid.round(wide).min(window);
        // The compositor puts the dash on a whole pixel, and the window's middle is the output's.
        Self { wide, left: ((output - wide) / 2.).round() - (output - window) / 2., ..self }
    }

    /// The left edge of what is this far from where the reading begins, in something this wide.
    fn from(&self, start: Pixels, long: Pixels, within: Pixels) -> Pixels {
        if self.rtl { within - start - long } else { start }
    }

    fn list(&self) -> Pixels {
        self.left + self.from(self.shape.padding(), self.room(), self.wide)
    }

    /// The width of the apps that can be seen now.
    fn room(&self) -> Pixels {
        self.wide - (self.shape.size().width - self.shape.room())
    }

    fn button(&self) -> Pixels {
        let (tile, padding) = (self.shape.tile(), self.shape.padding());
        self.left + self.from(self.wide - padding - tile, tile, self.wide)
    }

    /// Something in the list that begins this far into it, from the list's edge.
    fn in_list(&self, start: Pixels, long: Pixels) -> Pixels {
        self.from(self.grid.round(start - self.scrolled), long, self.room())
    }

    /// How far into the list an app is.
    fn start(&self, index: usize) -> Pixels {
        self.shape.app(index + usize::from(self.gap.is_some_and(|gap| gap <= index)))
    }

    fn app(&self, index: usize) -> Pixels {
        self.list() + self.in_list(self.start(index), self.shape.tile())
    }

    /// The icon of an app.
    fn icon(&self, index: usize) -> Bounds<Pixels> {
        let (icon, inset) = (self.shape.icon(), (self.shape.tile() - self.shape.icon()) / 2.);
        let corner = point(self.app(index) + inset, self.shape.padding() + inset);
        Bounds { origin: corner, size: size(icon, icon) }
    }

    /// Over how much of the list's left and right end the apps fade out.
    fn fades(&self) -> [Pixels; 2] {
        let [start, end] = self.shape.fades(self.scrolled).map(|fade| self.grid.round(fade));
        if self.rtl { [end, start] } else { [start, end] }
    }
}

/// What an item shows.
struct Face {
    /// For a screen reader.
    name: SharedString,
    icon: Rc<dyn Fn() -> AnyElement>,
    /// Whether it has the dot of an app that runs.
    runs: bool,
}

/// Something was typed while the dash had the keyboard, which it has let go of.
pub struct Typed(pub String);

impl EventEmitter<Typed> for Dash {}

/// Tab goes on past the last item, or back past the first one.
pub struct Past {
    /// Past the first item.
    pub back: bool,
}

impl EventEmitter<Past> for Dash {}

/// The dash of a display.
pub struct Dash {
    display: DisplayId,
    seen: Seen,
    desktop: Entity<Desktop>,
    apps: Entity<Apps>,
    /// The largest size of an icon the user wants.
    largest: Option<u32>,
    /// Its items in the reading direction, and the focus of each.
    items: Vec<Item>,
    focus: HashMap<Item, FocusHandle>,
    /// Whether it has the keyboard.
    keyboard: bool,
    hovered: Option<Item>,
    /// The fill under the item in use: which it was last, how much of it there is, and its way to the next.
    under: Option<Item>,
    fill: Fades<()>,
    slide: Slide,
    /// The way of the apps to their places, and the size of the icons they have on it.
    glide: Glide<Spot>,
    icon: Pixels,
    press: Option<Press>,
    carry: Option<Carry>,
    /// What the compositor knows of the picture: the dash in it, and where a carried app can be let go.
    cut: Option<(Bounds<Pixels>, Targets)>,
    /// How far the apps are scrolled in the reading direction.
    scrolled: Pixels,
    surface: Option<Surface>,
    /// The app whose menu is open.
    menu: Option<(Item, WindowHandle<Menu>)>,
    /// Where its tile was when that opened, and whether it was pinned.
    menu_at: Option<(Bounds<Pixels>, bool)>,
    names: Names,
}

/// The name of the item in use, over it.
#[derive(Default)]
struct Names {
    popup: Option<WindowHandle<Label>>,
    /// The item whose name is there or comes, where that is, and how far the apps were scrolled.
    of: Option<(Item, Pixels, Pixels)>,
    comes: Option<Task<()>>,
    /// When the last one went.
    went: Option<Instant>,
}

/// Opens the dash of a display.
pub fn open(
    display: DisplayId,
    desktop: Entity<Desktop>,
    apps: Entity<Apps>,
    largest: Option<u32>,
    cx: &mut App,
) -> anyhow::Result<Entity<Dash>> {
    let dash = cx.new(|cx| Dash::new(display, desktop, apps, largest, cx));
    let first = dash.read(cx).window_size(Grid::new(1.), cx);
    let options = SurfaceOptions { role: Role::Dash, name: "".into(), display: Some(display), size: first };
    let view = dash.clone();
    let surface = open_surface(cx, options, |_, _| {}, move |_, _| view)?;
    dash.update(cx, |dash, _| dash.surface = Some(surface));
    Ok(dash)
}

impl Dash {
    fn new(
        display: DisplayId,
        desktop: Entity<Desktop>,
        apps: Entity<Apps>,
        largest: Option<u32>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&desktop, |dash: &mut Self, desktop, cx| {
            let seen = desktop.read(cx).seen(dash.display, cx);
            if seen != dash.seen {
                dash.seen = seen;
                dash.refresh(cx);
            }
        })
        .detach();
        cx.observe(&apps, |dash, _, cx| dash.refresh(cx)).detach();
        let mut dash = Self {
            display,
            seen: desktop.read(cx).seen(display, cx),
            desktop,
            apps,
            largest,
            items: Vec::new(),
            focus: HashMap::new(),
            keyboard: false,
            hovered: None,
            under: None,
            fill: Fades::default(),
            slide: Slide::default(),
            glide: Glide::default(),
            icon: px(0.),
            press: None,
            carry: None,
            cut: None,
            scrolled: px(0.),
            surface: None,
            menu: None,
            menu_at: None,
            names: Names::default(),
        };
        dash.know(cx);
        dash
    }

    /// Has icons of another size at most, and room for those of the style.
    pub fn set_largest(&mut self, largest: Option<u32>, cx: &mut Context<Self>) {
        self.largest = largest;
        self.refresh(cx);
    }

    /// Takes the keyboard and begins at the first item, or at the last one. Escape lets go of it.
    pub fn take_keyboard(&mut self, at_last: bool, cx: &mut Context<Self>) {
        let item = self.end(at_last).cloned();
        let (Some(item), Some(surface)) = (item, self.surface.clone()) else { return };
        self.set_keyboard(true, cx);
        cx.defer(move |cx| {
            if let Err(error) = surface.window().update(cx, |_, window, cx| window.focus(&item, cx)) {
                tracing::debug!("the dash went before it had the keyboard: {error}");
            }
        });
    }

    /// The search entry has it then, unless another dash has asked for it.
    pub fn let_go_of_keyboard(&mut self, cx: &mut Context<Self>) {
        self.set_keyboard(false, cx);
    }

    /// The focus of the first item, or of the last one.
    fn end(&self, last: bool) -> Option<&FocusHandle> {
        let item = if last { self.items.last() } else { self.items.first() };
        self.focus.get(item?)
    }

    fn set_keyboard(&mut self, on: bool, cx: &mut Context<Self>) {
        if let Some(surface) = &self.surface {
            surface.set_keyboard(on);
        }
        self.keyboard = on;
        cx.notify();
    }

    fn shape(&self, grid: Grid, cx: &App) -> Shape {
        let (width, height) = self.seen.size;
        Shape::new(grid, self.apps.read(cx).counts(), size(px(width as f32), px(height as f32)), self.largest)
    }

    /// Where everything is, or will be when it has come to rest.
    fn layout(&self, window: &Window, cx: &App) -> Layout {
        self.layout_with(self.carry.as_ref().and_then(Carry::gap), window, cx)
    }

    /// The same with this place open.
    fn layout_with(&self, gap: Option<usize>, window: &Window, cx: &App) -> Layout {
        let style = Look::of(cx).overview.on(window);
        let grid = style.shell.look.grid;
        let shape = self.shape(grid, cx);
        let shape = if gap.is_some() { one_more(shape) } else { shape };
        let wide = shape.size().width;
        let scrolled = self.scrolled.min(shape.overflow());
        let rest = Layout { shape, gap, grid, rtl: style.is_rtl(), scrolled, wide, left: px(0.) };
        rest.wide(wide, px(self.seen.size.0 as f32), window)
    }

    /// The size of the window: that of the dash with one more app, as far from both edges of the output.
    fn window_size(&self, grid: Grid, cx: &App) -> Size<Pixels> {
        let Size { width, height } = one_more(self.shape(grid, cx)).size();
        let beside = ((px(self.seen.size.0 as f32) - width) / 2.).floor();
        size(px(self.seen.size.0 as f32) - beside * 2., height)
    }

    /// Has a focus for each item and for no other. Returns those of items that went, each with that of the next item,
    /// which has its place now.
    fn know(&mut self, cx: &mut Context<Self>) -> Vec<[FocusHandle; 2]> {
        let apps = self.apps.read(cx).entries().iter().map(|entry| Item::App(entry.id.clone()));
        let items = apps.chain([Item::Grid]).collect();
        let (before, mut gone) = (std::mem::replace(&mut self.items, items), std::mem::take(&mut self.focus));
        for item in &self.items {
            let handle = gone.remove(item).unwrap_or_else(|| cx.focus_handle().tab_stop(true));
            self.focus.insert(item.clone(), handle);
        }
        self.hovered.take_if(|item| !self.focus.contains_key(item));
        // The button is last and never goes.
        let next = |from: usize| before[from..].iter().find_map(|item| self.focus.get(item)).cloned();
        before.iter().enumerate().filter_map(|(i, item)| Some([gone.remove(item)?, next(i)?])).collect()
    }

    /// Follows the desktop and the apps, with a surface as large as they need.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let gone = self.know(cx);
        cx.notify();
        // The compositor takes the keyboard from it when the overview closes.
        if self.seen.overview == Overview::Closed {
            self.forget_names(cx);
            if self.keyboard {
                self.set_keyboard(false, cx);
            }
        }
        // A menu hangs from the place that its tile had, and the compositor moves no popup that is open. What it
        // offers for the pin is of when it opened, too.
        let moves = matches!(&self.menu, Some((Item::App(id), _)) if self.menu_at != self.tile_of(id, cx));
        if let Some((_, menu)) = self.menu.take_if(|_| moves) {
            cx.defer(move |cx| {
                if let Err(error) = menu.update(cx, |_, window, _| window.remove_window()) {
                    tracing::debug!("the menu went before it was closed: {error}");
                }
            });
        }
        let Some(surface) = self.surface.clone() else { return };
        // The scale is the window's, which can not be read while a window is what called this.
        let dash = cx.weak_entity();
        cx.defer(move |cx| {
            let done = surface.window().update(cx, |_, window, cx| {
                dash.update(cx, |dash, cx| {
                    if let Some([_, next]) = gone.iter().find(|[gone, _]| gone.is_focused(window)) {
                        window.focus(next, cx);
                        dash.reveal(window, cx);
                    }
                    let wanted = dash.window_size(Grid::of(window), cx);
                    if surface.fit(window, wanted) {
                        dash.forget_names(cx);
                    }
                })
            });
            if let Err(error) = done.and_then(|done| done) {
                tracing::debug!("the dash went with its display: {error}");
            }
        });
    }

    /// Does what a click on the item does. With `another` it opens one more window of the app.
    fn press(&self, item: &Item, another: bool, cx: &mut App) {
        match item {
            Item::App(id) => {
                let from = self.surface.as_ref().map(Surface::wayland);
                self.apps.update(cx, |apps, cx| apps.press(id, another, self.display, from, cx));
            }
            Item::Grid => {
                let desktop = self.desktop.read(cx);
                desktop.show(if desktop.overview == Overview::Apps { Overview::Windows } else { Overview::Apps });
            }
        }
    }

    fn key(&mut self, event: &KeyDownEvent, rtl: bool, window: &mut Window, cx: &mut Context<Self>) {
        let modifiers = event.keystroke.modifiers;
        let back = modifiers.shift;
        let past = event.keystroke.key == "tab" && self.end(!back).is_some_and(|end| end.is_focused(window));
        // Space presses the item.
        let commands = modifiers.control || modifiers.alt || modifiers.platform;
        let typed = event.keystroke.key_char.clone().filter(|text| !commands && !text.trim().is_empty());
        if event.keystroke.key == "escape" {
            self.set_keyboard(false, cx);
        } else if past {
            cx.emit(Past { back });
        } else if let Some(onwards) = moves(event, rtl) {
            if let Some(Item::App(id)) = self.in_use(window) {
                self.apps.update(cx, |apps, cx| apps.step(&id, onwards, cx));
            }
        } else if let Some(text) = typed {
            self.set_keyboard(false, cx);
            cx.emit(Typed(text));
        } else if event.keystroke.key == "menu" || event.keystroke.key == "f10" && modifiers.shift {
            if let Some(Item::App(id)) = self.in_use(window) {
                self.open_menu(&id, true, window, cx);
            }
        } else if !focus::step(event, rtl, window, cx) {
            return;
        }
        self.reveal(window, cx);
        cx.stop_propagation();
        cx.notify();
    }

    /// Scrolls to the app that has the focus.
    fn reveal(&mut self, window: &Window, cx: &App) {
        let shape = self.shape(Grid::of(window), cx);
        let focused = self.items.iter().position(|item| self.focus.get(item).is_some_and(|h| h.is_focused(window)));
        if let Some(index) = focused.filter(|index| *index < shape.count()) {
            self.scrolled = shape.reveal(index, self.scrolled);
        }
    }

    fn scroll(&mut self, event: &ScrollEvent, rtl: bool, window: &Window, cx: &mut Context<Self>) {
        let shape = self.layout(window, cx).shape;
        let line = shape.tile();
        // A wheel that turns down goes on in the list, whichever way that is. Fingers move what is under them.
        let by = match event.delta {
            ScrollDelta::Lines(lines) => line * (lines.y + if rtl { -lines.x } else { lines.x }),
            ScrollDelta::Pixels(pixels) => pixels.y + if rtl { -pixels.x } else { pixels.x },
        };
        let to = (self.scrolled - by).clamp(px(0.), shape.overflow());
        if to != self.scrolled {
            self.scrolled = to;
            cx.notify();
        }
    }

    /// The tile of an app from the middle of the display, at the scale of one, and whether it is pinned.
    fn tile_of(&self, id: &str, cx: &App) -> Option<(Bounds<Pixels>, bool)> {
        let entries = self.apps.read(cx).entries();
        let index = entries.iter().position(|entry| entry.id == *id)?;
        let shape = self.shape(Grid::new(1.), cx);
        let left = shape.app(index) - shape.size().width / 2.;
        let tile = Bounds::new(point(left, px(0.)), size(shape.tile(), shape.size().height));
        Some((tile, entries[index].pinned))
    }

    /// Opens the menu of an app over its tile.
    fn open_menu(&mut self, id: &SharedString, by_key: bool, window: &Window, cx: &mut Context<Self>) {
        let layout = self.layout(window, cx);
        let shape = layout.shape;
        let sections = self.apps.read(cx).offers(id, cx);
        let index = self.apps.read(cx).entries().iter().position(|entry| entry.id == *id);
        let Some(index) = index else { return };
        let row = |(label, offer): (SharedString, Offer)| {
            let (apps, id) = (self.apps.clone(), id.clone());
            let from = self.surface.as_ref().map(|surface| surface.wayland().clone());
            Row::new(label, move |cx| apps.update(cx, |apps, cx| apps.take_from(&id, &offer, from.as_ref(), cx)))
        };
        let sections = sections.into_iter().map(|section| section.into_iter().map(row).collect()).collect();
        let screen = px(self.seen.size.1 as f32);
        let place = Place {
            parent: window.window_handle(),
            over: Bounds::new(point(layout.app(index), px(0.)), size(shape.tile(), shape.size().height)),
            // Between the dash and the search entry, which is as far from the bar as the dash from the edge.
            room: Box::new(move |style| {
                screen - style.bar_height() - style.entry_size().height - shape.size().height - MENU_FREE * 4.
            }),
        };
        let name = self.apps.read(cx).entries()[index].name.clone();
        match menu::open(place, name, sections, |look| &look.overview, by_key, window, cx) {
            Ok(opened) => {
                let item = Item::App(id.clone());
                if let Ok(view) = opened.entity(cx) {
                    let closed = opened;
                    cx.observe_release(&view, move |dash, _, cx| {
                        dash.menu.take_if(|(_, menu)| *menu == closed);
                        cx.notify();
                    })
                    .detach();
                }
                self.menu = Some((item, opened));
                self.menu_at = self.tile_of(id, cx);
                cx.notify();
            }
            Err(error) => tracing::error!("no menu: {error:#}"),
        }
    }

    /// The item that shows that it is in use: the one with an open menu, else the focused one while the dash has the
    /// keyboard, else the one under the pointer.
    fn in_use(&self, window: &Window) -> Option<Item> {
        if let Some((item, _)) = &self.menu {
            return Some(item.clone());
        }
        if self.carry.is_some() {
            return self.below_hand();
        }
        if self.keyboard {
            let focused = self.focus.iter().find(|(_, handle)| handle.is_focused(window));
            return focused.map(|(item, _)| item.clone());
        }
        // GPUI takes the pointer for where it was last, also when it has left the window.
        self.hovered.clone().filter(|_| window.is_window_hovered())
    }

    /// Sees to it that the name of the item in use is over it, after a while.
    fn name_item(&mut self, window: &Window, cx: &mut Context<Self>) {
        let open = self.menu.is_none() && self.seen.overview != Overview::Closed;
        let layout = self.layout(window, cx);
        let of = self.in_use(window).filter(|_| open);
        let of = of.and_then(|item| self.left(&item, &layout, cx).map(|left| (item, left, self.scrolled)));
        let names = &mut self.names;
        if names.of == of {
            return;
        }
        let stays = match (&names.of, &of) {
            (Some((.., before)), Some((.., now))) => before == now,
            _ => true,
        };
        let near = names.popup.is_some() || names.went.is_some_and(|went| went.elapsed() < LABEL_WAITS);
        let waits = !(self.keyboard || self.carry.is_some() || of.is_none() || near && stays);
        names.of = of;
        if waits && names.popup.is_some() {
            self.show_name(None, window, cx);
        }
        self.names.comes = Some(cx.spawn_in(window, async move |dash, cx| {
            if waits {
                cx.background_executor().timer(LABEL_WAITS).await;
            }
            let told = dash.update_in(cx, |dash, window, cx| {
                let said = dash.said(window, cx);
                dash.show_name(said, window, cx);
            });
            if let Err(error) = told {
                tracing::debug!("the dash went before a name was over it: {error}");
            }
        }));
    }

    /// The left edge of an item.
    fn left(&self, item: &Item, layout: &Layout, cx: &App) -> Option<Pixels> {
        match item {
            Item::Grid => Some(layout.button()),
            Item::App(id) => {
                let index = self.apps.read(cx).entries().iter().position(|entry| entry.id == *id)?;
                Some(layout.app(index))
            }
        }
    }

    /// The name of the item in use and where the item is.
    fn said(&self, window: &Window, cx: &App) -> Option<label::Said> {
        let (item, ..) = self.names.of.as_ref()?;
        let layout = self.layout(window, cx);
        let left = self.left(item, &layout, cx)?;
        let name = match item {
            Item::Grid if self.carry.is_some() => words::UNPIN.into(),
            Item::Grid => words::APPS.into(),
            Item::App(id) => self.apps.read(cx).entries().iter().find(|entry| entry.id == *id)?.name.clone(),
        };
        Some((name, Bounds::new(point(left, px(0.)), size(layout.shape.tile(), layout.shape.size().height))))
    }

    fn show_name(&mut self, said: Option<label::Said>, window: &Window, cx: &mut Context<Self>) {
        let before = self.names.popup.take();
        let Some(said) = said else {
            if let Some(popup) = before {
                self.names.went = Some(Instant::now());
                cx.defer(move |cx| close(&popup, cx));
            }
            return;
        };
        let style = Look::of(cx).overview.on(window);
        let drawn = move |cx: &mut App| before.iter().for_each(|popup| close(popup, cx));
        match label::open(window.window_handle(), said, style, window, cx, drawn) {
            Ok(popup) => self.names.popup = Some(popup),
            Err(error) => tracing::error!("no name: {error:#}"),
        }
    }

    fn forget_names(&mut self, cx: &mut Context<Self>) {
        if let Some(popup) = std::mem::take(&mut self.names).popup {
            cx.defer(move |cx| close(&popup, cx));
        }
        cx.notify();
    }

    /// The fill under the item in use. It goes from one to the next, and appears where nothing was in use.
    fn highlight(
        &mut self,
        style: &Style,
        place: impl Fn(&Item) -> Option<Bounds<Pixels>>,
        window: &Window,
    ) -> Option<(Bounds<Pixels>, f32)> {
        let now = self.in_use(window);
        let before = self.under.take();
        self.under = now.clone().or_else(|| before.clone());
        let bounds = place(self.under.as_ref()?)?;
        let time = style.time();
        let full = Hsla { a: 1., ..Hsla::default() };
        let to = if now.is_some() { full } else { Hsla { a: 0., ..full } };
        let (fill, fades) = self.fill.sample((), to, time.unwrap_or(0.), time.map_or(0., |_| FADE), OUT_QUAD);
        let travels = before.is_some() && before != self.under;
        let bounds = self.slide.sample(bounds, time.unwrap_or(0.), time.is_none(), travels);
        if fades || self.slide.moving(time.unwrap_or(0.)) {
            window.request_animation_frame();
        } else if now.is_none() {
            (self.under, self.slide) = (None, Slide::default());
        }
        Some((bounds, fill.a))
    }

    /// The app of an item, which has a menu and can be carried.
    fn app_of(&self, item: &Item) -> Option<SharedString> {
        match item {
            Item::App(id) => Some(id.clone()),
            Item::Grid => None,
        }
    }

    fn item(
        &self,
        item: Item,
        face: Face,
        style: &Style,
        (shape, fades): (&Shape, [Pixels; 2]),
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let ring = self.keyboard && self.focus.get(&item).is_some_and(|handle| handle.is_focused(window));
        let press = |another: bool| {
            let item = item.clone();
            cx.listener(move |dash: &mut Self, event: &ClickEvent, _, cx| {
                if dash.keyboard && !matches!(event, ClickEvent::Keyboard(_)) {
                    dash.set_keyboard(false, cx);
                }
                dash.press(&item, another || event.modifiers().control, cx);
            })
        };
        let (click, middle) = (press(false), press(true));
        let ink = style.shell.text;
        let hovered = item.clone();
        let button = div()
            .id(match &item {
                Item::App(id) => id.clone(),
                Item::Grid => "apps/".into(),
            })
            .role(Name::Button)
            .aria_label(face.name)
            .when_some(self.focus.get(&item), |button, handle| button.track_focus(handle))
            .size(shape.tile())
            .cursor_default()
            .group(PRESSED)
            .on_hover(cx.listener(move |dash, on: &bool, _, cx| {
                match on {
                    true => dash.hovered = Some(hovered.clone()),
                    false => drop(dash.hovered.take_if(|item| *item == hovered)),
                }
                // Items also go from under the pointer while it carries one, which shows nothing.
                if dash.carry.is_none() {
                    cx.notify();
                }
            }))
            .on_click(click)
            .when_some(self.app_of(&item), |button, id| {
                let pressed = id.clone();
                let press = cx.listener(move |dash, event: &MouseDownEvent, _, _| {
                    dash.press = Some(Press { id: pressed.clone(), at: event.position });
                });
                let menu = cx.listener(move |dash, _, window, cx| dash.open_menu(&id, false, window, cx));
                button.on_mouse_down(MouseButton::Left, press).on_mouse_down(MouseButton::Right, menu)
            })
            .on_aux_click(move |event, window, cx| {
                if event.is_middle_click() {
                    middle(event, window, cx);
                }
            });
        let (style, shape) = (style.clone(), *shape);
        button.child(soft(fades, move || {
            let item = style.dash_item(div().id("face"), &shape, (face.icon)(), face.runs, ring);
            item.group_active(PRESSED, move |item| item.bg(ink.opacity(0.05))).into_any_element()
        }))
    }

    fn app(
        &self,
        entry: &Entry,
        style: &Style,
        (shape, fades): (&Shape, [Pixels; 2]),
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let name = words::app(&entry.name, entry.windows.len());
        let icon = AppIcon::new(&entry.icon, shape.icon(), window, cx);
        let icon = Rc::new(move || icon.draw().into_any_element());
        let face = Face { name, icon, runs: !entry.windows.is_empty() };
        self.item(Item::App(entry.id.clone()), face, style, (shape, fades), window, cx)
    }
}

/// The same dash with a place for one more.
fn one_more(shape: Shape) -> Shape {
    let [pinned, running] = shape.counts();
    shape.with([pinned + 1, running])
}

fn close(label: &WindowHandle<Label>, cx: &mut App) {
    if let Err(error) = label.update(cx, |_, window, _| window.remove_window()) {
        tracing::debug!("the name went before: {error}");
    }
}

/// Whether a key moves the item with the focus, and then whether onwards.
fn moves(event: &KeyDownEvent, rtl: bool) -> Option<bool> {
    let modifiers = event.keystroke.modifiers;
    let onwards = match event.keystroke.key.as_str() {
        "right" => !rtl,
        "left" => rtl,
        _ => return None,
    };
    (modifiers.alt && !modifiers.control && !modifiers.platform).then_some(onwards)
}

impl Dash {
    /// Hears of the pointer also beside the dash, where a quick hand is by the time it has gone far enough.
    fn hand(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let dash = cx.entity();
        canvas(
            |_, _, _| (),
            move |_, (), window, _| {
                let pulled = dash.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, _, window, cx| {
                    if event.pressed_button == Some(MouseButton::Left) {
                        pulled.update(cx, |dash, cx| dash.pull(event.position, window, cx));
                    }
                });
                window.on_mouse_event(move |_: &MouseUpEvent, _, _, cx| dash.update(cx, |dash, _| dash.press = None));
            },
        )
        .absolute()
        .size_0()
    }

    /// Tells the compositor how much of the picture is the dash and where a carried app can be let go in it, with the
    /// commit that this frame ends with.
    fn cut(&mut self, frame: Bounds<Pixels>, targets: Targets) {
        let cut = Some((frame, targets));
        let Some(surface) = self.surface.as_ref().filter(|_| self.cut != cut) else { return };
        let role = surface.role();
        parts::set(role, &[Part::new(Kind::Frame, Driver::Track, Size::default(), vec![(0, Stop::picture(frame))])]);
        role.clear_drop_targets();
        for (target, Bounds { origin, size }) in cut.iter().flat_map(|(_, targets)| targets) {
            let [x, y, width, height] = [origin.x, origin.y, size.width, size.height].map(f64::from);
            role.add_drop_target(*target, x, y, width, height);
        }
        self.cut = cut;
    }
}

impl Render for Dash {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let style = Look::of(cx).overview.on(window);
        let grid = style.shell.look.grid;
        let rest = self.layout(window, cx);
        let scrolls = self.scroll_below_hand(&rest, window, cx);
        self.tell_home(window, cx);
        self.scrolled = self.scrolled.min(rest.shape.overflow());
        let shape = rest.shape;
        let entries = self.apps.read(cx).entries().to_vec();
        if std::mem::replace(&mut self.icon, shape.icon()) != shape.icon() {
            self.glide = Glide::default();
        }
        self.glide.keep(|spot| match spot {
            Spot::App(id) => entries.iter().any(|entry| entry.id == *id),
            Spot::Line => shape.line().is_some(),
            Spot::End => true,
        });
        let now = style.time().filter(|_| self.seen.overview != Overview::Closed);
        let wide = self.glide.sample(Spot::End, shape.size().width, now);
        let layout = Layout { scrolled: self.scrolled, ..rest }.wide(wide, px(self.seen.size.0 as f32), window);
        let apps: Vec<_> = entries
            .iter()
            .enumerate()
            .map(|(index, entry)| {
                let start = self.glide.sample(Spot::App(entry.id.clone()), rest.start(index), now);
                layout.in_list(start, shape.tile())
            })
            .collect();
        let line = shape.line().map(|start| self.glide.sample(Spot::Line, start, now));
        if scrolls || now.is_some_and(|now| self.glide.moving(now)) {
            window.request_animation_frame();
        }
        let (rtl, tile, top, list, button) =
            (layout.rtl, shape.tile(), shape.padding(), layout.list(), layout.button());

        let place = |item: &Item| {
            let x = match item {
                Item::Grid => button,
                Item::App(id) => list + apps[entries.iter().position(|entry| entry.id == *id)?],
            };
            Some(Bounds::new(point(x, top), size(tile, tile)))
        };
        let highlight = self.highlight(&style, place, window);
        self.name_item(window, cx);
        let on_button = self.under == Some(Item::Grid);
        let fades = layout.fades();
        let highlight = highlight.map(|(bounds, share)| {
            let (style, corner) = (style.clone(), if on_button { point(px(0.), px(0.)) } else { point(list, top) });
            let fades = if on_button { [px(0.); 2] } else { fades };
            let at = bounds.origin - corner;
            let fill = move || style.dash_highlight(share).size_full().into_any_element();
            let place = div().absolute().left(at.x).top(at.y).w(bounds.size.width).h(bounds.size.height);
            place.child(soft(fades, fill))
        });
        let (behind, among) = if on_button { (highlight, None) } else { (None, highlight) };
        let tiles = entries.iter().enumerate().map(|(index, entry)| {
            let app = self.app(entry, &style, (&shape, fades), window, cx);
            let there = self.carry.as_ref().map_or(1., |carry| carry.leaves(&entry.id));
            div().absolute().left(apps[index]).opacity(there).child(app)
        });
        let line = line.map(|start| {
            let (style, long, high) = (style.clone(), grid.hair(), shape.icon() * 0.75);
            let place = div().absolute().left(layout.in_list(start, long)).top((tile - high) / 2.);
            place.child(soft(fades, move || style.dash_line(&shape).into_any_element()))
        });
        let open = self.seen.overview == Overview::Apps;
        let (side, ink) = (shape.icon(), style.shell.text);
        let icon =
            move || glyph(Glyph::symbolic(Icon::Menu, "view-app-grid-symbolic"), side, ink, nd_adwaita::button::STROKE);
        let face = Face { name: words::APPS.into(), icon: Rc::new(icon), runs: false };
        let grid_button = self.item(Item::Grid, face, &style, (&shape, [px(0.); 2]), window, cx);
        div()
            .id("dash")
            .role(Name::Toolbar)
            .aria_label(words::DASH)
            .relative()
            .size_full()
            .on_key_down(cx.listener(move |dash, event, window, cx| dash.key(event, rtl, window, cx)))
            .on_scroll(cx.listener(move |dash, event, window, cx| dash.scroll(event, rtl, window, cx)))
            .children(behind)
            .child(
                div()
                    .absolute()
                    .left(list)
                    .top(top)
                    .w(layout.room())
                    .h(tile)
                    .overflow_hidden()
                    .children(among)
                    .children(tiles)
                    .children(line),
            )
            .child(
                div()
                    .absolute()
                    .left(button)
                    .top(top)
                    .rounded(px(16.))
                    .when(open, |button| button.bg(style.shell.text.opacity(0.1)))
                    .child(grid_button),
            )
            .child(self.hand(cx))
            .child({
                let (dash, high) = (cx.entity(), shape.size().height);
                let frame = Bounds { origin: point(layout.left, px(0.)), size: size(layout.wide, high) };
                let targets = self.targets(&layout, high, window.viewport_size().width, cx);
                canvas(|_, _, _| (), move |_, (), _, cx| dash.update(cx, |dash, _| dash.cut(frame, targets)))
                    .absolute()
                    .size_0()
            })
    }
}
