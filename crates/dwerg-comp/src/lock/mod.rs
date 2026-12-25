//! The lock. Locked is a state of the compositor, and no surface or process is needed for it: from the moment it begins the
//! outputs show the lock's own surfaces over black and nothing else, and hands reach nothing but those. It ends when the
//! lock's process says so on the socket it inherited, and with nothing else (`docs/design/displays.md`, "The lock").

mod process;

use std::{collections::BTreeSet, time::Duration};

use dwerg_layout::OutputId;
use dwerg_protocol::server::dwerg_lock_v1::{self, DwergLockV1};
use dwerg_scene::{Color, NodeId};
use smithay::{
    input::pointer::CursorImageStatus,
    reexports::wayland_server::{
        Client, DataInit, DisplayHandle, Resource,
        backend::{ClientId, DisconnectReason},
        protocol::wl_surface::WlSurface,
    },
    utils::SERIAL_COUNTER,
    wayland::Dispatch2,
};

use crate::{State, desktop::Layer};

/// What is behind the lock's surfaces, and there without them.
pub(crate) const PLAIN: Color = Color { r: 0., g: 0., b: 0., a: 1. };

/// Whether the session is locked, and what it takes to unlock it.
#[derive(Default)]
pub struct Lock {
    /// None while the session is not locked.
    covers: Option<Covers>,
    process: process::LockProcess,
    /// The connection that can end the lock: that of the last process there was.
    client: Option<ClientId>,
    objects: Vec<DwergLockV1>,
}

/// How far the lock has come to be seen.
#[derive(Default)]
struct Covers {
    /// The outputs that have shown a frame which was drawn under this lock.
    shown: BTreeSet<OutputId>,
    /// All that show anything had, when it was last looked at.
    all: bool,
    /// Whoever asks logind has been told. It stays so when there is another display.
    told: bool,
}

impl State {
    /// Whether the session is locked. Everything that a window or somebody at the keyboard could gain by not knowing it asks
    /// this, and nothing keeps an answer of its own.
    pub fn is_locked(&self) -> bool {
        self.lock.covers.is_some()
    }

    /// Whether every output shows the lock, or black, or nothing. While another session has the displays, one that has not
    /// shown the lock may still show what was there before.
    pub fn shows_lock(&self) -> bool {
        self.lock.covers.as_ref().is_some_and(|covers| {
            let covered = |output: &OutputId| covers.shown.contains(output) || self.is_off(*output);
            self.outputs.lit().iter().all(covered) && !self.backend.shows_gone()
        })
    }

    /// Locks the session, for a key, the time without one, or a sleep. Without a program that could unlock it again nothing
    /// is locked, since nobody would come back in.
    pub fn lock(&mut self) {
        if !self.lock.process.is_known() {
            return tracing::error!("there is no program for the lock, so nothing is locked");
        }
        if self.begin_lock() {
            self.start_lock();
        }
    }

    /// Puts black over the session and takes the hands from it. False when it is so already.
    pub(crate) fn begin_lock(&mut self) -> bool {
        if self.is_locked() {
            return false;
        }
        self.lock.covers = Some(Covers::default());
        self.lock_outputs();
        self.lock_captures();
        self.take_hands_off();
        self.restart_frames();
        self.cover_changed();
        true
    }

    /// Whoever holds something lets go of it, and the keyboard and the pointer are with the lock or with nobody.
    fn take_hands_off(&mut self) {
        self.close_for_lock();
        self.dismiss_menus(true);
        self.dismiss_menus(false);
        self.empty_hands();
        self.end_drag();
        self.swipe_ended(true);
        self.pinch_ended(true);
        self.overview_press_cancelled(|_| true);
        let (serial, time) = (SERIAL_COUNTER.next_serial(), self.input_time());
        if let Some(pointer) = self.seats.pointer_handle() {
            // What an app has the pointer carry ends here, and its source hears of it.
            pointer.unset_grab(self, serial, time);
        }
        self.lose_fingers();
        if let Some(keyboard) = self.seats.keyboard_handle() {
            keyboard.unset_grab(self);
        }
        self.layout_of_lock(true);
        self.refresh_focus();
        self.look_below_pointer();
        self.swallow_buttons();
        // An app can have drawn it, and it would stay until the pointer finds something new.
        self.set_cursor(CursorImageStatus::default_named());
    }

    /// The session is there again.
    pub(crate) fn end_lock(&mut self) {
        if self.lock.covers.take().is_none() {
            return;
        }
        self.tell_locked(false);
        self.finish_lock_surfaces();
        self.lock_captures();
        self.layout_of_lock(false);
        self.shell_desktops().for_each(|to| self.send_question(to));
        self.refresh_focus();
        self.unlock_outputs();
        self.redraw_all();
    }

    /// What an output shows while the session is locked, for the picture and for what is under a hand alike, back to front.
    /// None while it is not.
    pub(crate) fn locked_nodes(&self, output: OutputId) -> Option<Vec<NodeId>> {
        let nodes = || self.desktop.layer(output, Layer::Lock).into_iter().chain(self.cursor_node(output)).collect();
        self.is_locked().then(nodes)
    }

    /// Whether an output has yet to show the lock, and may not rest before it does.
    pub(crate) fn owes_lock(&self, output: OutputId) -> bool {
        self.lock.covers.as_ref().is_some_and(|covers| !covers.shown.contains(&output))
    }

    /// A frame was seen that was drawn under this lock.
    pub(crate) fn lock_shown(&mut self, output: OutputId) {
        if let Some(covers) = &mut self.lock.covers
            && covers.shown.insert(output)
        {
            self.cover_changed();
        }
    }

    /// The pipe of an output is off. When it is on again it has another picture first.
    pub(crate) fn lock_dark(&mut self, output: OutputId) {
        if let Some(covers) = &mut self.lock.covers {
            covers.shown.remove(&output);
        }
    }

    /// An output has shown the lock, came or went, or went on or off.
    pub(crate) fn cover_changed(&mut self) {
        let outputs = self.outputs.lit();
        if let Some(covers) = &mut self.lock.covers {
            covers.shown.retain(|output| outputs.contains(output));
        }
        self.watch_lock();
        let all = self.shows_lock();
        let Some(covers) = &mut self.lock.covers else { return };
        if std::mem::replace(&mut covers.all, all) != all && all {
            self.lock.objects.iter().for_each(DwergLockV1::covered);
            if !std::mem::replace(&mut covers.told, true) {
                self.tell_locked(true);
            }
        }
    }

    /// A process that may end the lock has connected. One that came before can not any more.
    pub(crate) fn lock_connected(&mut self, client: ClientId) {
        self.drop_lock_client();
        self.lock.client = Some(client);
    }

    /// Ends the connection of the last process, and with it what it shows.
    fn drop_lock_client(&mut self) {
        self.lock_leaves_try();
        if let Some(client) = self.lock.client.take() {
            self.display.backend_handle().kill_client(client, DisconnectReason::ConnectionClosed);
        }
    }

    /// Whether a surface belongs to the process that may end the lock.
    pub(crate) fn is_locks(&self, surface: &WlSurface) -> bool {
        surface.client().is_some_and(|client| Some(client.id()) == self.lock.client)
    }

    pub(crate) fn add_lock_object(&mut self, object: DwergLockV1) {
        if self.shows_lock() {
            object.covered();
        }
        self.lock.objects.push(object);
    }
}

/// What ends the lock, for the process that shows it.
pub(crate) struct LockObject;

impl Dispatch2<DwergLockV1, State> for LockObject {
    fn request(
        &self,
        state: &mut State,
        client: &Client,
        object: &DwergLockV1,
        request: dwerg_lock_v1::Request,
        _: &DisplayHandle,
        _: &mut DataInit<'_, State>,
    ) {
        // One of an earlier lock can still be on its way out.
        if !state.is_locked() || state.lock.client != Some(client.id()) {
            return;
        }
        match request {
            dwerg_lock_v1::Request::Trying { milliseconds, named } => {
                state.lock_tries(Duration::from_millis(milliseconds.into()), named != 0);
            }
            dwerg_lock_v1::Request::Wrong => {
                let wait = state.lock_refused();
                object.wait(wait.as_millis() as u32);
            }
            dwerg_lock_v1::Request::Unlock => {
                state.end_lock();
                state.lock_ends();
            }
            _ => {}
        }
    }

    fn destroyed(&self, state: &mut State, _: ClientId, object: &DwergLockV1) {
        state.lock.objects.retain(|other| other != object);
    }
}
