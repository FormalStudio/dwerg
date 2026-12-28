//! The focus that goes with the pointer, where `windows.focus` wants that.

use std::time::Duration;

use dwerg_layout::{Command, Point, View, WindowId};
use dwerg_settings::{Either, Focus, Raise};

use crate::{State, seat::Below, surface::root_of};

/// How long the pointer has to lie still, as in Mutter: a window that it only crosses is not used.
const RESTS: Duration = Duration::from_millis(25);
/// How long a button is down on a window until that comes to the front.
const STAYS_DOWN: Duration = Duration::from_millis(200);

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
    pub(crate) fn window_under(&self, at: Point) -> Option<Option<WindowId>> {
        Some(match self.found_at(at)? {
            Below::Surface(surface, _) => self.xdg.window(&self.xdg.base(&root_of(&surface))),
            Below::Border(window, _) | Below::Bar(window, _) => (!self.stashed(window)).then_some(window),
        })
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

    /// A button was pressed on a window. It is used at once, and comes to the front when the button is up or stays down. So
    /// what is dragged out of it early can go to the window that covers it.
    pub(crate) fn window_pressed(&mut self, window: WindowId) {
        self.forget_press();
        self.wm.crossed = false;
        self.apply(Command::Press(window));
        if self.settings.windows.raise != Either::This(Raise::Never) {
            let timer = self.after(STAYS_DOWN, Self::press_stays);
            self.wm.pressed = Some((window, timer));
        }
    }

    fn press_stays(&mut self) {
        let layout = self.desktop.layout();
        let came_up = self.wm.pressed.as_ref().map(|(window, _)| layout.above(*window)).unwrap_or_default();
        self.raise_pressed();
        self.wm.came_up = came_up;
    }

    /// Something is dragged out of a window that was pressed, and it lies where it did, or it could cover the one that this
    /// is for. Another hand can have pressed another one since.
    pub(crate) fn press_drags(&mut self, from: Option<WindowId>) {
        let is_from = |window| from.is_some_and(|from| self.desktop.layout().descends(from, window));
        if self.wm.pressed.as_ref().is_some_and(|(window, _)| is_from(*window)) {
            self.forget_press();
        } else if self.wm.came_up.iter().any(|(window, _)| is_from(*window)) {
            let came_up = std::mem::take(&mut self.wm.came_up);
            self.put_back(came_up);
        }
    }

    /// Puts windows under those that were over them.
    pub(crate) fn put_back(&mut self, windows: impl IntoIterator<Item = (WindowId, Vec<WindowId>)>) {
        for (window, under) in windows {
            self.apply(Command::Lower { window, under });
        }
    }

    /// The window under the hand comes to the front.
    pub(crate) fn raise_pressed(&mut self) {
        self.wm.came_up.clear();
        let Some(window) = self.forget_press() else { return };
        // Another window that has opened since stays in front of it.
        let layout = self.desktop.layout();
        let mut used = std::iter::successors(layout.focus(), |id| layout.window(*id)?.parent);
        if used.any(|id| id == window) {
            self.apply(Command::Raise(window));
        }
    }

    /// The window that was pressed stays where it is.
    fn forget_press(&mut self) -> Option<WindowId> {
        let (window, timer) = self.wm.pressed.take()?;
        self.cancel(timer);
        Some(window)
    }
}
