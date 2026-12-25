//! The layouts of windows, each as a small picture, for the key that goes through them.

mod saves;

use dwerg_ui::{
    gpui::{
        App, AppContext, Bounds, Context, Div, Entity, InteractiveElement, IntoElement, ParentElement, Pixels, Render,
        Role as Name, SharedString, Size, StatefulInteractiveElement, Styled, Window, div, point,
        prelude::FluentBuilder, px, size,
    },
    style::{Style, Type},
};

use crate::{
    look::Look,
    model::Desktop,
    surface::{Role, Surface, SurfaceEvent, SurfaceOptions, open_surface},
    words,
};

pub use saves::Saves;

/// The surface, as the compositor knows it.
pub const NAME: &str = "window-layout";

/// Between the edge and the items, and between a picture and its name.
const PADDING: f32 = 12.;
/// Between an item's edge and its picture.
const INSET: f32 = 8.;
const GAP: f32 = 4.;
/// Of an item's highlight, which fits into the corners of the surface.
const RADIUS: Pixels = px(16.);
/// A picture's screen, of which the pictures are parts.
const SCREEN: (f32, f32) = (96., 60.);
/// Between the windows in a picture, and from them to its edge.
const APART: f32 = 4.;

/// A window in a picture: its left, top, width and height as shares of the screen.
pub type Drawn = [f32; 4];

/// The layouts by their names in the settings.
pub const LAYOUTS: [(&str, &str, &[Drawn]); 3] = [
    ("free", words::FREE, &[[0.04, 0.06, 0.56, 0.6], [0.34, 0.32, 0.6, 0.6]]),
    ("dwindle", words::SPLIT, &[[0., 0., 0.5, 1.], [0.5, 0., 0.5, 0.5], [0.5, 0.5, 0.5, 0.5]]),
    // What goes past the screen is cut off at its edge.
    ("scrolling", words::SCROLLING, &[[-0.3, 0., 0.5, 1.], [0.2, 0., 0.6, 1.], [0.8, 0., 0.5, 1.]]),
];

/// The row of pictures.
pub struct Layouts {
    desktop: Entity<Desktop>,
    surface: Option<Surface>,
}

/// Makes the row. The compositor opens it.
pub fn open(desktop: Entity<Desktop>, cx: &mut App) -> anyhow::Result<Entity<Layouts>> {
    let layouts = cx.new(|cx| {
        cx.observe(&desktop, |_, _, cx| cx.notify()).detach();
        Layouts { desktop, surface: None }
    });
    let options =
        SurfaceOptions { role: Role::Switcher, name: NAME.into(), display: None, size: whole(&Look::of(cx).desktop) };
    let (view, heard) = (layouts.clone(), layouts.downgrade());
    let listener = move |event, cx: &mut App| {
        if let SurfaceEvent::Update(serial) = event {
            // The next picture is the answer, also when it is like the last one.
            let answer = |layouts: &mut Layouts, cx: &mut Context<Layouts>| {
                layouts.surface.iter().for_each(|surface| surface.ready(serial));
                cx.notify();
            };
            heard.update(cx, answer).ok();
        }
    };
    let surface = open_surface(cx, options, listener, move |_, _| view)?;
    layouts.update(cx, |layouts, _| layouts.surface = Some(surface));
    Ok(layouts)
}

/// The size of one picture with its name.
fn item(style: &Style) -> Size<Pixels> {
    let high = px(SCREEN.1 + INSET * 3.) + style.em(19.);
    size(px(SCREEN.0 + INSET * 2.).max(style.em(96.)), high)
}

fn whole(style: &Style) -> Size<Pixels> {
    let (item, count) = (item(style), LAYOUTS.len() as f32);
    size(item.width * count + px(GAP * (count - 1.) + PADDING * 2.), item.height + px(PADDING * 2.))
}

fn picture(style: &Style, windows: &[Drawn]) -> Div {
    let ink = style.shell.text;
    let grid = style.shell.look.grid;
    let (wide, high) = (SCREEN.0 - APART, SCREEN.1 - APART);
    let windows = windows.iter().map(|[x, y, width, height]| {
        let place = Bounds {
            origin: point(px(x * wide + APART), px(y * high + APART)),
            size: size(px(width * wide - APART), px(height * high - APART)),
        };
        let window = div().absolute().left(grid.snap(place.origin.x)).top(grid.snap(place.origin.y));
        window
            .w(grid.snap(place.size.width))
            .h(grid.snap(place.size.height))
            .rounded(px(3.))
            // Not see-through, since free windows lie over each other.
            .bg(style.shell.surface.blend(ink.opacity(0.55)))
            .border_1()
            .border_color(style.shell.surface)
    });
    div()
        .relative()
        .w(px(SCREEN.0))
        .h(px(SCREEN.1))
        .rounded(px(6.))
        .overflow_hidden()
        .bg(ink.opacity(0.1))
        .children(windows)
}

impl Render for Layouts {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let style = Look::of(cx).desktop.on(window);
        let selected = self.desktop.read(cx).selected.clone();
        let size = item(&style);
        let items = LAYOUTS.map(|(name, label, windows)| {
            let is_selected = selected.as_ref().is_some_and(|(_, layout)| layout == name);
            let text = style.text(div(), Type::Body).text_color(style.shell.text).child(SharedString::from(label));
            div()
                .id(name)
                .role(Name::ListBoxOption)
                .aria_label(label)
                .aria_selected(is_selected)
                .relative()
                .w(size.width)
                .h(size.height)
                .rounded(RADIUS)
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(INSET))
                .when(is_selected, |item| item.bg(style.shell.text.opacity(0.1)))
                .on_click(cx.listener(move |layouts, _, _, cx| {
                    let desktop = layouts.desktop.read(cx);
                    if let Some((workspace, _)) = &desktop.selected {
                        desktop.lay_out(*workspace, Some(name));
                    }
                }))
                .child(picture(&style, windows))
                .child(text)
        });
        // Always in this order: the arrows go by it.
        div()
            .id("layouts")
            .role(Name::ListBox)
            .aria_label(words::WINDOW_LAYOUT)
            .size_full()
            .bg(style.shell.surface)
            .p(px(PADDING))
            .flex()
            .gap(px(GAP))
            .children(items)
    }
}
