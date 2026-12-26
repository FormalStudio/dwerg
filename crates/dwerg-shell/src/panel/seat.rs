//! From which items of the bars a popup opens.

use std::collections::HashMap;

use dwerg_ui::gpui::{Bounds, DisplayId, Pixels};

use crate::surface::Surface;

/// An item in the bar of a display.
#[derive(Clone, Debug)]
struct Seat {
    bar: Surface,
    rect: Bounds<Pixels>,
}

/// The items that open one popup, and the one it hangs from now.
#[derive(Default)]
pub(crate) struct Seats {
    all: HashMap<DisplayId, Seat>,
    /// Those that the popup has not been told of.
    new: Vec<DisplayId>,
    pressed: Option<DisplayId>,
    open: Option<DisplayId>,
}

impl Seats {
    /// The item of a display is here. Returns whether that is another place.
    pub fn sit(&mut self, display: DisplayId, bar: &Surface, rect: Bounds<Pixels>) -> bool {
        let is_new = self.all.get(&display).is_none_or(|seat| seat.rect != rect || seat.bar.window() != bar.window());
        if is_new {
            self.all.insert(display, Seat { bar: bar.clone(), rect });
            self.new.push(display);
        }
        is_new
    }

    /// Forgets displays that are gone.
    pub fn keep(&mut self, there: &[DisplayId]) {
        self.all.retain(|display, _| there.contains(display));
        self.new.retain(|display| there.contains(display));
    }

    /// Has the popup open from where the items are now.
    pub fn hang(&mut self, popup: &Surface) {
        for seat in self.new.drain(..).filter_map(|display| self.all.get(&display)) {
            popup.set_anchor(&seat.bar, seat.rect);
        }
    }

    /// An item is pressed, which is about to open the popup.
    pub fn press(&mut self, display: DisplayId) {
        self.pressed = Some(display);
    }

    /// The popup has opened: at the item that was pressed, or else on the display in use.
    pub fn opened(&mut self, in_use: Option<DisplayId>) {
        self.open = self.pressed.take().or(in_use);
    }

    /// The popup has closed.
    pub fn closed(&mut self) {
        (self.open, self.pressed) = (None, None);
    }

    /// Where it is open.
    pub fn open_on(&self) -> Option<DisplayId> {
        self.open
    }
}
