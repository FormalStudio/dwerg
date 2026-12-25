//! Apps that do not read what they are told. A mouse says something 8,000 times a second, and what nobody reads would have
//! the client ended in a few seconds, for no more than a pointer that goes over a window that hangs. So for a client that is
//! behind, motion is added up until it reads again, or until it has to hear of something else after it.

use std::{
    collections::HashMap,
    ffi::{c_int, c_void},
    os::fd::BorrowedFd,
    time::Duration,
};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use smithay::{
    input::pointer::{MotionEvent, PointerHandle, RelativeMotionEvent},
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
}

/// The motion that a surface has not heard of.
struct Waiting {
    surface: WlSurface,
    motion: Option<(Focus, MotionEvent)>,
    relative: Option<RelativeMotionEvent>,
    timer: TimerId,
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

impl State {
    /// Whether the client of a surface does not read, so that motion has to wait.
    fn is_behind(&mut self, surface: &WlSurface) -> bool {
        let Some(client) = surface.client().map(|client| client.id()) else { return false };
        if has_room(surface) {
            self.seats.behind.late.remove(&client);
            self.catch_up();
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
        if self.seats.behind.waiting.as_ref().is_some_and(|waiting| waiting.surface != *surface) {
            self.catch_up();
        }
        let waiting = self.seats.behind.waiting.take().unwrap_or_else(|| {
            let timer = self.after(AGAIN, Self::look_behind);
            Waiting { surface: surface.clone(), motion: None, relative: None, timer }
        });
        self.seats.behind.waiting.insert(waiting)
    }

    fn look_behind(&mut self) {
        let Some(waiting) = &self.seats.behind.waiting else { return };
        if has_room(&waiting.surface) {
            return self.catch_up();
        }
        let timer = self.after(AGAIN, Self::look_behind);
        self.seats.behind.waiting.iter_mut().for_each(|waiting| waiting.timer = timer);
    }

    /// Tells of the motion that has waited.
    pub(crate) fn catch_up(&mut self) {
        let Some(Waiting { surface, motion, relative, timer }) = self.seats.behind.waiting.take() else { return };
        self.cancel(timer);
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
        pointer.frame(self);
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
        let stays = has.filter(|has| pointer.is_grabbed() || focus.as_ref().is_some_and(|(to, _)| to == has));
        if let Some(on) = stays
            && self.is_behind(&on)
        {
            self.waiting_for(&on).motion = Some((focus, event));
            return;
        }
        self.catch_up();
        pointer.motion(self, focus, &event);
        pointer.frame(self);
    }
}
