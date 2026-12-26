//! The name of something, in a pill beside it.

use nd_adwaita::surface::Tip;
use nd_gpui::gpui::{Div, Pixels, SharedString, Styled, Window, black, div, px, white};
use unicode_segmentation::UnicodeSegmentation;

use crate::style::{Style, Type};

/// Beside the text of a label.
const BESIDE: Pixels = px(12.);
const WIDEST: f32 = 400.;

impl Style {
    /// The pill of a label, for the text that [`Style::label_text`] makes for it.
    pub fn label(&self, step: Type) -> Div {
        let tip = Tip { fill: black().opacity(0.9), ink: white(), radius: self.label_height() / 2. };
        tip.apply(self.text(div(), step), self.shell.look.grid).px(BESIDE).whitespace_nowrap()
    }

    /// How high a label is.
    pub fn label_height(&self) -> Pixels {
        self.shell.look.line_height + (px(6.) + self.shell.look.grid.hair()) * 2.
    }

    /// How wide a label is round a text that is this wide.
    pub fn label_width(&self, text: Pixels) -> Pixels {
        text + (BESIDE + self.shell.look.grid.hair()) * 2.
    }

    /// What a label that may be this wide says of a text, and how wide it is with that. One that is cut short closes
    /// round what is left.
    pub fn label_text(&self, text: &SharedString, step: Type, most: Pixels, window: &Window) -> (SharedString, Pixels) {
        let wide = |text: &SharedString| self.label_width(self.text_width(text, step, window).ceil());
        let whole = wide(text);
        if whole <= most {
            return (text.clone(), whole);
        }
        let ends: Vec<_> = text.grapheme_indices(true).map(|(end, _)| end).collect();
        let short = |end: usize| SharedString::from(format!("{}\u{2026}", text[..end].trim_end()));
        let fits = ends.partition_point(|end| wide(&short(*end)) <= most);
        let text = short(fits.checked_sub(1).map_or(0, |last| ends[last]));
        let whole = wide(&text);
        (text, whole)
    }

    /// The most that a label is wide.
    pub fn widest_label(&self) -> Pixels {
        self.em(WIDEST)
    }
}
