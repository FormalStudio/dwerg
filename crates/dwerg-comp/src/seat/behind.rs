//! Apps that do not read what they are told. A mouse says something 8,000 times a second, and what nobody reads would have
//! the client ended in a few seconds, for no more than a pointer that goes over a window that hangs. Fingers that scroll or
//! move on a screen take a minute. So for a client that is behind, motion and scrolling are added up until it reads again,
//! or until it has to hear of something else after them.

use std::{
    collections::HashMap,
    ffi::{c_int, c_void},
    os::fd::BorrowedFd,
    time::Duration,
};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use smithay::{
    input::{
        pointer::{AxisFrame, MotionEvent, PointerHandle, RelativeMotionEvent},
        tablet::tool::{self, TabletToolHandle},
        touch,
    },
    reexports::wayland_server::{Resource, backend::ClientId, protocol::wl_surface::WlSurface},
    utils::{Logical, Point},
};

use crate::{State, TimerId};

/// This many motions are sent on to a client whose socket has no room, so that one that is only slow to draw gets each of
/// them. Each time the mouse moves makes two, one that is relative and one that is not. They take an eighth of a second to
/// come from the fastest, and a small part of [`crate::state::MOST_UNREAD`].
const MOST_LATE: u32 = 2048;
/// How long it is until the socket is looked at again.
const AGAIN: Duration = Duration::from_millis(50);
/// The most of a way that is sent as one motion. The protocol's numbers end at 2^23.
const FARTHEST: f64 = 4_000_000.;

type Focus = Option<(WlSurface, Point<f64, Logical>)>;

#[derive(Default)]
pub(super) struct Behind {
    /// The motions that there were for each client whose socket had no room, since it last had.
    late: HashMap<ClientId, u32>,
    waiting: Option<Waiting>,
    /// Where each finger on a screen is that the surface it was put on has not heard of.
    pub(super) fingers: Vec<(WlSurface, touch::MotionEvent)>,
    /// Where the tool of a tablet is that the surface below it has not heard of.
    tool: Option<(TabletToolHandle<State>, WlSurface, Focus, tool::MotionEvent)>,
    /// There while something waits.
    timer: Option<TimerId>,
}

/// What the pointer did that a surface has not heard of.
struct Waiting {
    surface: WlSurface,
    motion: Option<(Focus, MotionEvent)>,
    relative: Option<RelativeMotionEvent>,
    scroll: Option<AxisFrame>,
}

// The Wayland crates may open the library while running, so they do not link it for certain.
#[link(name = "wayland-server")]
unsafe extern "C" {
    // Of libwayland-server, which has no other way to tell that a client does not read.
    fn wl_resource_get_client(resource: *mut c_void) -> *mut c_void;
    fn wl_client_get_fd(client: *mut c_void) -> c_int;
}

/// Whether the socket of a surface's client takes more. It does as long as a quarter of it is not filled.
fn has_room(surface: &WlSurface) -> bool {
    let resource = surface.id().as_ptr().cast::<c_void>();
    if resource.is_null() {
        return true;
    }
    // SAFETY: the resource is there, and its client as long as it is. The socket is open until the client is gone, which
    // nothing here does.
    let socket = unsafe { BorrowedFd::borrow_raw(wl_client_get_fd(wl_resource_get_client(resource))) };
    let mut asked = [PollFd::new(&socket, PollFlags::OUT)];
    poll(&mut asked, Some(&Timespec::default())).is_ok_and(|ready| ready > 0)
}

/// Two of the same source as one.
fn added(before: &AxisFrame, after: AxisFrame) -> AxisFrame {
    let way = |a: f64, b: f64| (a + b).clamp(-FARTHEST, FARTHEST);
    let axis = (way(before.axis.0, after.axis.0), way(before.axis.1, after.axis.1));
    let v120 = match (before.v120, after.v120) {
        (Some(a), Some(b)) => Some((a.0.saturating_add(b.0), a.1.saturating_add(b.1))),
        (a, b) => a.or(b),
    };
    // An axis that did not move in the last one is said to go its usual way there.
    let direction = |moved: f64, a, b| if moved == 0. { a } else { b };
    let relative_direction = (
        direction(after.axis.0, before.relative_direction.0, after.relative_direction.0),
        direction(after.axis.1, before.relative_direction.1, after.relative_direction.1),
    );
    AxisFrame { axis, v120, relative_direction, ..after }
}

impl State {
    /// Whether the client of a surface does not read, so that motion has to wait.
    fn is_behind(&mut self, surface: &WlSurface) -> bool {
        let Some(client) = surface.client().map(|client| client.id()) else { return false };
        if has_room(surface) {
            self.seats.behind.late.remove(&client);
            self.catch_up_with(surface);
            return false;
        }
        if !self.seats.behind.late.contains_key(&client) {
            let clients = self.display.backend_handle();
            self.seats.behind.late.retain(|client, _| clients.get_client_data(client.clone()).is_ok());
        }
        let late = self.seats.behind.late.entry(client).or_default();
        *late = late.saturating_add(1);
        *late > MOST_LATE
    }

    fn waiting_for(&mut self, surface: &WlSurface) -> &mut Waiting {
        if let Some(other) = self.seats.behind.waiting.as_ref().filter(|waiting| waiting.surface != *surface) {
            self.catch_up_with(&other.surface.clone());
        }
        self.wait_for_room();
        let none = || Waiting { surface: surface.clone(), motion: None, relative: None, scroll: None };
        self.seats.behind.waiting.get_or_insert_with(none)
    }

    fn wait_for_room(&mut self) {
        if self.seats.behind.timer.is_none() {
            self.seats.behind.timer = Some(self.after(AGAIN, Self::look_behind));
        }
    }

    fn look_behind(&mut self) {
        self.seats.behind.timer = None;
        self.catch_up_where(has_room);
        let behind = &self.seats.behind;
        if behind.waiting.is_some() || behind.tool.is_some() || !behind.fingers.is_empty() {
            self.wait_for_room();
        }
    }

    /// Tells of everything that has waited.
    pub(crate) fn catch_up(&mut self) {
        self.catch_up_where(|_| true);
    }

    /// Tells the client of a surface of what has waited for it. The others go on waiting, since one that hangs must not
    /// be told more because somebody else is used.
    pub(super) fn catch_up_with(&mut self, surface: &WlSurface) {
        self.catch_up_where(|other| other.id().same_client_as(&surface.id()));
    }

    /// Tells some of the surfaces of what has waited for them.
    fn catch_up_where(&mut self, may: impl Fn(&WlSurface) -> bool) {
        let behind = &mut self.seats.behind;
        let waiting = behind.waiting.take_if(|waiting| may(&waiting.surface));
        let fingers: Vec<_> = behind.fingers.extract_if(.., |(surface, _)| may(surface)).collect();
        let tool = behind.tool.take_if(|(_, surface, ..)| may(surface));
        if behind.waiting.is_none()
            && behind.tool.is_none()
            && behind.fingers.is_empty()
            && let Some(timer) = behind.timer.take()
        {
            self.cancel(timer);
        }
        if let Some(waiting) = waiting {
            self.tell_of(waiting);
        }
        if let Some(touch) = self.seats.touch_handle().filter(|_| !fingers.is_empty()) {
            fingers.iter().for_each(|(_, event)| touch.motion(self, None, event));
            touch.frame(self);
        }
        if let Some((tool, _, focus, event)) = tool {
            tool.motion(self, focus, &event);
            tool.axis(self, self.tool_axes());
            tool.frame(self, event.time);
        }
    }

    fn tell_of(&mut self, Waiting { surface, motion, relative, scroll }: Waiting) {
        let Some(pointer) = self.seats.pointer_handle() else { return };
        if pointer.current_focus() != Some(surface) {
            return;
        }
        if let Some(RelativeMotionEvent { delta, delta_unaccel, time }) = relative {
            let most =
                [delta.x, delta.y, delta_unaccel.x, delta_unaccel.y].into_iter().fold(0., |a: f64, b| a.max(b.abs()));
            let parts = (most / FARTHEST).ceil().max(1.);
            let part = RelativeMotionEvent {
                delta: delta.upscale(1. / parts),
                delta_unaccel: delta_unaccel.upscale(1. / parts),
                time,
            };
            (0..parts as u32).for_each(|_| pointer.relative_motion(self, None, &part));
        }
        if let Some((focus, event)) = motion {
            pointer.motion(self, focus, &event);
        }
        // What scrolled on the way is told of at its end. It is still the same surface.
        if let Some(frame) = scroll {
            pointer.axis(self, frame);
        }
        pointer.frame(self);
    }

    /// Tells the surface that has the pointer that a wheel turned or fingers scrolled.
    pub(super) fn send_scroll(&mut self, pointer: &PointerHandle<Self>, frame: AxisFrame) {
        let stops = frame.stop.0 || frame.stop.1;
        let on = pointer.current_focus();
        let Some(on) = on.as_ref().filter(|on| !stops && self.is_behind(on)) else {
            if let Some(on) = &on {
                self.catch_up_with(on);
            }
            pointer.axis(self, frame);
            return pointer.frame(self);
        };
        if self.waiting_for(on).scroll.as_ref().is_some_and(|before| before.source != frame.source) {
            self.catch_up_with(on);
        }
        let scroll = &mut self.waiting_for(on).scroll;
        *scroll = Some(match scroll.take() {
            Some(before) => added(&before, frame),
            None => frame,
        });
    }

    /// Tells the surface that a finger was put on where it is now.
    pub(super) fn send_finger(&mut self, on: Option<&WlSurface>, event: touch::MotionEvent) {
        let Some(touch) = self.seats.touch_handle() else { return };
        let Some(on) = on.filter(|on| self.is_behind(on)) else {
            touch.motion(self, None, &event);
            return touch.frame(self);
        };
        self.wait_for_room();
        let fingers = &mut self.seats.behind.fingers;
        fingers.retain(|(_, before)| before.slot != event.slot);
        fingers.push((on.clone(), event));
    }

    /// Whether a surface that the tool goes on over is told of that later.
    pub(super) fn tool_waits(
        &mut self,
        tool: &TabletToolHandle<Self>,
        focus: Focus,
        event: &tool::MotionEvent,
    ) -> bool {
        let Some(on) = focus.as_ref().map(|(on, _)| on.clone()).filter(|on| self.is_behind(on)) else { return false };
        self.wait_for_room();
        self.seats.behind.tool = Some((tool.clone(), on, focus, event.clone()));
        true
    }

    pub(super) fn has_tool_waiting(&self) -> bool {
        self.seats.behind.tool.is_some()
    }

    pub(super) fn forget_tool_waiting(&mut self) {
        self.seats.behind.tool = None;
    }

    /// Tells the surface that has the pointer how far the mouse went.
    pub(crate) fn send_relative(&mut self, pointer: &PointerHandle<Self>, event: &RelativeMotionEvent) {
        let Some(on) = pointer.current_focus() else { return };
        if !self.is_behind(&on) {
            return pointer.relative_motion(self, None, event);
        }
        let before = &mut self.waiting_for(&on).relative;
        let (delta, raw) = before.as_ref().map(|before| (before.delta, before.delta_unaccel)).unwrap_or_default();
        let (delta, delta_unaccel) = (delta + event.delta, raw + event.delta_unaccel);
        *before = Some(RelativeMotionEvent { delta, delta_unaccel, time: event.time });
    }

    /// The end of motion that has no place.
    pub(crate) fn end_relative(&mut self, pointer: &PointerHandle<Self>) {
        if self.seats.behind.waiting.is_none() {
            pointer.frame(self);
        }
    }

    /// Tells a surface where the pointer is in it, and the one before that it is not there any more.
    pub(super) fn send_place(&mut self, pointer: &PointerHandle<Self>, focus: Focus, event: MotionEvent) {
        let has = pointer.current_focus();
        // What was pressed on keeps the pointer, whatever is under it.
        let stays = has.as_ref().filter(|has| pointer.is_grabbed() || focus.as_ref().is_some_and(|(to, _)| to == *has));
        if let Some(on) = stays
            && self.is_behind(on)
        {
            self.waiting_for(on).motion = Some((focus, event));
            return;
        }
        if let Some(has) = &has {
            self.catch_up_with(has);
        }
        pointer.motion(self, focus, &event);
        pointer.frame(self);
    }
}

#[cfg(test)]
mod tests {
    use smithay::{
        backend::input::{Axis, AxisRelativeDirection::Inverted, InputTime},
        input::pointer::AxisFrame,
    };

    use super::added;

    #[test]
    fn an_axis_keeps_the_direction_of_the_frame_that_moved_it() {
        let down = AxisFrame::new(InputTime::from_millis(1))
            .value(Axis::Vertical, 2.)
            .relative_direction(Axis::Vertical, Inverted);
        let right = AxisFrame::new(InputTime::from_millis(2))
            .value(Axis::Horizontal, 3.)
            .relative_direction(Axis::Horizontal, Inverted);
        let both = added(&down, right);
        assert_eq!((both.axis, both.relative_direction), ((3., 2.), (Inverted, Inverted)));
    }
}
