//! `xdg-toplevel-drag-v1`: a window that goes along with what its app gives, as a tab that is torn off does. The window
//! manager has it in the same hand, so it comes loose, snaps and goes back as any window that is moved.

use std::time::Duration;

use dwerg_anim::Time;
use dwerg_layout::{Command, Point, WindowId};
use smithay::{
    reexports::{
        wayland_protocols::xdg::toplevel_drag::v1::server::{
            xdg_toplevel_drag_manager_v1::{self, XdgToplevelDragManagerV1},
            xdg_toplevel_drag_v1::{self, XdgToplevelDragV1},
        },
        wayland_server::{
            Client, DataInit, DisplayHandle, New, Resource,
            backend::{ClientId, GlobalId},
            protocol::wl_data_source::WlDataSource,
        },
    },
    wayland::{Dispatch2, GlobalDispatch2},
};

use super::Party;
use crate::State;

/// How long a window that was let go of before it had opened can come up in front.
const OPENS: Duration = Duration::from_secs(2);

/// The global, and the drags that can have a window.
pub(super) struct Tows {
    _global: GlobalId,
    all: Vec<Tow>,
    /// Those that were let go of before they had opened.
    late: Vec<Late>,
}

struct Late {
    window: WindowId,
    /// Where it belongs.
    corner: Point,
    /// Until when it opens in front, as long as the user stays with the window that was in use after the drop.
    until: Time,
    used: Option<WindowId>,
}

struct Tow {
    object: XdgToplevelDragV1,
    source: WlDataSource,
    /// The window, and where the hand has it, without its title bar.
    window: Option<(WindowId, Point)>,
    /// It is what is carried now.
    held: bool,
}

impl Tows {
    pub fn new(display: &DisplayHandle) -> Self {
        let global = display.create_global::<State, XdgToplevelDragManagerV1, _>(1, Manager);
        Self { _global: global, all: Vec::new(), late: Vec::new() }
    }

    fn held(&self) -> Option<&Tow> {
        self.all.iter().find(|tow| tow.held)
    }

    /// A hand is about to carry what a source has, and its window with it. No target is looked for before this is known.
    pub fn begin(&mut self, source: &WlDataSource) {
        self.all.iter_mut().filter(|tow| tow.source == *source).for_each(|tow| tow.held = true);
    }

    fn end(&mut self) -> Option<WindowId> {
        let tow = self.all.iter_mut().find(|tow| tow.held)?;
        tow.held = false;
        tow.window.take().map(|(window, _)| window)
    }
}

impl State {
    /// Whether a window can go along with what is carried.
    pub(super) fn tows(&self) -> bool {
        self.drag.tows.held().is_some()
    }

    /// The window that goes along with what is carried.
    pub(super) fn towed(&self) -> Option<WindowId> {
        self.drag.tows.held()?.window.map(|(window, _)| window)
    }

    /// Whether a window goes along with what is carried, itself or with the one it is a dialog of. Nothing is dropped on it.
    pub(crate) fn is_towed(&self, window: WindowId) -> bool {
        let layout = self.desktop.layout();
        self.towed().is_some_and(|towed| window == towed || layout.descends(window, layout.whole_of(towed)))
    }

    /// Whether the hand has a window along: the one that was attached, or the one that this was a part of then. It has none
    /// when another hand had one first.
    fn has_along(&self) -> bool {
        self.drag.held.as_ref().is_some_and(|drag| self.holds_window(drag.holder))
    }

    /// Gives the window of what is carried to the hand that has that, when it has opened.
    pub(super) fn tow(&mut self) {
        let Some((window, inside)) = self.drag.tows.held().and_then(|tow| tow.window) else { return };
        let Some(drag) = self.drag.held.as_ref().filter(|drag| drag.is_held()) else { return };
        let (holder, hand) = (drag.holder, drag.hand());
        let Party::App(parcel) = &drag.party else { return };
        let pressed = (self.xdg.window(&self.base_of(&parcel.origin)) == Some(window)).then_some(parcel.pressed);
        let Some(rect) = self.desktop.layout().window(window).map(|window| window.rect) else {
            // It has heard of a size for a place that it does not get.
            return self.configure_again(window);
        };
        self.apply(Command::ActivateWindow(window));
        let from = pressed.unwrap_or(Point::new(rect.x + inside.x, rect.y + self.bar_height(window) + inside.y));
        if self.take_along(window, holder, from, pressed.is_none()) {
            self.window_dragged(hand);
        }
    }

    /// Where the corner of a window belongs that opens while a hand has it, or after one had.
    pub(crate) fn corner_in_hand(&self, window: WindowId) -> Option<Point> {
        let late = self.drag.tows.late.iter().find(|late| late.window == window).map(|late| late.corner);
        let inside = self.drag.tows.held().and_then(|tow| tow.window).filter(|(towed, _)| *towed == window);
        late.or_else(|| {
            let ((_, inside), hand) = inside.zip(self.object_held_at())?;
            let corner = Point::new(hand.x - inside.x, hand.y - inside.y - self.bar_height(window));
            let area = self.output_at(hand).and_then(|output| self.desktop.layout().work_area(output));
            Some(Point::new(corner.x.round(), corner.y.round().max(area.map_or(f64::MIN, |area| area.y))))
        })
    }

    /// Whether a window that opens is the one the user has in the hand, or had there just now and used no other one since.
    pub(crate) fn opens_in_hand(&self, window: WindowId) -> bool {
        let (now, used) = (self.now(), self.desktop.layout().focus());
        let is_in_front = |late: &Late| late.window == window && now < late.until && late.used == used;
        self.towed() == Some(window) || self.drag.tows.late.iter().any(is_in_front)
    }

    /// A window has opened.
    pub(crate) fn tow_opened(&mut self, window: WindowId) {
        self.drag.tows.late.retain(|late| late.window != window);
        if self.towed() == Some(window) {
            self.tow();
        }
    }

    /// A window is gone or shows nothing any more, which takes it off the drag.
    pub(crate) fn tow_lost(&mut self, window: WindowId) {
        self.drag.tows.late.retain(|late| late.window != window);
        // What it is a dialog of stays where it is.
        if self.towed() == Some(window) && self.has_along() && !self.is_in_hand(window) {
            self.drop_window();
        }
        for tow in &mut self.drag.tows.all {
            tow.window.take_if(|(towed, _)| *towed == window);
        }
    }

    /// The hand let go, and the window stays where that is. When a target takes what was carried, no edge of a display
    /// counts.
    pub(super) fn set_down_tow(&mut self, is_taken: bool) {
        let corner = self.towed().and_then(|window| self.corner_in_hand(window));
        let Some(window) = self.drag.tows.end() else { return };
        if self.has_along() {
            if is_taken {
                self.end_mark();
            }
            self.drop_window();
        } else if self.desktop.layout().window(window).is_none() {
            let (until, used) = (self.now() + OPENS, self.desktop.layout().focus());
            self.drag.tows.late.extend(corner.map(|corner| Late { window, corner, until, used }));
        }
    }

    /// Somebody took what was carried and is used now, which is not the user's going somewhere else.
    pub(super) fn tow_opens_over_target(&mut self, along: Option<WindowId>) {
        let used = self.desktop.layout().focus();
        let late = self.drag.tows.late.iter_mut().filter(|late| Some(late.window) == along);
        late.for_each(|late| late.used = used);
    }

    /// It is not let go anywhere, and the window goes back.
    pub(super) fn take_tow_back(&mut self) {
        if self.drag.tows.end().is_some() && self.has_along() {
            self.return_window();
        }
    }
}

struct Manager;

impl GlobalDispatch2<XdgToplevelDragManagerV1, State> for Manager {
    fn bind(
        &self,
        _: &mut State,
        _: &DisplayHandle,
        _: &Client,
        resource: New<XdgToplevelDragManagerV1>,
        init: &mut DataInit<'_, State>,
    ) {
        init.init(resource, Manager);
    }
}

impl Dispatch2<XdgToplevelDragManagerV1, State> for Manager {
    fn request(
        &self,
        state: &mut State,
        _: &Client,
        manager: &XdgToplevelDragManagerV1,
        request: xdg_toplevel_drag_manager_v1::Request,
        _: &DisplayHandle,
        init: &mut DataInit<'_, State>,
    ) {
        let xdg_toplevel_drag_manager_v1::Request::GetXdgToplevelDrag { id, data_source } = request else { return };
        let object = init.init(id, Along);
        let has_begun = state.drag.begun.contains(&data_source);
        let tows = &mut state.drag.tows.all;
        if has_begun || tows.iter().any(|tow| tow.source == data_source) {
            let error = xdg_toplevel_drag_manager_v1::Error::InvalidSource;
            return manager.post_error(error, "the source has an object for this already, or its drag has begun");
        }
        tows.push(Tow { object, source: data_source, window: None, held: false });
    }
}

struct Along;

impl Dispatch2<XdgToplevelDragV1, State> for Along {
    fn request(
        &self,
        state: &mut State,
        _: &Client,
        object: &XdgToplevelDragV1,
        request: xdg_toplevel_drag_v1::Request,
        _: &DisplayHandle,
        _: &mut DataInit<'_, State>,
    ) {
        let window = match &request {
            xdg_toplevel_drag_v1::Request::Attach { toplevel, .. } => state.xdg.of_toplevel(toplevel),
            _ => None,
        };
        let Some(tow) = state.drag.tows.all.iter_mut().find(|tow| tow.object == *object) else { return };
        match request {
            xdg_toplevel_drag_v1::Request::Attach { x_offset, y_offset, .. } => {
                if tow.window.is_some() {
                    let error = xdg_toplevel_drag_v1::Error::ToplevelAttached;
                    return object.post_error(error, "the drag has a window");
                }
                tow.window = window.map(|window| (window, Point::new(x_offset.into(), y_offset.into())));
                if tow.held {
                    state.tow();
                }
            }
            xdg_toplevel_drag_v1::Request::Destroy if tow.held => {
                object.post_error(xdg_toplevel_drag_v1::Error::OngoingDrag, "what it is for is still carried");
            }
            _ => {}
        }
    }

    fn destroyed(&self, state: &mut State, _: ClientId, object: &XdgToplevelDragV1) {
        if state.drag.tows.held().is_some_and(|tow| tow.object == *object) {
            state.set_down_tow(false);
        }
        state.drag.tows.all.retain(|tow| tow.object != *object);
    }
}
