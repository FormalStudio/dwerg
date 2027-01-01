//! The lock. Locked is a state of the compositor, and no surface or process is needed for it: from the moment it begins the
//! outputs show the lock's own surfaces over black and nothing else, and hands reach nothing but those. It ends when the
//! lock's process says so on the socket it inherited, and with nothing else (`docs/design/displays.md`, "The lock").

mod handover;
mod passage;
mod process;
mod session;
mod sleep;

use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

use dwerg_anim::Time;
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

pub(crate) use self::{
    handover::displays_of_last,
    sleep::{LidSwitch, Night},
};
use crate::{Error, State, TimerId, backend::OutputInfo, desktop::Layer};

/// A display that has not shown the lock by then is switched off, since the session is on it still, and is lit again after as
/// long: a driver that takes no frame can still take a mode.
const REFUSES: Duration = Duration::from_secs(1);

/// What is behind the lock's surfaces, and there without them.
pub(crate) const PLAIN: Color = Color { r: 0., g: 0., b: 0., a: 1. };

/// What locks the session, for the log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// Nobody was there, and the displays went dark.
    Idle,
    /// The keys for it.
    Key,
    /// The user asked the shell for it.
    Shell,
    /// The same for logind, as `loginctl lock-session` does.
    Logind,
    /// A program on the session's bus, which knows GNOME's lock.
    Bus,
    /// The machine is about to sleep.
    Sleep,
    /// The lid was closed.
    Lid,
    /// The screensaver began.
    Screensaver,
}

/// Whether the session is locked, and what it takes to unlock it.
#[derive(Default)]
pub struct Lock {
    /// None while the session is not locked.
    covers: Option<Covers>,
    process: process::LockProcess,
    ending: Option<session::Ending>,
    handover: handover::Handover,
    /// The connection that can end the lock: that of the last process there was.
    client: Option<ClientId>,
    objects: Vec<DwergLockV1>,
    /// They were told last that a program is given pictures of it.
    seen: bool,
    /// The desktop on its way behind the lock, or back.
    passage: Option<passage::Passage>,
    /// The wallpaper behind the lock's surfaces, on each output.
    papers: BTreeMap<OutputId, NodeId>,
    /// The lock came with a motion, and so do its surfaces, from this moment on.
    comes: Option<Time>,
    /// There is no session behind it: this is the login screen.
    greets: bool,
    /// Where the pointer was when it began, or somebody pressed since. The keyboard is with its surface.
    used: Option<OutputId>,
    /// When somebody came back last: the machine woke, a dark display was lit, or the lock ended.
    back: Option<Time>,
}

/// How far the lock has come to be seen.
#[derive(Default)]
struct Covers {
    /// Until the first key or press on the lock after a resume.
    resumed: Option<Time>,
    /// The outputs that have shown a frame which was drawn under this lock.
    shown: BTreeSet<OutputId>,
    /// All that show anything had, when it was last looked at.
    all: bool,
    /// Whoever asks logind has been told. It stays so when there is another display.
    told: bool,
    /// When a display that has not shown it is switched off.
    late: BTreeMap<OutputId, TimerId>,
    /// Those that were.
    put_out: BTreeSet<OutputId>,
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
            let outputs = self.outputs.lit();
            let covered = |output: &OutputId| covers.shown.contains(output) || self.is_off(*output);
            outputs.iter().all(covered) && !self.shows_elsewhere()
        })
    }

    /// Whether a panel that is no output of the desktop any more can still have an old picture.
    fn shows_elsewhere(&self) -> bool {
        let outputs = self.outputs.lit();
        // One behind its lid can still be on.
        let behind_lid = |info: &OutputInfo| !outputs.contains(&info.id) && self.backend.shows(info.id);
        self.backend.outputs().iter().any(behind_lid) || self.backend.shows_gone()
    }

    /// Locks the session, for a key, the time without one, or a sleep. Without a program that could unlock it again nothing
    /// is locked, since nobody would come back in.
    pub fn lock(&mut self, why: Why) {
        if self.lock_at_once() {
            tracing::info!(reason = ?why, "the session is locked");
        }
    }

    /// False when it is so already, or cannot be.
    fn lock_at_once(&mut self) -> bool {
        if let Some(end) = &mut self.lock.ending {
            end.locked = true;
        }
        if !self.has_lock() {
            return false;
        }
        self.cut_passage();
        let begins = self.begin_lock();
        if begins {
            self.start_lock_after_black();
        }
        begins
    }

    /// Begins as the login screen, which is a lock that nothing is behind.
    pub(crate) fn greet(&mut self) -> Result<(), Error> {
        if !self.lock.process.is_known() {
            return Err(Error::Greeter);
        }
        self.lock.greets = true;
        self.lock_at_once();
        Ok(())
    }

    /// Whether nobody has a session here, and somebody is to be let into one.
    pub(crate) fn is_login_screen(&self) -> bool {
        self.lock.greets
    }

    fn has_lock(&self) -> bool {
        if !self.lock.process.is_known() {
            tracing::error!("there is no program for the lock, so nothing is locked");
        }
        self.lock.process.is_known()
    }

    /// The same for a user who asked for it, with the motion. The hands are taken from the session at once.
    pub(crate) fn lock_slowly(&mut self, why: Why) {
        if let Some(end) = &mut self.lock.ending {
            end.locked = true;
            return;
        }
        if self.is_locked() || !self.has_lock() {
            return;
        }
        if !self.can_pass() {
            return self.lock(why);
        }
        tracing::info!(reason = ?why, "the session is locked");
        self.begin_leaving();
        self.start_lock();
    }

    fn begin_leaving(&mut self) {
        let before = self.lock.passage.take();
        self.begin_lock();
        self.lock.passage = before;
        self.leave_desktop();
    }

    /// Puts black over the session and takes the hands from it. False when it is so already.
    pub(crate) fn begin_lock(&mut self) -> bool {
        if self.is_locked() {
            return false;
        }
        self.let_go_of_stuck();
        self.cut_passage();
        self.lock.comes = None;
        self.give_up_clock();
        self.stop_waiting_for_login();
        self.lock.covers = Some(Covers::default());
        self.lock.used = self.output_in_use();
        self.tell_locked();
        self.lock_outputs();
        self.lock_captures();
        self.take_hands_off();
        self.holds_changed();
        self.restart_frames();
        self.cover_changed();
        self.sight_changed();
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
            // An app that was pressed on has the pointer until the button is up.
            pointer.unset_grab(self, serial, time);
        }
        self.lose_fingers();
        self.tool_goes();
        // The grab of an input method stays, for the session that comes back. No key of the lock goes there.
        self.layout_of_lock(true);
        self.refresh_focus();
        self.look_below_pointer();
        self.swallow_buttons();
        // An app can have drawn it, and it would stay until the pointer finds something new.
        self.set_cursor(CursorImageStatus::default_named());
    }

    /// The session is there again.
    pub(crate) fn end_lock(&mut self) {
        if self.is_leaving() {
            self.cut_passage();
        }
        let Some(covers) = self.lock.covers.take() else { return };
        covers.late.into_values().for_each(|timer| self.cancel(timer));
        covers.put_out.into_iter().for_each(|output| self.light_again(output));
        self.tell_bus(|bus| bus.locked(false));
        self.opened_from_lock();
        self.tell_locked();
        self.finish_lock_surfaces();
        self.drop_lock_papers();
        self.lock_captures();
        self.layout_of_lock(false);
        self.shell_desktops().for_each(|to| self.send_question(to));
        self.refresh_focus();
        self.unlock_outputs();
        self.holds_changed();
        self.sight_changed();
        self.redraw_all();
    }

    /// What an output shows while the session is locked, for the picture and for what is under a hand alike, back to front.
    /// None while it is not.
    pub(crate) fn locked_nodes(&self, output: OutputId) -> Option<Vec<NodeId>> {
        let layer = |layer| self.desktop.layer(output, layer);
        self.is_locked().then(|| {
            let mut nodes: Vec<_> = layer(Layer::Lock).into_iter().collect();
            if !self.is_ending() {
                nodes.extend(self.osds_over_lock(output));
                nodes.extend(self.cursor_node(output));
                nodes.extend(layer(Layer::Saver));
            }
            nodes
        })
    }

    /// The output whose surface of the lock has the keyboard, if there is one.
    pub(crate) fn output_of_lock(&self) -> Option<OutputId> {
        self.lock.used
    }

    /// Somebody presses on the lock.
    pub(crate) fn lock_pressed(&mut self, output: Option<OutputId>) {
        if let Some(covers) = &mut self.lock.covers {
            covers.resumed = None;
        }
        if self.lock.used != output {
            self.lock.used = output;
            self.refresh_focus();
        }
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
        if self.is_leaving() {
            self.cut_passage();
        }
        let Some(covers) = &mut self.lock.covers else { return };
        covers.shown.remove(&output);
        if let Some(end) = &mut self.lock.ending {
            end.shown.remove(&output);
            end.bare.remove(&output);
        }
        if covers.put_out.contains(&output) {
            self.after(REFUSES, move |state| {
                if state.lock.covers.as_mut().is_some_and(|covers| covers.put_out.remove(&output)) {
                    state.light_again(output);
                }
            });
        }
    }

    /// Lights a display that the lock had put out. A panel whose lid was closed since then is none now, and is lit when that
    /// opens. One that is dark because nobody is there is lit when somebody is.
    fn light_again(&mut self, output: OutputId) {
        if self.outputs.info(output).is_some() && !self.is_dark(output) {
            self.power(output, true);
        }
    }

    /// Has an eye on the displays that may still have the session on them.
    fn watch_covers(&mut self) {
        let Some(covers) = &self.lock.covers else { return };
        let here = !self.backend.is_away();
        let owes = |output: &OutputId| here && self.owes_lock(*output) && !self.is_off(*output);
        // One that its driver does not switch off has been asked once, and that is all there is to do.
        let owing = self.outputs.lit().into_iter().filter(|output| owes(output) && !covers.put_out.contains(output));
        let mut late: BTreeMap<_, _> = owing.map(|output| (output, covers.late.get(&output).copied())).collect();
        for (output, timer) in &mut late {
            if timer.is_none() {
                let output = *output;
                *timer = Some(self.after(REFUSES, move |state| state.shows_no_lock(output)));
            }
        }
        let Some(covers) = &mut self.lock.covers else { return };
        let late = late.into_iter().filter_map(|(output, timer)| Some((output, timer?))).collect();
        let before = std::mem::replace(&mut covers.late, late);
        let over: Vec<_> = before.into_iter().filter(|(output, _)| !covers.late.contains_key(output)).collect();
        over.into_iter().for_each(|(_, timer)| self.cancel(timer));
    }

    fn shows_no_lock(&mut self, output: OutputId) {
        // While another session has the displays nothing can be shown, and nothing of this one is.
        let seen = !self.backend.is_away() && self.backend.shows(output);
        let Some(covers) = &mut self.lock.covers else { return };
        covers.late.remove(&output);
        if seen {
            covers.put_out.insert(output);
            tracing::error!(?output, "a display does not show the lock, so it is switched off for a moment");
            self.power(output, false);
        } else {
            self.watch_covers();
        }
    }

    /// An output has shown the lock, came or went, or went on or off.
    pub(crate) fn cover_changed(&mut self) {
        let outputs = self.outputs.lit();
        if let Some(covers) = &mut self.lock.covers {
            covers.shown.retain(|output| outputs.contains(output));
        }
        if let Some(end) = &mut self.lock.ending {
            end.shown.retain(|output| outputs.contains(output));
            end.bare.retain(|output| outputs.contains(output));
        }
        self.hang_lock_papers();
        self.watch_lock();
        self.watch_covers();
        let all = self.shows_lock();
        // Whoever goes to a session waits for logind to say that it is locked, and while another one has the displays none of
        // them can show it. The first picture they get back is a new one, and has the lock.
        let is_safe = all || self.backend.is_away();
        let Some(covers) = &mut self.lock.covers else { return };
        let is_first = std::mem::replace(&mut covers.all, all) != all && all;
        let tells = is_safe && !std::mem::replace(&mut covers.told, true);
        if is_first {
            self.lock.objects.iter().for_each(DwergLockV1::covered);
        }
        if tells {
            self.tell_bus(|bus| bus.locked(true));
            self.start_waiting_lock();
        }
        if is_first {
            // Who may see the lock has waited for the last display.
            let waited: Vec<_> = outputs.into_iter().filter(|output| self.wants_capture(*output)).collect();
            waited.into_iter().for_each(|output| self.redraw(output));
        }
        self.lets_sleep();
        self.check_last_picture();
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
        self.send_layouts_to_lock(&object);
        if self.lock.seen {
            tell_seen(&object, true);
        }
        self.lock.objects.push(object);
    }

    /// A program began or ended to follow a display, or may see the lock now or not any more.
    pub(crate) fn lock_sight_changed(&mut self) {
        let seen = self.is_lock_seen();
        if std::mem::replace(&mut self.lock.seen, seen) != seen {
            self.lock.objects.iter().for_each(|object| tell_seen(object, seen));
        }
    }

    /// All of the layouts, or which one is in use.
    pub(crate) fn tell_lock_of_layouts(&self, others: bool) {
        for object in &self.lock.objects {
            if others {
                self.send_layouts_to_lock(object);
            } else if object.version() >= dwerg_lock_v1::EVT_ACTIVE_LAYOUT_SINCE {
                object.active_layout(self.layout_in_use());
            }
        }
    }
}

fn tell_seen(object: &DwergLockV1, seen: bool) {
    if object.version() >= dwerg_lock_v1::EVT_SEEN_SINCE {
        object.seen(seen.into());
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
        if !state.is_locked() || state.lock.ending.is_some() || state.lock.client != Some(client.id()) {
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
            dwerg_lock_v1::Request::SetLayout { index } => state.set_layout(index),
            dwerg_lock_v1::Request::ShowUser { user } if state.lock.greets => {
                state.show_guest(Some(user).filter(|user| *user > 0));
            }
            // The session comes also when the machine is about to sleep: whoever opens it has been told to.
            // Its connection ends with it, which libwayland cannot do in the middle of a request on it.
            dwerg_lock_v1::Request::Unlock if state.lock.greets => {
                state.handle.insert_idle(State::open_session);
            }
            dwerg_lock_v1::Request::Unlock => {
                if state.sleep.is_some() {
                    tracing::info!("the machine falls asleep, so the lock is asked for again when it wakes");
                    state.lock_tries(Duration::ZERO, false);
                    // It ends this connection, which libwayland cannot do in the middle of a request on it.
                    let asked = client.id();
                    state.handle.insert_idle(move |state| {
                        if state.is_locked() && state.lock.client == Some(asked) {
                            state.start_lock();
                        }
                    });
                    return;
                }
                // A finger does it with no key, and on displays that are off.
                state.touched();
                state.still_types();
                state.enter_session();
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
