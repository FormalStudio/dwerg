//! The search entry of the overview: a pill with an icon, a line to write in and a button that empties it.

use nd_gpui::gpui::{Div, Hsla, ParentElement, Pixels, Size, Styled, div, px, size};

use crate::style::Style;

/// Between the ends of the pill and its icons.
const END: Pixels = px(9.);

impl Style {
    /// How large the entry is.
    pub fn entry_size(&self) -> Size<Pixels> {
        size(self.em(370.), self.em(37.))
    }

    /// The entry's colour, which nothing shines through: the text fades into it.
    pub fn entry_fill(&self) -> Hsla {
        let dark = Hsla { h: 240. / 360., s: 0.056, l: 0.141, a: 1. };
        dark.blend(self.shell.text.opacity(0.135))
    }

    /// The pill. It has the icon, the line and the button in that order.
    pub fn entry(&self) -> Div {
        let size = self.entry_size();
        let row = div().flex().items_center().w(size.width).h(size.height).px(END).gap(px(8.));
        if self.is_rtl() { row.flex_row_reverse() } else { row }.rounded(size.height / 2.).bg(self.entry_fill())
    }

    /// The place of an icon in the entry.
    pub fn entry_icon(&self, icon: impl nd_gpui::gpui::IntoElement) -> Div {
        div().flex().flex_none().items_center().justify_center().w(self.em(24.)).h_full().child(icon)
    }
}
