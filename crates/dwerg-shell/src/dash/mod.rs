//! The dash: the pinned apps, those that run, and the button of the app grid.

use std::{collections::HashMap, rc::Rc};

use dwerg_ui::{
    dash::Dash as Shape,
    gpui::{
        AnyElement, App, AppContext, Bounds, ClickEvent, Context, DisplayId, Entity, FocusHandle, Hsla,
        InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Pixels, Render, Role as Name, ScrollDelta,
        ScrollEvent, SharedString, Size, StatefulInteractiveElement, Styled, Window, div, point,
        prelude::FluentBuilder, px, size,
    },
    soft::soft,
    style::Style,
};
use nd_adwaita::{Fades, Glyph, Grid, ease::OUT_QUAD, glyph, selection::Slide};
use nd_icons::Icon;

use crate::{
    apps::{Apps, Entry},
    focus,
    icon::AppIcon,
    look::Look,
    model::{Desktop, Overview},
    surface::{Role, Surface, SurfaceOptions, open_surface},
};

/// How long the fill under an item takes to come and go.
const FADE: f64 = 0.15;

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

/// What an item shows.
struct Face {
    /// For a screen reader.
    name: SharedString,
    icon: Rc<dyn Fn() -> AnyElement>,
    /// Whether it has the dot of an app that runs.
    runs: bool,
}

/// The dash of a display.
pub struct Dash {
    display: DisplayId,
    desktop: Entity<Desktop>,
    apps: Entity<Apps>,
    /// The largest size of an icon the user wants.
    largest: Option<u32>,
    focus: HashMap<Item, FocusHandle>,
    /// Whether it has the keyboard.
    keyboard: bool,
    hovered: Option<Item>,
    /// The fill under the item in use: which it was last, how much of it there is, and its way to the next.
    under: Option<Item>,
    fill: Fades<()>,
    slide: Slide,
    /// How far the apps are scrolled in the reading direction.
    scrolled: Pixels,
    surface: Option<Surface>,
    /// The size asked for last.
    asked: Size<Pixels>,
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
    let first = dash.read(cx).shape(Grid::new(1.), cx).size();
    let options = SurfaceOptions { role: Role::Dash, name: "", display: Some(display), size: first };
    let view = dash.clone();
    let surface = open_surface(cx, options, |_, _| {}, move |_, _| view)?;
    dash.update(cx, |dash, _| (dash.surface, dash.asked) = (Some(surface), first));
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
        cx.observe(&desktop, |dash, _, cx| dash.refresh(cx)).detach();
        cx.observe(&apps, |dash, _, cx| dash.refresh(cx)).detach();
        let mut dash = Self {
            display,
            desktop,
            apps,
            largest,
            focus: HashMap::new(),
            keyboard: false,
            hovered: None,
            under: None,
            fill: Fades::default(),
            slide: Slide::default(),
            scrolled: px(0.),
            surface: None,
            asked: Size::default(),
        };
        dash.know(cx);
        dash
    }

    /// The display it is on.
    pub fn display(&self) -> DisplayId {
        self.display
    }

    /// Takes it off its display.
    pub fn remove(&mut self, cx: &mut App) {
        let Some(surface) = self.surface.take() else { return };
        if let Err(error) = surface.window().update(cx, |_, window, _| window.remove_window()) {
            tracing::debug!("the dash went with its display: {error}");
        }
    }

    /// Takes the keyboard and begins at the first item. Escape lets go of it.
    pub fn take_keyboard(&mut self, cx: &mut Context<Self>) {
        let first = self.items(cx).next().and_then(|item| self.focus.get(&item)).cloned();
        let (Some(first), Some(surface)) = (first, self.surface.clone()) else { return };
        self.set_keyboard(true, cx);
        cx.defer(move |cx| {
            if let Err(error) = surface.window().update(cx, |_, window, cx| window.focus(&first, cx)) {
                tracing::debug!("the dash went before it had the keyboard: {error}");
            }
        });
    }

    fn set_keyboard(&mut self, on: bool, cx: &mut Context<Self>) {
        if let Some(surface) = &self.surface {
            surface.set_keyboard(on);
        }
        self.keyboard = on;
        cx.notify();
    }

    /// Its items in the reading direction.
    fn items(&self, cx: &App) -> impl Iterator<Item = Item> + use<> {
        let apps: Vec<_> = self.apps.read(cx).entries().iter().map(|entry| Item::App(entry.id.clone())).collect();
        apps.into_iter().chain([Item::Grid])
    }

    fn shape(&self, grid: Grid, cx: &App) -> Shape {
        let output = self.desktop.read(cx).output(self.display, cx).map(|(_, output)| output.size);
        // It is told before the dash is made, and the dash goes with it.
        let (width, height) = output.unwrap_or_default();
        Shape::new(grid, self.apps.read(cx).counts(), size(px(width as f32), px(height as f32)), self.largest)
    }

    /// Has a focus for each item and for no other.
    fn know(&mut self, cx: &mut Context<Self>) {
        let mut before = std::mem::take(&mut self.focus);
        for item in self.items(cx) {
            let handle = before.remove(&item).unwrap_or_else(|| cx.focus_handle().tab_stop(true));
            self.focus.insert(item, handle);
        }
        self.hovered.take_if(|item| !self.focus.contains_key(item));
    }

    /// Follows the desktop and the apps, with a surface as large as they need.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.know(cx);
        cx.notify();
        // The compositor takes the keyboard from it when the overview closes.
        if self.keyboard && self.desktop.read(cx).overview == Overview::Closed {
            self.set_keyboard(false, cx);
        }
        let Some(surface) = self.surface.clone() else { return };
        // The scale is the window's, which can not be read while a window is what called this.
        let dash = cx.weak_entity();
        cx.defer(move |cx| {
            let done = surface.window().update(cx, |_, window, cx| {
                dash.update(cx, |dash, cx| {
                    let shape = dash.shape(Grid::of(window), cx);
                    dash.scrolled = dash.scrolled.min(shape.overflow());
                    if dash.asked != shape.size() {
                        dash.asked = shape.size();
                        window.resize(dash.asked);
                    }
                })
            });
            if let Err(error) = done.and_then(|done| done) {
                tracing::debug!("the dash went with its display: {error}");
            }
        });
    }

    /// Does what a click on the item does. With `another` it opens one more window of the app.
    fn press(&self, item: &Item, another: bool, cx: &App) {
        match item {
            Item::App(id) => self.apps.read(cx).press(id, another, cx),
            Item::Grid => {
                let desktop = self.desktop.read(cx);
                desktop.show(if desktop.overview == Overview::Apps { Overview::Windows } else { Overview::Apps });
            }
        }
    }

    fn key(&mut self, event: &KeyDownEvent, rtl: bool, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "escape" {
            self.set_keyboard(false, cx);
        } else if !focus::step(event, rtl, window, cx) {
            return;
        }
        let shape = self.shape(Grid::of(window), cx);
        let focused = self.items(cx).position(|item| self.focus.get(&item).is_some_and(|h| h.is_focused(window)));
        if let Some(index) = focused.filter(|index| *index < shape.count()) {
            self.scrolled = shape.reveal(index, self.scrolled);
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn scroll(&mut self, event: &ScrollEvent, rtl: bool, window: &Window, cx: &mut Context<Self>) {
        let shape = self.shape(Grid::of(window), cx);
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

    /// The item that shows that it is in use: the focused one while the dash has the keyboard, else the one under the
    /// pointer.
    fn in_use(&self, window: &Window) -> Option<Item> {
        if self.keyboard {
            let focused = self.focus.iter().find(|(_, handle)| handle.is_focused(window));
            return focused.map(|(item, _)| item.clone());
        }
        // GPUI takes the pointer for where it was last, also when it has left the window.
        self.hovered.clone().filter(|_| window.is_window_hovered())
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
                cx.notify();
            }))
            .on_click(click)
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
        let name = match entry.windows.len() {
            0 => entry.name.clone(),
            1 => format!("{}, 1 window", entry.name).into(),
            more => format!("{}, {more} windows", entry.name).into(),
        };
        let icon = AppIcon::new(&entry.icon, shape.icon(), window, cx);
        let icon = Rc::new(move || icon.draw().into_any_element());
        let face = Face { name, icon, runs: !entry.windows.is_empty() };
        self.item(Item::App(entry.id.clone()), face, style, (shape, fades), window, cx)
    }
}

impl Render for Dash {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let style = Look::of(cx).overview.on(window);
        let grid = style.shell.look.grid;
        let shape = self.shape(grid, cx);
        let (rtl, whole, tile, room) = (style.is_rtl(), shape.size(), shape.tile(), shape.room());
        // Its window has another size than it for as long as the compositor has not answered.
        let left = grid.round((window.viewport_size().width - whole.width) / 2.);
        let top = shape.padding();
        let scrolled = self.scrolled;
        // The left edge of what is this far from where the reading begins, in something this wide.
        let from = move |start: Pixels, long: Pixels, within: Pixels| if rtl { within - start - long } else { start };
        let list = left + from(shape.padding(), room, whole.width);
        let app_left = move |index: usize| from(grid.round(shape.app(index) - scrolled), tile, room);
        let button = left + from(shape.button(), tile, whole.width);

        let entries = self.apps.read(cx).entries().to_vec();
        let place = |item: &Item| {
            let x = match item {
                Item::Grid => button,
                Item::App(id) => list + app_left(entries.iter().position(|entry| entry.id == *id)?),
            };
            Some(Bounds::new(point(x, top), size(tile, tile)))
        };
        let highlight = self.highlight(&style, place, window);
        let on_button = self.under == Some(Item::Grid);
        let [start, end] = shape.fades(scrolled).map(|fade| grid.round(fade));
        let fades = if rtl { [end, start] } else { [start, end] };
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
            div().absolute().left(app_left(index)).child(app)
        });
        let line = shape.line().map(|start| {
            let (style, long, high) = (style.clone(), grid.hair(), shape.icon() * 0.75);
            let place = div().absolute().left(from(grid.round(start - scrolled), long, room)).top((tile - high) / 2.);
            place.child(soft(fades, move || style.dash_line(&shape).into_any_element()))
        });
        let open = self.desktop.read(cx).overview == Overview::Apps;
        let (side, ink) = (shape.icon(), style.shell.text);
        let icon =
            move || glyph(Glyph::symbolic(Icon::Menu, "view-app-grid-symbolic"), side, ink, nd_adwaita::button::STROKE);
        let face = Face { name: "Apps".into(), icon: Rc::new(icon), runs: false };
        let apps = self.item(Item::Grid, face, &style, (&shape, [px(0.); 2]), window, cx);
        div()
            .id("dash")
            .role(Name::Toolbar)
            .aria_label("Dash")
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
                    .w(room)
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
                    .child(apps),
            )
    }
}
