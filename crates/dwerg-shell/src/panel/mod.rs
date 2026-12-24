//! The top bar.

mod items;
mod time;

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use dwerg_settings::Settings;
use dwerg_ui::{
    dots::Dots,
    gpui::{
        AnyElement, App, AppContext, ClickEvent, Context, DisplayId, Entity, FocusHandle, InteractiveElement,
        IntoElement, KeyDownEvent, ParentElement, Render, Role as Name, ScrollDelta, ScrollEvent, SharedString,
        StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px, size,
    },
    style::Style,
};
use nd_adwaita::{Fades, Glyph, ease::OUT_QUAD, fade::Held};
use nd_icons::Icon;

pub use items::{Item, Items};
pub use time::Clock;

use crate::{
    look::Look,
    model::{Desktop, Overview},
    surface::{Role, Surface, SurfaceOptions, open_surface},
};

/// How long a button takes to its new colour.
const FADE: f64 = 0.15;
/// The wheel goes one workspace further and then waits this long.
const STEP: Duration = Duration::from_millis(150);

/// The icons of the system's state, in their order, by their names in the icon theme.
pub struct Status {
    /// Each with what draws it where the theme lacks it.
    pub icons: Vec<Glyph>,
}

impl Default for Status {
    /// What is there without a service that says anything.
    fn default() -> Self {
        Self { icons: vec![Glyph::symbolic(Icon::Settings, "system-shutdown-symbolic")] }
    }
}

/// What every bar shows.
#[derive(Clone)]
pub struct Shown {
    /// The desktop.
    pub desktop: Entity<Desktop>,
    /// The time.
    pub clock: Entity<Clock>,
    /// The state of the system.
    pub status: Entity<Status>,
}

/// The bar of one display.
pub struct Panel {
    shown: Shown,
    /// Whether a connector is that of its display.
    is_here: Box<dyn Fn(&str) -> bool>,
    items: Items,
    fades: Fades<Item>,
    focus: HashMap<Item, FocusHandle>,
    /// Whether it has the keyboard.
    keyboard: bool,
    surface: Option<Surface>,
    stepped: Option<Instant>,
}

/// Opens the bar of a display.
pub fn open(display: DisplayId, shown: Shown, settings: &Settings, cx: &mut App) -> anyhow::Result<Entity<Panel>> {
    let height = Look::of(cx).desktop.bar_height();
    let options = SurfaceOptions { role: Role::Panel, name: "", display: Some(display), size: size(px(0.), height) };
    let items = Items::new(&settings.bar);
    let id = cx.find_display(display).and_then(|display| display.uuid().ok());
    // The compositor knows an output by its connector, GPUI makes its number from that.
    let is_here = move |name: &str| Some(uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_DNS, name.as_bytes())) == id;
    let panel = cx.new(|cx| Panel::new(shown, Box::new(is_here), items, cx));
    let view = panel.clone();
    let surface = open_surface(cx, options, |_, _| {}, move |_, _| view)?;
    panel.update(cx, |panel, _| panel.surface = Some(surface));
    Ok(panel)
}

impl Panel {
    fn new(shown: Shown, is_here: Box<dyn Fn(&str) -> bool>, items: Items, cx: &mut Context<Self>) -> Self {
        cx.observe(&shown.desktop, |_, _, cx| cx.notify()).detach();
        cx.observe(&shown.clock, |_, _, cx| cx.notify()).detach();
        cx.observe(&shown.status, |_, _, cx| cx.notify()).detach();
        let focus = items.all().map(|item| (item, cx.focus_handle().tab_stop(true))).collect();
        Self { shown, is_here, items, fades: Fades::default(), focus, keyboard: false, surface: None, stepped: None }
    }

    /// The compositor's number of its display, once that is known.
    fn output(&self, desktop: &Desktop) -> Option<u32> {
        desktop.outputs.iter().find(|(_, output)| (self.is_here)(&output.name)).map(|(id, _)| *id)
    }

    /// Takes the keyboard and begins at the first item. Escape and a click let go of it.
    pub fn take_keyboard(&mut self, cx: &mut Context<Self>) {
        let first = self.items.all().find_map(|item| self.focus.get(&item)).cloned();
        let (Some(first), Some(surface)) = (first, self.surface.clone()) else { return };
        self.set_keyboard(true, cx);
        cx.defer(move |cx| {
            let focused = surface.window().update(cx, |_, window, cx| window.focus(&first, cx));
            if let Err(error) = focused {
                tracing::debug!("the bar went before it had the keyboard: {error}");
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

    /// Does what a click on the item does.
    fn press(&self, item: Item, cx: &App) {
        let desktop = self.shown.desktop.read(cx);
        match item {
            Item::Workspaces => desktop.show(match desktop.overview {
                Overview::Closed => Overview::Windows,
                _ => Overview::Closed,
            }),
            Item::Clock => desktop.toggle("calendar"),
            Item::Input => desktop.next_layout(),
            Item::Status => desktop.toggle("quick-settings"),
        }
    }

    fn scroll(&mut self, event: &ScrollEvent, cx: &Context<Self>) {
        let by = match event.delta {
            ScrollDelta::Lines(lines) => lines.y + lines.x,
            ScrollDelta::Pixels(pixels) => (pixels.y + pixels.x).as_f32(),
        };
        let waits = self.stepped.is_some_and(|last| last.elapsed() < STEP);
        let desktop = self.shown.desktop.read(cx);
        let Some(output) = self.output(desktop).filter(|_| by != 0. && !waits) else { return };
        self.stepped = Some(Instant::now());
        desktop.step(output, if by < 0. { 1 } else { -1 });
    }

    /// Moves the focus with Tab and the arrow keys, which wrap at the ends.
    fn key(&mut self, event: &KeyDownEvent, rtl: bool, window: &mut Window, cx: &mut Context<Self>) {
        let back = event.keystroke.modifiers.shift;
        match event.keystroke.key.as_str() {
            "tab" if back => window.focus_prev(cx),
            "tab" => window.focus_next(cx),
            "right" if rtl => window.focus_prev(cx),
            "left" if rtl => window.focus_next(cx),
            "right" => window.focus_next(cx),
            "left" => window.focus_prev(cx),
            "escape" => self.set_keyboard(false, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// An item with its name, or nothing while it has nothing to show.
    fn item(&self, item: Item, style: &Style, window: &Window, cx: &Context<Self>) -> Option<AnyElement> {
        let desktop = self.shown.desktop.read(cx);
        let ink = style.bar.ink;
        let (name, content): (SharedString, AnyElement) = match item {
            Item::Workspaces => {
                let (count, at) = self.output(desktop).map_or((0, 0), |output| desktop.view(output));
                if count == 0 {
                    return None;
                }
                let dots = style.bar_dots(&Dots::new(style, count), at as f32, ink);
                (format!("Activities, workspace {} of {count}", at + 1).into(), dots.into_any_element())
            }
            Item::Clock => {
                let clock = self.shown.clock.read(cx);
                (clock.spoken.clone(), style.bar_clock(clock.text.clone()).into_any_element())
            }
            Item::Input => {
                let layout = desktop.layout().filter(|_| desktop.layouts.len() > 1)?;
                (format!("Keyboard, {}", layout.name).into(), style.bar_text(layout.short.clone()).into_any_element())
            }
            Item::Status => {
                let icons = &self.shown.status.read(cx).icons;
                ("System".into(), style.bar_icons(icons.iter().copied(), ink).into_any_element())
            }
        };
        let open = item == Item::Workspaces && desktop.overview != Overview::Closed;
        // GPUI takes the pointer for where it was last, also when it has left the window.
        let held = if window.is_window_hovered() { self.fades.pointer(item) } else { Held::default() };
        let time = style.time();
        let to = style.bar_fill(ink, open, held);
        let (fill, moving) = self.fades.sample(item, to, time.unwrap_or(0.), time.map_or(0., |_| FADE), OUT_QUAD);
        if moving {
            window.request_animation_frame();
        }
        let handle = self.focus.get(&item)?;
        let ring = self.keyboard && handle.is_focused(window);
        let button = div()
            .id(SharedString::from(format!("{item:?}")))
            .role(Name::Button)
            .aria_label(name)
            .track_focus(handle)
            .when(item != Item::Input, |button| button.aria_expanded(open))
            .on_hover(cx.listener(move |panel, hovered: &bool, _, cx| {
                panel.fades.set_pointer(item, |held| held.hovered = *hovered);
                cx.notify();
            }))
            .on_click(cx.listener(move |panel, event: &ClickEvent, _, cx| {
                if panel.keyboard && !matches!(event, ClickEvent::Keyboard(_)) {
                    panel.set_keyboard(false, cx);
                }
                panel.press(item, cx);
            }))
            .when(item == Item::Workspaces, |button| {
                button.on_scroll(cx.listener(|panel, event: &ScrollEvent, _, cx| panel.scroll(event, cx)))
            });
        Some(style.bar_button(button, ink, fill, ring, content).into_any_element())
    }
}

impl Render for Panel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let style = Look::of(cx).desktop.on(window);
        let list = |items: &[Item]| -> Vec<AnyElement> {
            items.iter().filter_map(|item| self.item(*item, &style, window, cx)).collect()
        };
        let [start, middle, end] = [&self.items.start, &self.items.middle, &self.items.end].map(|items| list(items));
        // Both sides take the same share, so the middle is in the middle until one of them needs more.
        let side = || style.row().flex_1().min_w_0();
        let rtl = style.is_rtl();
        style
            .row()
            .id("bar")
            .role(Name::Toolbar)
            .aria_label("Top bar")
            .on_key_down(cx.listener(move |panel, event, window, cx| panel.key(event, rtl, window, cx)))
            .relative()
            .size_full()
            .bg(style.bar.fill)
            .child(style.at_start(side()).children(start))
            .child(style.row().flex_none().children(middle))
            .child(style.at_end(side()).children(end))
            .children(style.bar.line.map(|line| {
                // Half a pixel, as far as the display has one.
                let grid = style.shell.look.grid;
                div().absolute().bottom_0().left_0().right_0().h(px(1. / grid.scale().round().max(1.))).bg(line)
            }))
    }
}
