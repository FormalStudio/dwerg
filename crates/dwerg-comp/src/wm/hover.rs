//! The focus that goes with the pointer, where `windows.focus` wants that.

use std::time::Duration;

use dwerg_layout::{Command, View, WindowId};
use dwerg_settings::{Either, Focus, Raise};

use crate::{State, surface::root_of};

/// How long the pointer has to lie still, as in Mutter: a window that it only crosses is not used.
const RESTS: Duration = Duration::from_millis(25);
/// How long a button is down on a window until that comes to the front.
const STAYS_DOWN: Duration = Duration::from_millis(200);

impl State {
    /// The user moved the pointer.
    pub(crate) fn focus_follows(&mut self) {
        if self.settings.windows.focus == Focus::Click {
            return;
        }
        if let Some(timer) = self.wm.rests.take() {
            self.cancel(timer);
        }
        self.wm.rests = Some(self.after(RESTS, Self::pointer_rests));
    }

    fn pointer_rests(&mut self) {
        self.wm.rests = None;
        let has_menu = self.menu().is_some() || self.shell_popup().is_some();
        let is_busy = self.is_locked() || self.is_modal() || self.is_switching() || self.holds_down() || has_menu;
        if is_busy || self.desktop.view() != View::Desktop {
            return;
        }
        let under = self.under(self.pointer()).map(|(surface, _)| self.xdg.window(&self.xdg.base(&root_of(&surface))));
        let focus = match (under, self.settings.windows.focus) {
            (Some(Some(window)), Focus::Sloppy | Focus::Mouse) => Some(window),
            (None, Focus::Mouse) => None,
            _ => return,
        };
        if self.desktop.layout().focus() == focus {
            return;
        }
        self.apply(Command::Focus(focus));
        if let Some((window, Either::That(wait))) = focus.zip(Some(self.settings.windows.raise)) {
            self.after(Duration::from_millis(wait.into()), move |state| state.raise_if_used(window));
        }
    }

    fn raise_if_used(&mut self, window: WindowId) {
        if self.desktop.layout().focus() == Some(window) {
            self.apply(Command::Raise(window));
        }
    }

    /// A button was pressed on a window. It is used at once, and comes to the front when the button is up or stays down. So
    /// what is dragged out of it early can go to the window that covers it.
    pub(crate) fn window_pressed(&mut self, window: WindowId) {
        self.forget_press();
        if self.settings.windows.raise == Either::This(Raise::Never) {
            return self.apply(Command::Focus(Some(window)));
        }
        self.apply(Command::Press(window));
        let timer = self.after(STAYS_DOWN, Self::raise_pressed);
        self.wm.pressed = Some((window, timer));
    }

    /// The window under the hand comes to the front.
    pub(crate) fn raise_pressed(&mut self) {
        let Some(window) = self.forget_press() else { return };
        // Another window that has opened since stays in front of it.
        let layout = self.desktop.layout();
        let mut used = std::iter::successors(layout.focus(), |id| layout.window(*id)?.parent);
        if used.any(|id| id == window) {
            self.apply(Command::Raise(window));
        }
    }

    pub(super) fn forget_press(&mut self) -> Option<WindowId> {
        let (window, timer) = self.wm.pressed.take()?;
        self.cancel(timer);
        Some(window)
    }
}
