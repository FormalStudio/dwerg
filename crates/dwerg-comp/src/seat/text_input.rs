//! The caret, and typing into the field that has it. The compositor is the input method of every `text-input-v3` client
//! from its start, so a client says where its caret is before anything asks.

use dwerg_layout::Rect;
use smithay::{
    input::Seat,
    reexports::{
        wayland_protocols::wp::text_input::zv3::server::zwp_text_input_v3::{ContentHint, ContentPurpose},
        wayland_server::DisplayHandle,
    },
    wayland::text_input::{TextInputActivation, TextInputManagerState, TextInputSeat},
};

use crate::State;

pub struct Manager {
    _global: TextInputManagerState,
}

impl Manager {
    pub fn new(display: &DisplayHandle, seat: &Seat<State>) -> Self {
        seat.text_input().set_compositor_input_method(true);
        Self { _global: TextInputManagerState::new::<State>(display) }
    }
}

/// The text field in use.
#[derive(Clone, Debug, PartialEq)]
pub struct TextField {
    /// The caret on the desktop, for a client that said where it is.
    pub caret: Option<Rect>,
    /// `content_hint` of `zwp_text_input_v3`.
    pub hint: u32,
    /// `content_purpose` of the same.
    pub purpose: u32,
}

impl State {
    /// The field that text goes to, or none when the focused app has none or does not say so.
    pub fn text_field(&self) -> Option<TextField> {
        let field = self.seats.seat.text_input().text_field()?;
        let corner = self.surface_corner(&field.surface);
        let caret = field.cursor_rectangle.zip(corner).map(|(caret, corner)| {
            let (x, y) = (f64::from(caret.loc.x), f64::from(caret.loc.y));
            Rect::new(corner.x + x, corner.y + y, caret.size.w.into(), caret.size.h.into())
        });
        Some(TextField { caret, hint: field.content_hint.bits(), purpose: field.content_purpose.into() })
    }

    /// Types into that field, which keeps the focus. False when there is none.
    pub fn type_text(&mut self, text: &str) -> bool {
        let input = self.seats.seat.text_input();
        if input.text_field().is_none() {
            return false;
        }
        input.with_active_text_input(|field, _| field.commit_string(Some(text.to_owned())));
        input.done(false);
        true
    }
}

impl State {
    /// Removes this many bytes before the caret of that field.
    pub(crate) fn delete_before_caret(&mut self, bytes: u32) {
        let input = self.seats.seat.text_input();
        input.with_active_text_input(|field, _| field.delete_surrounding_text(bytes, 0));
        input.done(false);
    }
}

impl TextInputActivation for State {
    fn activated(&mut self, _: Option<(ContentHint, ContentPurpose)>) {
        self.field_changed();
    }

    fn deactivated(&mut self) {
        self.field_changed();
    }
}
