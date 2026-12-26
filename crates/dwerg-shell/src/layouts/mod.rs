//! The layouts of windows, each as a small picture, for the key that goes through them.

mod saves;

use dwerg_ui::{
    gpui::{Bounds, Div, IntoElement, ParentElement, Styled, div, point, px, size},
    style::Style,
};

use crate::{
    choices::{Choice, Choices, PICTURE},
    model::Desktop,
    words,
};

pub use saves::Saves;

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

/// What the row is of.
pub struct Layouts;

impl Choices for Layouts {
    const NAME: &str = "window-layout";
    const LABEL: &str = words::WINDOW_LAYOUT;
    const COUNT: usize = LAYOUTS.len();
    const WIDTH: f32 = 96.;

    fn all(style: &Style, desktop: &Desktop) -> Vec<Choice> {
        let selected = desktop.selected.as_ref();
        let choice = |(name, label, windows)| Choice {
            label,
            is_selected: selected.is_some_and(|(_, layout)| layout == name),
            picture: picture(style, windows).into_any_element(),
            take: Box::new(move |desktop| {
                if let Some((workspace, _)) = &desktop.selected {
                    desktop.lay_out(*workspace, Some(name));
                }
            }),
        };
        LAYOUTS.map(choice).into()
    }
}

fn picture(style: &Style, windows: &[Drawn]) -> Div {
    let ink = style.shell.text;
    let grid = style.shell.look.grid;
    let (wide, high) = (PICTURE.0 - APART, PICTURE.1 - APART);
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
        .w(px(PICTURE.0))
        .h(px(PICTURE.1))
        .rounded(px(6.))
        .overflow_hidden()
        .bg(ink.opacity(0.1))
        .children(windows)
}
