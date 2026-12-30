//! `dwerg_capture_v1`: what the user does past the edge of a display goes to an app, which hands it on to the computer that
//! stands there. While one has it, nothing that the devices of its share do reaches the desktop, but for the way back. A
//! device that is not in the share stays the desktop's.

use std::collections::BTreeSet;

use dwerg_layout::{Point, Rect};
use dwerg_protocol::share::server::{
    dwerg_capture_v1::{DwergCaptureV1, Request},
    dwerg_share_v1::Device,
};
use smithay::{
    backend::input::AxisSource,
    input::keyboard::{ModifiersState, SerializedMods, xkb},
    reexports::wayland_server::{Client, DataInit, DisplayHandle, Resource, backend::ClientId},
    wayland::Dispatch2,
};

use crate::{State, input::HandEvent, seat::XKB_KEYS};

/// How many barriers one app has. More are for no arrangement of displays.
const MOST: usize = 256;

/// Every app that waits at an edge, and the one that has the hands.
#[derive(Default)]
pub(super) struct Captures {
    all: Vec<Capture>,
    active: Option<Active>,
    /// Counts the zones and the activations.
    last: u32,
    /// The keys and buttons that were down for an app when that had to give the hands back.
    left: (BTreeSet<u32>, BTreeSet<u32>),
}

struct Capture {
    object: DwergCaptureV1,
    /// The share that it is for.
    share: u32,
    zones: Vec<Rect>,
    barriers: Vec<Barrier>,
    is_enabled: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Barrier {
    id: u32,
    from: Point,
    to: Point,
}

impl Barrier {
    /// How far along the way from one place to another it is crossed, from 0 to 1.
    fn crossed(&self, from: Point, to: Point) -> Option<f64> {
        let turned = |at: Point| Point::new(at.y, at.x);
        if self.from.x != self.to.x {
            let level = Self { id: self.id, from: turned(self.from), to: turned(self.to) };
            return (self.from.y == self.to.y).then(|| level.crossed(turned(from), turned(to))).flatten();
        }
        let is_past = |at: f64| at >= self.from.x;
        if is_past(from.x) == is_past(to.x) {
            return None;
        }
        let share = (self.from.x - from.x) / (to.x - from.x);
        let y = from.y + (to.y - from.y) * share;
        let (first, last) = (self.from.y.min(self.to.y), self.from.y.max(self.to.y));
        (first..last + 1.).contains(&y).then_some(share)
    }
}

/// What is captured now.
struct Active {
    object: DwergCaptureV1,
    share: u32,
    number: u32,
    keys: BTreeSet<u32>,
    buttons: BTreeSet<u32>,
    /// What of it is the app's. The desktop has the other.
    takes_keys: bool,
    takes_pointer: bool,
    /// What the keys mean, which the keyboard of the desktop does not hear of.
    state: Option<xkb::State>,
    held: SerializedMods,
}

impl Active {
    /// Notes a key, and tells the app what is held when that is something else now.
    fn turns(&mut self, key: u32, pressed: bool) {
        let Some(state) = &mut self.state else { return };
        let way = if pressed { xkb::KeyDirection::Down } else { xkb::KeyDirection::Up };
        state.update_key((key + XKB_KEYS).into(), way);
        self.tell_held(false);
    }

    fn modifiers(&self) -> ModifiersState {
        let mut modifiers = ModifiersState::default();
        self.state.iter().for_each(|state| modifiers.update_with(state));
        modifiers
    }

    fn tell_held(&mut self, anyway: bool) {
        let held = self.modifiers().serialized;
        if anyway || held != self.held {
            self.held = held;
            self.object.modifiers(held.depressed, held.latched, held.locked, held.layout_effective);
        }
    }
}

impl Captures {
    pub fn add(&mut self, object: DwergCaptureV1, share: u32) {
        let (zones, barriers) = Default::default();
        self.all.push(Capture { object, share, zones, barriers, is_enabled: false });
    }

    fn of(&mut self, object: &DwergCaptureV1) -> Option<&mut Capture> {
        self.all.iter_mut().find(|capture| capture.object == *object)
    }
}

impl State {
    /// The user's hands did something. True when that is an app's and not the desktop's.
    pub(crate) fn goes_to_capture(&mut self, event: &HandEvent) -> bool {
        use HandEvent as E;
        if self.protocols.barriers.active.is_none() {
            return matches!(event, E::PointerBy { by, .. } if self.captures(*by));
        }
        if let E::Key { key, pressed: true } = event
            && self.leaves_capture(*key)
        {
            self.stop_capture();
            // The desktop can have heard of the modifiers of it, and then not of the key that they were for.
            self.super_used();
            self.let_go_of_stuck();
            self.protocols.barriers.left.0.insert(*key);
            return true;
        }
        let Some(active) = &mut self.protocols.barriers.active else { return false };
        let object = active.object.clone();
        let is_apps = match event {
            E::Key { .. } if !active.takes_keys => false,
            E::Button { .. } | E::PointerBy { .. } | E::PointerTo(_) | E::Scroll(_) if !active.takes_pointer => false,
            E::Key { key, pressed } => {
                let was_apps = if *pressed { active.keys.insert(*key) } else { active.keys.remove(key) };
                if was_apps {
                    object.key(*key, (*pressed).into());
                }
                active.turns(*key, *pressed);
                // One that was down before is let go where it was pressed.
                *pressed || was_apps
            }
            E::Button { button, pressed } => {
                let was_apps = if *pressed { active.buttons.insert(*button) } else { active.buttons.remove(button) };
                if was_apps {
                    object.button(*button, (*pressed).into());
                }
                *pressed || was_apps
            }
            E::PointerBy { by, .. } => {
                object._move(by.x, by.y);
                true
            }
            E::PointerTo(_) => true,
            E::Scroll(scroll) => {
                if scroll.source == AxisSource::Wheel {
                    let [x, y] = scroll.turned.map(|by| (by * scroll.speed) as i32);
                    object.turn(x, y);
                } else if scroll.by.iter().flatten().all(|by| *by == 0.) {
                    object.scroll_stop();
                } else {
                    let [x, y] = scroll.by.map(|by| by.unwrap_or_default() * scroll.speed);
                    object.scroll(x, y);
                }
                true
            }
            // Another session has the seat now.
            E::KeyLost { .. } | E::ButtonLost { .. } => {
                self.release_capture(None);
                false
            }
            _ => false,
        };
        if is_apps {
            self.touched();
        }
        is_apps
    }

    /// Whether the pointer goes over a barrier with this, and an app has it from now on. One that only takes keys begins with
    /// it as well, and leaves the pointer where it is.
    fn captures(&mut self, by: Point) -> bool {
        let is_free = |state: &Self| !state.is_modal() && !state.has_hand_down() && state.pointer_holder().is_none();
        if !self.protocols.barriers.all.iter().any(|capture| capture.is_enabled) || !is_free(self) {
            return false;
        }
        let from = self.pointer();
        let to = Point::new(from.x + by.x, from.y + by.y);
        let zones = self.zones();
        if zones.iter().any(|zone| zone.contains(to)) {
            return false;
        }
        let crossed = self.protocols.barriers.all.iter().filter(|capture| capture.is_enabled).flat_map(|capture| {
            let crossed = move |barrier: &Barrier| Some((barrier.crossed(from, to)?, barrier.id, capture));
            capture.barriers.iter().filter_map(crossed)
        });
        let Some((_, barrier, capture)) = crossed.min_by(|(one, ..), (other, ..)| one.total_cmp(other)) else {
            return false;
        };
        let (object, share) = (capture.object.clone(), capture.share);
        let [takes_keys, takes_pointer] =
            [Device::Keyboard, Device::Pointer].map(|device| self.may_capture(share, device));
        let state = self.seats.keyboard_handle().filter(|_| takes_keys).and_then(|keyboard| {
            let held = keyboard.modifier_state().serialized;
            keyboard.with_xkb_state(self, |context| {
                let xkb = context.xkb().lock().ok()?;
                // SAFETY: the state is given up with the capture, and has its own hold on the keymap until then.
                let mut state = xkb::State::new(unsafe { xkb.keymap() });
                state.update_mask(held.depressed, held.latched, held.locked, 0, 0, held.layout_effective);
                Some(state)
            })
        });
        let barriers = &mut self.protocols.barriers;
        barriers.last += 1;
        let number = barriers.last;
        object.captured(number, barrier, to.x, to.y);
        let (keys, buttons, held) = Default::default();
        let mut active = Active { object, share, number, keys, buttons, takes_keys, takes_pointer, state, held };
        if takes_keys {
            active.tell_held(true);
        }
        self.protocols.barriers.active = Some(active);
        self.super_used();
        if takes_pointer {
            self.wake_cursor(false);
        }
        self.touched();
        takes_pointer
    }

    /// Whether a key is the user's way back, with what is held now.
    fn leaves_capture(&self, key: u32) -> bool {
        let Some(active) = &self.protocols.barriers.active else { return false };
        let held = if active.takes_keys {
            active.modifiers()
        } else {
            self.seats.keyboard_handle().map(|keyboard| keyboard.modifier_state()).unwrap_or_default()
        };
        self.is_way_back(key, &held)
    }

    /// The user wants the hands back, and no app to take them again by itself.
    pub(crate) fn stop_capture(&mut self) {
        self.release_capture(None);
        for capture in self.protocols.barriers.all.iter_mut().filter(|capture| capture.is_enabled) {
            capture.is_enabled = false;
            capture.object.disabled();
        }
    }

    /// Gives the hands back to the desktop, with the pointer at this place.
    fn release_capture(&mut self, at: Option<Point>) {
        let Some(active) = self.protocols.barriers.active.take() else { return };
        active.keys.iter().for_each(|key| active.object.key(*key, 0));
        active.buttons.iter().for_each(|button| active.object.button(*button, 0));
        if active.takes_pointer {
            self.wake_cursor(true);
            if let Some(at) = at {
                self.hands_do(HandEvent::PointerTo(at));
            }
        }
        let at = self.pointer();
        active.object.released(active.number, at.x, at.y);
        // They are still down, and the desktop has not heard of that.
        let (keys, buttons) = &mut self.protocols.barriers.left;
        keys.extend(active.keys);
        buttons.extend(active.buttons);
    }

    /// Whether a release is of something that went down for an app and is let go after that.
    pub(crate) fn is_left_of_capture(&mut self, event: &HandEvent) -> bool {
        let (keys, buttons) = &mut self.protocols.barriers.left;
        match event {
            HandEvent::Key { key, pressed } => keys.remove(key) && !pressed,
            HandEvent::Button { button, pressed } => buttons.remove(button) && !pressed,
            _ => false,
        }
    }

    /// The share of an app begins, ends, or the displays are others: it is told where they are. Once for each turn of the
    /// event loop.
    pub(crate) fn look_at_captures(&mut self) {
        if self.protocols.barriers.all.is_empty() {
            return;
        }
        if self.is_locked() {
            self.release_capture(None);
        }
        let zones = self.zones();
        let is_old = |capture: &Capture| capture.zones != zones;
        let active = self.protocols.barriers.active.as_ref().map(|active| active.share);
        if self.protocols.barriers.all.iter().any(|capture| is_old(capture) && Some(capture.share) == active) {
            self.release_capture(None);
        }
        let barriers = &mut self.protocols.barriers;
        for capture in barriers.all.iter_mut().filter(|capture| is_old(capture)) {
            barriers.last += 1;
            capture.zones.clone_from(&zones);
            capture.barriers.clear();
            for zone in &zones {
                let [x, y, width, height] = [zone.x, zone.y, zone.width, zone.height].map(|at| at as i32);
                capture.object.zone(x, y, width, height);
            }
            capture.object.zones(barriers.last);
            if std::mem::take(&mut capture.is_enabled) {
                capture.object.disabled();
            }
        }
    }

    /// The share of an app is over.
    pub(super) fn capture_ends(&mut self, share: u32) {
        if self.protocols.barriers.active.as_ref().is_some_and(|active| active.share == share) {
            self.release_capture(None);
        }
        for capture in self.protocols.barriers.all.iter_mut().filter(|capture| capture.share == share) {
            capture.is_enabled = false;
        }
    }

    fn capture_does(&mut self, object: &DwergCaptureV1, request: Request) {
        let Some(capture) = self.protocols.barriers.of(object) else { return };
        let share = capture.share;
        match request {
            Request::ClearBarriers => {
                capture.barriers.clear();
                self.capture_ends(share);
            }
            Request::AddBarrier { barrier, x1, y1, x2, y2 } if capture.barriers.len() < MOST => {
                let at = |x: i32, y: i32| Point::new(x.into(), y.into());
                capture.barriers.push(Barrier { id: barrier, from: at(x1, y1), to: at(x2, y2) });
            }
            Request::Enable => {
                let may = [Device::Keyboard, Device::Pointer].iter().any(|device| self.may_capture(share, *device));
                self.protocols.barriers.of(object).into_iter().for_each(|capture| capture.is_enabled = may);
            }
            Request::Disable => self.capture_ends(share),
            Request::Release { activation } if self.has_activation(object, activation) => self.release_capture(None),
            Request::ReleaseAt { activation, x, y } if self.has_activation(object, activation) => {
                self.release_capture(Some(Point::new(x, y)));
            }
            _ => {}
        }
    }

    fn has_activation(&self, object: &DwergCaptureV1, number: u32) -> bool {
        let active = self.protocols.barriers.active.as_ref();
        active.is_some_and(|active| active.object == *object && active.number == number)
    }
}

pub(super) struct Object;

impl Dispatch2<DwergCaptureV1, State> for Object {
    fn request(
        &self,
        state: &mut State,
        _: &Client,
        object: &DwergCaptureV1,
        request: Request,
        _: &DisplayHandle,
        _: &mut DataInit<'_, State>,
    ) {
        state.capture_does(object, request);
    }

    fn destroyed(&self, state: &mut State, _: ClientId, object: &DwergCaptureV1) {
        if let Some(share) = state.protocols.barriers.of(object).map(|capture| capture.share) {
            state.capture_ends(share);
        }
        state.protocols.barriers.all.retain(|capture| capture.object.is_alive() && capture.object != *object);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn barrier(x1: f64, y1: f64, x2: f64, y2: f64) -> Barrier {
        Barrier { id: 1, from: Point::new(x1, y1), to: Point::new(x2, y2) }
    }

    #[test]
    fn a_barrier_is_crossed_where_it_is_and_not_beside_it() {
        let crossed = |barrier: Barrier, from: (f64, f64), to: (f64, f64)| {
            barrier.crossed(Point::new(from.0, from.1), Point::new(to.0, to.1))
        };
        let left = barrier(0., 0., 0., 99.);
        assert_eq!(crossed(left, (0., 50.), (-1., 50.)), Some(0.));
        assert_eq!(crossed(left, (10., 50.), (-10., 50.)), Some(0.5));
        assert_eq!(crossed(left, (10., 50.), (0., 50.)), None);
        assert_eq!(crossed(left, (0., 100.), (-1., 100.)), None);
        let right = barrier(200., 0., 200., 99.);
        assert_eq!(crossed(right, (199., 99.5), (201., 99.5)), Some(0.5));
        assert_eq!(crossed(right, (199., 5.), (199.9, 5.)), None);
        let low = barrier(0., 100., 199., 100.);
        assert_eq!(crossed(low, (50., 99.), (50., 101.)), Some(0.5));
        assert_eq!(crossed(low, (50., 99.), (60., 99.)), None);
        assert_eq!(crossed(barrier(0., 0., 5., 5.), (0., 5.), (5., 0.)), None);
    }
}
