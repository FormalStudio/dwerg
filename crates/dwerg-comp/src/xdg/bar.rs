//! The room of the title bar that is drawn over a window whose app asked for one. The layout knows the window with its bar,
//! and its app is told a size without that.

use std::time::Duration;

use dwerg_layout::{Rect, Size, WindowId, WindowState};
use smithay::{
    reexports::{
        wayland_protocols::xdg::{
            decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode, shell::server::xdg_toplevel,
        },
        wayland_server::{Client, Resource, protocol::wl_surface::WlSurface},
    },
    wayland::compositor::{Barrier, add_blocker},
};

use super::{Entry, Toplevel};
use crate::{State, TimerId, surface::geometry};

/// How long an app has to draw for its new title bar.
const PATIENCE: Duration = Duration::from_millis(100);

/// The commits of a window between its app's request for another title bar and the picture that is for that one. Some apps
/// draw for it as soon as they have asked, and would be seen with two bars or with none.
pub(super) struct Switch {
    client: Client,
    held: Vec<Barrier>,
    /// The commit with the answer is made, and waits for its buffer by this number.
    answered: Option<Option<u64>>,
    timer: TimerId,
}

impl Entry {
    /// A size of the layout without the title bar that the app was told of last. A side of 0 is for the app to choose.
    pub(super) fn inner(&self, size: Size) -> Size {
        without(size, self.bar)
    }

    /// Whether the picture that was committed last goes under a title bar.
    pub(super) fn note_bar(&mut self) {
        self.barred = match &self.toplevel {
            Toplevel::Xdg(toplevel) => toplevel.with_committed_state(|state| {
                state.is_some_and(|state| {
                    let fullscreen = state.states.contains(xdg_toplevel::State::Fullscreen);
                    state.decoration_mode == Some(Mode::ServerSide) && !fullscreen
                })
            }),
            Toplevel::X11(_) if !self.mapped => self.wants_bar && !self.wanted.0.fullscreen,
            Toplevel::X11(_) if self.has_answered() => self.bar > 0.,
            Toplevel::X11(_) => self.barred,
        };
    }
}

/// A size without a title bar of this height.
pub(super) fn without(size: Size, bar: f64) -> Size {
    if size.height > 0. { Size::new(size.width, (size.height - bar).max(1.)) } else { size }
}

/// A limit of an app's as it is with a title bar, or none when it has none.
pub(super) fn with(size: Size, bar: f64) -> Size {
    if size.height > 0. { Size::new(size.width, size.height + bar) } else { size }
}

impl State {
    /// The height of the title bar that a window has in what is seen of it, or 0 without one.
    pub(crate) fn bar_height(&self, id: WindowId) -> f64 {
        let barred = self.xdg.windows.get(&id).is_some_and(|entry| entry.barred && !entry.borderless);
        if barred { self.settings.title_bar().height } else { 0. }
    }

    /// The height of the title bar over the size that its app was told last.
    pub(crate) fn told_bar(&self, id: WindowId) -> f64 {
        self.xdg.windows.get(&id).map_or(0., |entry| entry.bar)
    }

    /// The same for the picture that its app is asked for in a state.
    pub(super) fn bar_for(&self, entry: &Entry, state: &WindowState) -> f64 {
        if entry.wants_bar && !state.fullscreen { self.settings.title_bar().height } else { 0. }
    }

    /// The geometry of a window with its title bar, from the corner of its surface.
    pub(crate) fn window_geometry(&self, id: WindowId) -> Option<Rect> {
        let (own, bar) = (geometry(self.xdg.surface(id)?)?, self.bar_height(id));
        Some(Rect { y: own.y - bar, height: own.height + bar, ..own })
    }

    /// An app wants a title bar over its window, or none. It is answered in any case, and a window that is seen changes with
    /// the picture for the answer.
    pub(super) fn wants_bar(&mut self, surface: &WlSurface, wants: bool) {
        let Some(id) = self.xdg.window(surface) else { return };
        let Some(entry) = self.xdg.windows.get_mut(&id) else { return };
        entry.wants_bar = wants;
        if let Toplevel::Xdg(toplevel) = &entry.toplevel {
            let mode = if wants { Mode::ServerSide } else { Mode::ClientSide };
            toplevel.with_pending_state(|state| state.decoration_mode = Some(mode));
            // Before the first configure the answer goes with that one.
            if !toplevel.is_initial_configure_sent() {
                return;
            }
        }
        let (configures, asked, mapped) = (entry.configures, entry.resize, entry.mapped);
        if mapped {
            self.window_placed(id);
        } else if entry.toplevel.xdg().is_some() {
            self.configure_unmapped(id);
        }
        let Some(entry) = self.xdg.windows.get_mut(&id) else { return };
        if entry.configures == configures {
            entry.send(None);
        }
        if mapped && entry.resize != asked {
            self.switch_bar(id, surface);
        }
    }

    fn switch_bar(&mut self, id: WindowId, surface: &WlSurface) {
        let Some(client) = surface.client() else { return };
        let timer = self.after(PATIENCE, move |state| state.bar_switched(id));
        let Some(entry) = self.xdg.windows.get_mut(&id) else { return };
        let held = entry.switch.take().map(|before| (before.held, before.timer));
        let (held, before) = held.unzip();
        entry.switch = Some(Switch { client, held: held.unwrap_or_default(), answered: None, timer });
        if let Some(before) = before {
            self.cancel(before);
        }
    }

    /// Holds back a commit of a window whose title bar changes, until the one with the answer counts as well. `wait` is what
    /// that waits for by itself.
    pub(crate) fn hold_for_bar(&mut self, surface: &WlSurface, wait: Option<u64>) {
        let Some(id) = self.xdg.window(surface) else { return };
        let answers = self.xdg.answers(id);
        let switch = self.xdg.windows.get_mut(&id).and_then(|entry| entry.switch.as_mut());
        let Some(switch) = switch.filter(|switch| switch.answered.is_none()) else { return };
        if !answers {
            let barrier = Barrier::new(false);
            add_blocker(surface, barrier.clone());
            return switch.held.push(barrier);
        }
        switch.answered = Some(wait);
        if wait.is_none() {
            // Not now: the commit does not count yet.
            self.handle.insert_idle(move |state| state.bar_switched(id));
        }
    }

    /// What a commit waited for is ready. Those before it count with it.
    pub(crate) fn bar_buffer_ready(&mut self, wait: u64) {
        let is_it = |entry: &Entry| entry.switch.as_ref().is_some_and(|switch| switch.answered == Some(Some(wait)));
        if let Some(id) = self.xdg.windows.iter().find(|(_, entry)| is_it(entry)).map(|(id, _)| *id) {
            self.bar_switched(id);
        }
    }

    /// Lets the commits count that were held back.
    pub(super) fn bar_switched(&mut self, id: WindowId) {
        let Some(switch) = self.xdg.windows.get_mut(&id).and_then(|entry| entry.switch.take()) else { return };
        self.cancel(switch.timer);
        if !switch.held.is_empty() {
            switch.held.iter().for_each(Barrier::signal);
            self.apply_ready(&switch.client);
        }
    }
}
