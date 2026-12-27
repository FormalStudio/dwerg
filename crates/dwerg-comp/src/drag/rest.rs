//! A hand that stays where it is with what an app gave it. The window below comes to the front, a preview opens its window,
//! and a workspace that is only seen from the side comes to the front, so that every place there is can be reached.

use std::time::Duration;

use dwerg_layout::{Command, Point, View, WindowId, WorkspaceId};
use dwerg_settings::Either;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;

use super::Party;
use crate::{State, TimerId, seat::Below};

/// How far a hand that rests can go.
const SLACK: f64 = 8.;

#[derive(Default)]
pub(super) struct Rests {
    rest: Option<Rest>,
    /// The windows that came to the front, the last one first, and what was over each.
    raised: Vec<(WindowId, Vec<WindowId>)>,
}

struct Rest {
    on: Place,
    at: Point,
    /// Until it has been long enough. It is not again before the hand has left.
    timer: Option<TimerId>,
}

#[derive(Clone, Copy, PartialEq)]
enum Place {
    Window(WindowId),
    Preview(WindowId),
    Workspace(WorkspaceId),
}

impl State {
    /// The hand moved, or what is below it did.
    pub(super) fn look_for_rest(&mut self) {
        let Some(hand) = self.object_held_at() else { return };
        let on = self.place_below(hand);
        let stays = |rest: &Rest| Some(rest.on) == on && (rest.at.x - hand.x).hypot(rest.at.y - hand.y) <= SLACK;
        if self.drag.rests.rest.as_ref().is_some_and(stays) {
            return;
        }
        self.forget_rest();
        let drag = &self.settings.drag;
        let delay = if matches!(on, Some(Place::Window(_))) { drag.raise_delay } else { drag.spring_delay };
        if let (Some(on), Either::That(delay)) = (on, delay) {
            let timer = self.after(Duration::from_millis(delay.into()), Self::rested);
            self.drag.rests.rest = Some(Rest { on, at: hand, timer: Some(timer) });
        }
    }

    fn place_below(&self, hand: Point) -> Option<Place> {
        if self.desktop.view() == View::Desktop {
            return self.window_under(hand)?.map(Place::Window);
        }
        match self.found_at(hand) {
            Some(Below::Surface(surface, point)) => self.preview_of(&surface, point).map(Place::Preview),
            Some(Below::Border(window, _) | Below::Bar(window, _)) => {
                Some(Place::Preview(self.desktop.layout().whole_of(window)))
            }
            None => {
                let (output, workspace) = self.workspace_at(hand)?;
                let is_beside = self.desktop.layout().active_workspace(output) != Some(workspace);
                is_beside.then_some(Place::Workspace(workspace))
            }
        }
    }

    /// The window that what is carried comes from.
    fn window_of_parcel(&self) -> Option<WindowId> {
        let Party::App(parcel) = &self.drag.held.as_ref()?.party else { return None };
        Some(self.desktop.layout().whole_of(self.xdg.window(&self.base_of(&parcel.origin))?))
    }

    fn rested(&mut self) {
        let Some(rest) = &mut self.drag.rests.rest else { return };
        rest.timer = None;
        match rest.on {
            Place::Window(window) => self.raise_for_drag(window),
            Place::Preview(window) => {
                self.show(View::Desktop);
                let workspace = self.desktop.layout().window(window).map(|window| window.workspace);
                if let Some(workspace) = workspace.filter(|_| !self.desktop.layout().is_visible(window)) {
                    self.apply(Command::ActivateWorkspace(workspace));
                }
                self.raise_for_drag(window);
            }
            Place::Workspace(workspace) => self.apply(Command::ActivateWorkspace(workspace)),
        }
    }

    /// Brings a window to the front until the drag is over. It gets the focus only when something is dropped on it. The one
    /// that the drag comes from stays where it is, or it would cover those that this can be for.
    fn raise_for_drag(&mut self, window: WindowId) {
        let layout = self.desktop.layout();
        let is_own = self.window_of_parcel().is_some_and(|own| layout.descends(window, own));
        if !is_own && layout.is_covered(window) {
            let over = layout.above(window);
            self.drag.rests.raised.splice(0..0, over);
            self.apply(Command::Raise(window));
        }
    }

    fn forget_rest(&mut self) {
        if let Some(timer) = self.drag.rests.rest.take().and_then(|rest| rest.timer) {
            self.cancel(timer);
        }
    }

    /// The drag is over, and what came to the front for it goes back. A window that the user went to meanwhile stays.
    pub(super) fn rest_ends(&mut self) {
        self.forget_rest();
        let raised = std::mem::take(&mut self.drag.rests.raised);
        let layout = self.desktop.layout();
        let is_used = |window| layout.focus().is_some_and(|focus| layout.descends(focus, window));
        let back: Vec<_> = raised.into_iter().filter(|(window, _)| !is_used(*window)).collect();
        self.put_back(back);
    }

    /// Something was dropped on a surface. Its window is the one in use then, also when that was only its preview: the app
    /// can have a question, and nothing in a preview can be answered.
    ///
    /// A window that went along is used after it, and so stays in front: a browser also takes a tab over its page, where that
    /// stays a window of its own.
    pub(super) fn use_target(&mut self, surface: &WlSurface, along: Option<WindowId>) {
        let Some(over) = self.xdg.window(&self.base_of(surface)) else { return };
        if self.desktop.view() != View::Desktop {
            self.show(View::Desktop);
        }
        self.apply(Command::ActivateWindow(over));
        if let Some(window) = along {
            self.apply(Command::ActivateWindow(window));
        }
    }
}
