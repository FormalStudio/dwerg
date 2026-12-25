//! The focus that goes with the pointer, where `windows.focus` wants that.

use std::time::Duration;

use dwerg_layout::{Command, Point, View, WindowId};
use dwerg_settings::{Either, Focus, Raise};

use crate::{State, surface::root_of};

/// How long the pointer has to lie still, as in Mutter: a window that it only crosses is not used.
const RESTS: Duration = Duration::from_millis(25);

impl State {
    /// The user moved the pointer. A window that opens or moves under one that lies still takes the focus from nobody, and
    /// neither does the one that lies there when another one is in use.
    pub(crate) fn focus_follows(&mut self, from: Point, to: Point) {
        if self.settings.windows.focus == Focus::Click {
            return;
        }
        self.wm.crossed |= self.window_under(from) != self.window_under(to);
        if self.wm.crossed {
            let rests = self.after(RESTS, Self::pointer_rests);
            self.wm.rests.replace(rests).into_iter().for_each(|before| self.cancel(before));
        }
    }

    /// What is under a place: nothing, something of the desktop's own, or a window.
    fn window_under(&self, at: Point) -> Option<Option<WindowId>> {
        self.under(at).map(|(surface, _)| self.xdg.window(&self.xdg.base(&root_of(&surface))))
    }

    fn pointer_rests(&mut self) {
        self.wm.rests = None;
        // With a button down it goes there after that.
        if self.holds_down() || !std::mem::take(&mut self.wm.crossed) {
            return;
        }
        let has_menu = self.menu().is_some() || self.shell_popup().is_some();
        let is_busy = self.is_locked() || self.is_modal() || self.is_switching() || has_menu;
        if is_busy || self.desktop.view() != View::Desktop {
            return;
        }
        let focus = match (self.window_under(self.pointer()), self.settings.windows.focus) {
            (Some(Some(window)), Focus::Sloppy | Focus::Mouse) => Some(window),
            (None, Focus::Mouse) => None,
            _ => return,
        };
        if self.desktop.layout().focus() == focus {
            return;
        }
        self.apply(Command::Focus(focus));
        let raises = match (focus, self.settings.windows.raise) {
            (Some(window), Either::That(wait)) => {
                Some(self.after(Duration::from_millis(wait.into()), move |state| state.raise_if_used(window)))
            }
            _ => None,
        };
        std::mem::replace(&mut self.wm.raises, raises).into_iter().for_each(|before| self.cancel(before));
    }

    fn raise_if_used(&mut self, window: WindowId) {
        self.wm.raises = None;
        if self.desktop.layout().focus() == Some(window) {
            self.apply(Command::Raise(window));
        }
    }

    /// A button was pressed on a window.
    pub(crate) fn window_pressed(&mut self, window: WindowId) {
        self.wm.crossed = false;
        let raise = self.settings.windows.raise != Either::This(Raise::Never);
        self.apply(Command::Press { window, raise });
    }
}
