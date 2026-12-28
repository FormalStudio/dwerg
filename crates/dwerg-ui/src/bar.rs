//! The buttons of the top bar.

use nd_adwaita::{button::STROKE, fade::Held, glyph, icon::Glyph, morph};
use nd_gpui::gpui::{
    AnyElement, Div, FontFeatures, Hsla, IntoElement, ParentElement, Pixels, Stateful, Styled, div, px, rgb,
};
use nd_theme::color::with_alpha;

use crate::style::{Style, Type};

/// How much of the ink is behind a button whose surface is open.
pub const OPEN: f32 = 0.28;
/// The room at each side of the time, and what more there is of it with a dot.
const ROOM: f32 = 22.;
const MORE: f32 = 18.;
/// The dot, and how far it is from the end of the time.
const DOT: f32 = 8.;
const DOT_AT: f32 = 19.;
/// What is left free around a button's pill, which the button still takes a click on.
pub const MARGIN: Pixels = px(3.);
/// The icon of an app, and what is free beside it.
const APP: f32 = 16.;
const APP_SPACE: f32 = 6.;

/// The colour of what says that somebody can see or hear the user, on a bar with this ink.
pub fn in_use(ink: Hsla) -> Hsla {
    let color = if ink.l > 0.5 { 0xff7800 } else { 0xe66100 };
    Hsla { a: ink.a, ..rgb(color).into() }
}

fn tabular() -> FontFeatures {
    FontFeatures(vec![("tnum".to_owned(), 1)].into())
}

impl Style {
    /// The height of the bar.
    pub fn bar_height(&self) -> Pixels {
        self.bar_height.unwrap_or_else(|| self.em(32.))
    }

    /// The same style for a bar of another height, or of GNOME's.
    pub fn with_bar_height(mut self, height: Option<Pixels>) -> Self {
        self.bar_height = height;
        self
    }

    /// What a button of the bar is filled with, while it is `open` or while the pointer is on it.
    pub fn bar_fill(&self, ink: Hsla, open: bool, held: Held) -> Hsla {
        let share = match (open, held) {
            (true, Held { hovered: true, .. } | Held { pressed: true, .. }) => 0.32,
            (true, _) | (_, Held { pressed: true, .. }) => OPEN,
            (_, Held { hovered: true, .. }) => 0.17,
            _ => 0.,
        };
        with_alpha(ink, ink.a * share)
    }

    /// The same for a button that is `lit` from behind, by [`OPEN`] of the ink, while it is open.
    pub fn bar_fill_over(&self, ink: Hsla, lit: bool, held: Held) -> Hsla {
        let whole = self.bar_fill(ink, lit, held);
        let behind = if lit { ink.a * OPEN } else { 0. };
        with_alpha(ink, 1. - (1. - whole.a) / (1. - behind))
    }

    /// A button of the bar: as high as the bar, so that the edge of the screen belongs to it, with a pill of `fill` in it.
    /// `ring` is shown while a key has the focus on it.
    pub fn bar_button(
        &self,
        element: Stateful<Div>,
        ink: Hsla,
        fill: Hsla,
        ring: bool,
        content: impl IntoElement,
    ) -> Stateful<Div> {
        let high = self.bar_height() - MARGIN * 2.;
        let pill = self.text(div(), Type::Title);
        let pill = pill
            .relative()
            .flex()
            .items_center()
            .h(high)
            .rounded(high / 2.)
            .bg(fill)
            .text_color(ink)
            .whitespace_nowrap()
            .child(content)
            .children(ring.then(|| self.shell.focus_ring(false, high / 2.)));
        element.flex().flex_none().items_center().h(self.bar_height()).px(MARGIN).cursor_default().child(pill)
    }

    /// The time in the middle of the bar, with a dot of the colour `news` after it when there is some. The other side has
    /// as much room then, so that the time stays where it is.
    pub fn bar_clock(&self, text: impl IntoElement, news: Option<Hsla>) -> Div {
        let room = self.em(if news.is_some() { ROOM + MORE } else { ROOM });
        self.with_news(self.bar_text(text).px(room), news)
    }

    /// The time in another place, with this much room at its sides. Only its end moves for the dot.
    pub fn bar_time(&self, text: impl IntoElement, room: Pixels, news: Option<Hsla>) -> Div {
        let time = self.bar_text(text).px(room);
        let time = if news.is_none() {
            time
        } else if self.is_rtl() {
            time.pl(self.em(ROOM + MORE))
        } else {
            time.pr(self.em(ROOM + MORE))
        };
        self.with_news(time, news)
    }

    fn with_news(&self, time: Div, news: Option<Hsla>) -> Div {
        let side = self.em(DOT);
        time.relative().children(news.map(|ink| {
            let dot = div().absolute().top_1_2().mt(side / -2.).size(side).rounded_full().bg(ink);
            let beside = self.em(ROOM + MORE - DOT_AT - DOT);
            if self.is_rtl() { dot.left(beside) } else { dot.right(beside) }
        }))
    }

    /// The name of the workspace, after the dots.
    pub fn bar_name(&self, name: impl IntoElement) -> Div {
        let space = self.em(13.);
        let name = div().child(name);
        if self.is_rtl() { name.pl(space) } else { name.pr(space) }
    }

    /// Text in a button of the bar, its digits all as wide.
    pub fn bar_text(&self, text: impl IntoElement) -> Div {
        div().px(self.em(13.)).font_features(tabular()).child(text)
    }

    /// Text that belongs to the last of the icons before it.
    pub fn bar_text_of_icon(&self, text: impl IntoElement) -> Div {
        div().px(self.em(4.)).font_features(tabular()).child(text)
    }

    /// The icons of a button of the bar, in the line's direction.
    pub fn bar_icons(&self, icons: impl IntoIterator<Item = Glyph>, ink: Hsla) -> Div {
        self.bar_status(icons, ink, None)
    }

    /// The status indicators, with transitions only while the bar is visible.
    pub fn bar_status(&self, icons: impl IntoIterator<Item = Glyph>, ink: Hsla, time: Option<f64>) -> Div {
        let (side, space) = (self.em(16.), self.em(4.));
        let icon = |(index, icon)| -> AnyElement {
            let sign = match time {
                Some(_) => morph(("bar-icon", index), icon, side, ink, STROKE, time),
                None => glyph(icon, side, ink, STROKE),
            };
            div().px(space).child(sign).into_any_element()
        };
        self.row().gap(space).px(self.em(9.)).children(icons.into_iter().enumerate().map(icon))
    }

    /// Keys of the keyboard, each by what is on it. They take the room of icons.
    pub fn bar_keys(&self, keys: impl IntoIterator<Item = &'static str>, ink: Hsla) -> Div {
        let key = |key: &'static str| {
            let line = div().border_1().border_color(ink).rounded(self.em(4.));
            let line = line.flex().items_center().justify_center().size(self.em(16.)).text_size(self.em(10.5));
            div().px(self.em(4.)).child(line.child(key))
        };
        self.row().gap(self.em(4.)).px(self.em(9.)).children(keys.into_iter().map(key))
    }

    /// The icon of an app in a button of its own.
    pub fn bar_app(&self, picture: impl IntoElement) -> Div {
        div().px(self.em(APP_SPACE)).child(picture)
    }

    /// How wide such a button is.
    pub fn bar_app_width(&self) -> Pixels {
        self.em(APP) + self.em(APP_SPACE) * 2. + MARGIN * 2.
    }

    /// How large the icon in it is.
    pub fn bar_app_side(&self) -> Pixels {
        self.em(APP)
    }

    /// The room for the dots of the workspaces, which are drawn over the bar.
    pub fn bar_dots(&self, dots: &crate::dots::Dots) -> Div {
        div().relative().mx(self.em(12.)).w(dots.width()).h(dots.height())
    }
}
