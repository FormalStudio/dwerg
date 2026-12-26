//! A row of choices for a key that goes through them: each a picture and its name, with one selected. The compositor opens
//! it, and says which one that is.

use std::marker::PhantomData;

use dwerg_ui::{
    gpui::{
        AnyElement, App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, Pixels, Render,
        Role as Name, SharedString, Size, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
        size,
    },
    style::{Style, Type},
};

use crate::{
    look::Look,
    model::Desktop,
    surface::{Role, Surface, SurfaceEvent, SurfaceOptions, open_surface},
};

/// Between the edge and the items, and between a picture and its name.
const PADDING: f32 = 12.;
/// Between an item's edge and its picture.
const INSET: f32 = 8.;
const GAP: f32 = 4.;
/// Of an item's highlight, which fits into the corners of the surface.
const RADIUS: Pixels = px(16.);
/// The room for a picture.
pub const PICTURE: (f32, f32) = (96., 60.);

/// What a row is of.
pub trait Choices: 'static {
    /// The surface, as the compositor knows it.
    const NAME: &str;
    /// What is chosen, for a screen reader.
    const LABEL: &str;
    /// How many there are.
    const COUNT: usize;
    /// The room for a name, in pixels at the usual size of text.
    const WIDTH: f32;

    /// All of them. The keys go through them in this order.
    fn all(style: &Style, desktop: &Desktop) -> Vec<Choice>;
}

/// One of them.
pub struct Choice {
    /// Its name, which no other one in the row has.
    pub label: &'static str,
    /// Whether it is the one that the key would take.
    pub is_selected: bool,
    /// What is above the name.
    pub picture: AnyElement,
    /// Takes it, for a click.
    pub take: Box<dyn Fn(&Desktop)>,
}

/// The row.
pub struct Row<C> {
    desktop: Entity<Desktop>,
    surface: Option<Surface>,
    of: PhantomData<C>,
}

/// Makes a row. The compositor opens it.
pub fn open<C: Choices>(desktop: Entity<Desktop>, cx: &mut App) -> anyhow::Result<Entity<Row<C>>> {
    let row = cx.new(|cx| {
        cx.observe(&desktop, |_, _, cx| cx.notify()).detach();
        Row { desktop, surface: None, of: PhantomData }
    });
    let size = whole::<C>(&Look::of(cx).desktop);
    let options = SurfaceOptions { role: Role::Switcher, name: C::NAME.into(), display: None, size };
    let (view, heard) = (row.clone(), row.downgrade());
    let listener = move |event, cx: &mut App| {
        if let SurfaceEvent::Update(serial) = event {
            // The next picture is the answer, also when it is like the last one.
            let answer = |row: &mut Row<C>, cx: &mut Context<Row<C>>| {
                row.surface.iter().for_each(|surface| surface.ready(serial));
                cx.notify();
            };
            heard.update(cx, answer).ok();
        }
    };
    let surface = open_surface(cx, options, listener, move |_, _| view)?;
    row.update(cx, |row, _| row.surface = Some(surface));
    Ok(row)
}

/// The size of one item.
fn item<C: Choices>(style: &Style) -> Size<Pixels> {
    let high = px(PICTURE.1 + INSET * 3.) + style.em(19.);
    size(px(PICTURE.0 + INSET * 2.).max(style.em(C::WIDTH)), high)
}

fn whole<C: Choices>(style: &Style) -> Size<Pixels> {
    let (item, count) = (item::<C>(style), C::COUNT as f32);
    size(item.width * count + px(GAP * (count - 1.) + PADDING * 2.), item.height + px(PADDING * 2.))
}

impl<C: Choices> Row<C> {
    /// Takes the size that suits the text.
    pub fn measure(&self, cx: &mut App) {
        let whole = whole::<C>(&Look::of(cx).desktop);
        if let Some(surface) = &self.surface {
            surface.window().update(cx, |_, window, _| crate::surface::fit(window, whole)).ok();
        }
    }
}

impl<C: Choices> Render for Row<C> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let style = Look::of(cx).desktop.on(window);
        let size = item::<C>(&style);
        let items = C::all(&style, self.desktop.read(cx)).into_iter().map(|choice| {
            let Choice { label, is_selected, picture, take } = choice;
            let text = style.text(div(), Type::Body).text_color(style.shell.text).max_w_full().truncate();
            div()
                .id(label)
                .role(Name::ListBoxOption)
                .aria_label(label)
                .aria_selected(is_selected)
                .relative()
                // The compositor gives a row that is wider than the display less room.
                .min_w_0()
                .w(size.width)
                .h(size.height)
                .rounded(RADIUS)
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(INSET))
                .when(is_selected, |item| item.bg(style.shell.text.opacity(0.1)))
                .on_click(cx.listener(move |row, _, _, cx| take(row.desktop.read(cx))))
                .child(picture)
                .child(text.child(SharedString::from(label)))
        });
        div()
            .id(C::NAME)
            .role(Name::ListBox)
            .aria_label(C::LABEL)
            .size_full()
            .bg(style.shell.surface)
            .p(px(PADDING))
            .flex()
            // The compositor turns the arrow keys round with it.
            .when(style.is_rtl(), |row| row.flex_row_reverse())
            .gap(px(GAP))
            .children(items.collect::<Vec<_>>())
    }
}
