//! The top bar.

mod items;
mod pieces;
mod time;

use std::{
    cell::Cell,
    collections::HashMap,
    rc::Rc,
    time::{Duration, Instant},
};

use dwerg_settings::Settings;
use dwerg_ui::{
    bar::OPEN,
    dots::Dots,
    gpui::{
        AnyElement, App, AppContext, Bounds, ClickEvent, Context, DisplayId, Entity, FocusHandle, InteractiveElement,
        IntoElement, KeyDownEvent, ParentElement, Pixels, Render, Role as Name, ScrollDelta, ScrollEvent, SharedString,
        StatefulInteractiveElement, Styled, Window, canvas, div, prelude::FluentBuilder, px, size,
    },
    style::Style,
};
use nd_adwaita::{Fades, Glyph, ease::OUT_QUAD, fade::Held};
use nd_icons::Icon;
use pieces::{Is, Pieces};

pub use items::{Item, Items};
pub use time::Clock;

use crate::{
    focus,
    look::Look,
    model::{Desktop, Overview},
    parts::{self, Part},
    surface::{Role, Surface, SurfaceOptions, open_surface},
    words,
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
    display: DisplayId,
    items: Items,
    /// Of each item in each ink.
    fades: Fades<(Item, Ink)>,
    focus: HashMap<Item, FocusHandle>,
    /// Whether it has the keyboard.
    keyboard: bool,
    surface: Option<Surface>,
    stepped: Option<Instant>,
    /// The workspaces in view with the overview closed and with it open, see [`Pieces::views`].
    views: [usize; 2],
    places: Places,
    /// What it is cut into since its last commit.
    parts: Vec<Part>,
}

/// Where the compositor draws something, once that is laid out.
#[derive(Clone, Default)]
struct Places {
    /// The pill of the workspaces.
    lit: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// The row of dots in it.
    dots: Rc<Cell<Option<Bounds<Pixels>>>>,
}

/// Tells where an element's room is.
fn place(at: &Rc<Cell<Option<Bounds<Pixels>>>>) -> impl IntoElement + use<> {
    let at = at.clone();
    canvas(move |bounds, _, _| at.set(Some(bounds)), |_, (), _, _| {}).absolute().top_0().left_0().size_full()
}

/// Which colour the bar is drawn in. Where they are the same it is drawn once.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Ink {
    /// Over the desktop.
    Desktop,
    /// In the overview.
    Overview,
}

/// Opens the bar of a display.
pub fn open(display: DisplayId, shown: Shown, settings: &Settings, cx: &mut App) -> anyhow::Result<Entity<Panel>> {
    let look = Look::of(cx);
    let inks = if Pieces::two_inks(look.desktop.bar.ink, look.overview.bar.ink) { 2. } else { 1. };
    let size = size(px(0.), look.desktop.bar_height() * inks);
    let options = SurfaceOptions { role: Role::Panel, name: "", display: Some(display), size };
    let items = Items::new(&settings.bar);
    let panel = cx.new(|cx| Panel::new(shown, display, items, cx));
    let view = panel.clone();
    let surface = open_surface(cx, options, |_, _| {}, move |_, _| view)?;
    panel.update(cx, |panel, _| panel.surface = Some(surface));
    Ok(panel)
}

impl Panel {
    fn new(shown: Shown, display: DisplayId, items: Items, cx: &mut Context<Self>) -> Self {
        cx.observe(&shown.desktop, |panel, desktop, cx| {
            // In the overview the search entry goes before it.
            if panel.keyboard && desktop.read(cx).overview != Overview::Closed {
                panel.set_keyboard(false, cx);
            }
            cx.notify();
        })
        .detach();
        cx.observe(&shown.clock, |_, _, cx| cx.notify()).detach();
        cx.observe(&shown.status, |_, _, cx| cx.notify()).detach();
        let focus = items.all().map(|item| (item, cx.focus_handle().tab_stop(true))).collect();
        Self {
            shown,
            display,
            items,
            fades: Fades::default(),
            focus,
            keyboard: false,
            surface: None,
            stepped: None,
            views: [0; 2],
            places: Places::default(),
            parts: Vec::new(),
        }
    }

    /// The compositor's number of its display, once that is known.
    fn output(&self, desktop: &Desktop, cx: &App) -> Option<u32> {
        desktop.output(self.display, cx).map(|(id, _)| id)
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
        let Some(output) = self.output(desktop, cx).filter(|_| by != 0. && !waits) else { return };
        self.stepped = Some(Instant::now());
        desktop.step(output, if by < 0. { 1 } else { -1 });
    }

    fn key(&mut self, event: &KeyDownEvent, rtl: bool, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "escape" {
            self.set_keyboard(false, cx);
        } else if !focus::step(event, rtl, window, cx) {
            return;
        }
        cx.stop_propagation();
    }

    /// An item with its name, or nothing while it has nothing to show.
    fn item(&self, item: Item, drawn: Ink, style: &Style, window: &Window, cx: &Context<Self>) -> Option<AnyElement> {
        let desktop = self.shown.desktop.read(cx);
        let ink = match drawn {
            Ink::Desktop => style.bar.ink,
            Ink::Overview => Look::of(cx).overview.bar.ink,
        };
        let (name, content): (SharedString, AnyElement) = match item {
            Item::Workspaces => {
                let (count, at) = self.output(desktop, cx).map_or((0, 0), |output| desktop.view(output));
                if count == 0 {
                    return None;
                }
                let row = style.bar_dots(&Dots::new(style, count));
                let pill = div().relative().flex().items_center().h_full();
                let pill = match drawn {
                    Ink::Desktop => pill.child(row.child(place(&self.places.dots))).child(place(&self.places.lit)),
                    Ink::Overview => pill.child(row),
                };
                (words::activities(at + 1, count), pill.into_any_element())
            }
            Item::Clock => {
                let clock = self.shown.clock.read(cx);
                (clock.spoken.clone(), style.bar_clock(clock.text.clone()).into_any_element())
            }
            Item::Input => {
                let layout = desktop.layout().filter(|_| desktop.layouts.len() > 1)?;
                (words::keyboard(&layout.name), style.bar_text(layout.short.clone()).into_any_element())
            }
            Item::Status => {
                let icons = &self.shown.status.read(cx).icons;
                (words::SYSTEM.into(), style.bar_icons(icons.iter().copied(), ink).into_any_element())
            }
        };
        let open = item == Item::Workspaces && desktop.overview != Overview::Closed;
        // GPUI takes the pointer for where it was last, also when it has left the window.
        let held = if window.is_window_hovered() { self.held(item) } else { Held::default() };
        let time = style.time();
        let to = style.bar_fill_over(ink, open, held);
        let (fill, moving) =
            self.fades.sample((item, drawn), to, time.unwrap_or(0.), time.map_or(0., |_| FADE), OUT_QUAD);
        if moving {
            window.request_animation_frame();
        }
        let handle = self.focus.get(&item)?;
        let ring = self.keyboard && handle.is_focused(window);
        let button = div()
            .id(SharedString::from(format!("{item:?} {drawn:?}")))
            .when(drawn == Ink::Desktop, |button| {
                let button = button.role(Name::Button).aria_label(name).track_focus(handle);
                button.when(item != Item::Input, |button| button.aria_expanded(open))
            })
            .on_hover(cx.listener(move |panel, hovered: &bool, _, cx| {
                panel.fades.set_pointer((item, drawn), |held| held.hovered = *hovered);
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

    /// The pointer on an item, in whichever ink it is seen.
    fn held(&self, item: Item) -> Held {
        let [a, b] = [Ink::Desktop, Ink::Overview].map(|ink| self.fades.pointer((item, ink)));
        Held { hovered: a.hovered || b.hovered, pressed: a.pressed || b.pressed }
    }

    /// The bar in one of its inks.
    fn row(&self, ink: Ink, style: &Style, window: &Window, cx: &Context<Self>) -> impl IntoElement + use<> {
        let list = |items: &[Item]| -> Vec<AnyElement> {
            items.iter().filter_map(|item| self.item(*item, ink, style, window, cx)).collect()
        };
        let [start, middle, end] = [&self.items.start, &self.items.middle, &self.items.end].map(|items| list(items));
        // Both sides take the same share, so the middle is in the middle until one of them needs more.
        let side = || style.row().flex_1().min_w_0();
        style
            .row()
            .w_full()
            .h(style.bar_height())
            .child(style.at_start(side()).children(start))
            .child(style.row().flex_none().children(middle))
            .child(style.at_end(side()).children(end))
    }

    /// What the compositor draws of it, now that everything has its place.
    fn pieces(&self, style: &Style, cx: &App) -> Pieces {
        let desktop = self.shown.desktop.read(cx);
        let count = self.output(desktop, cx).map_or(0, |output| desktop.view(output).0);
        Pieces {
            desktop: style.bar,
            overview: Look::of(cx).overview.bar.ink,
            // Half a pixel, as far as the display has one.
            hairline: px(1. / style.shell.look.grid.scale().round().max(1.)),
            lit: self.places.lit.get().map(|pill| (pill, OPEN)),
            dots: self.places.dots.get().map(|row| (Dots::new(style, count), row)),
            rtl: style.is_rtl(),
            views: self.views,
            overview_is: match desktop.overview {
                _ if desktop.moving => Is::Moving,
                Overview::Closed => Is::Closed,
                _ => Is::Open,
            },
        }
    }

    /// Has the compositor draw it in these pieces, from the commit on that this frame ends with.
    fn cut(&mut self, parts: Vec<Part>) {
        if let Some(surface) = self.surface.as_ref().filter(|_| self.parts != parts) {
            parts::set(surface.role(), &parts);
            self.parts = parts;
        }
    }
}

impl Render for Panel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        let style = look.desktop.on(window);
        let two = Pieces::two_inks(style.bar.ink, look.overview.bar.ink);
        let desktop = self.shown.desktop.read(cx);
        let at = self.output(desktop, cx).map_or(0, |output| desktop.view(output).1);
        // The end that the overview left keeps the workspace that was in view there.
        if desktop.moving {
            self.views[usize::from(desktop.overview != Overview::Closed)] = at;
        } else {
            self.views = [at; 2];
        }
        self.places = Places::default();
        let rtl = style.is_rtl();
        let panel = cx.entity();
        div()
            .id("bar")
            .role(Name::Toolbar)
            .aria_label(words::TOP_BAR)
            .on_key_down(cx.listener(move |panel, event, window, cx| panel.key(event, rtl, window, cx)))
            .relative()
            .size_full()
            .child(self.row(Ink::Desktop, &style, window, cx))
            .children(two.then(|| self.row(Ink::Overview, &style, window, cx)))
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, (), _, cx| {
                        let size = size(bounds.size.width, style.bar_height());
                        let parts = panel.read(cx).pieces(&style, cx).parts(size);
                        panel.update(cx, |panel, _| panel.cut(parts));
                    },
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
    }
}
