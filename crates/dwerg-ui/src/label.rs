//! The name of something, in a pill beside it.

use nd_adwaita::surface::Tip;
use nd_gpui::gpui::{Div, Pixels, SharedString, Styled, Window, black, div, px, white};

use crate::style::{Style, Type};

/// Beside the text of a label.
const BESIDE: Pixels = px(12.);
const WIDEST: f32 = 400.;

impl Style {
    /// The pill of a label, for its text. One that is wider than it may be needs an element that cuts it short.
    pub fn label(&self, step: Type) -> Div {
        let tip = Tip { fill: black().opacity(0.9), ink: white(), radius: self.label_height() / 2. };
        tip.apply(self.text(div(), step), self.shell.look.grid).px(BESIDE)
    }

    /// How high a label is.
    pub fn label_height(&self) -> Pixels {
        self.shell.look.line_height + (px(6.) + self.shell.look.grid.hair()) * 2.
    }

    /// How wide the label with this text is.
    pub fn label_width(&self, text: &SharedString, step: Type, window: &Window) -> Pixels {
        let beside = (BESIDE + self.shell.look.grid.hair()) * 2.;
        (self.text_width(text, step, window).ceil() + beside).min(self.widest_label())
    }

    /// The most that a label is wide.
    pub fn widest_label(&self) -> Pixels {
        self.em(WIDEST)
    }
}
