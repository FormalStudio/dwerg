//! `dwerg_control_v1`: what an app does in place of the user's hands, once the user has said so. It goes in where a real
//! device does, so that shortcuts, hotkeys and grabs know no difference.

use std::collections::{BTreeMap, BTreeSet};

use dwerg_layout::{Point, Rect, WindowId};
use dwerg_protocol::share::server::{
    dwerg_control_v1::{DwergControlV1, Request},
    dwerg_share_v1::Device,
};
use smithay::{
    backend::input::AxisSource,
    reexports::wayland_server::{Client, DataInit, DisplayHandle, Resource, backend::ClientId},
    wayland::Dispatch2,
};

use super::Of;
use crate::{
    State,
    input::{HandEvent, Scroll},
};

/// The numbers of fingers of apps begin here, far from those that a screen has.
const FINGERS: u32 = 1 << 16;
/// How many fingers one app has.
const MOST_FINGERS: u32 = 32;

/// `KEY_LEFTSHIFT` and `KEY_RIGHTALT` of `linux/input-event-codes.h`.
const SHIFT: u32 = 42;
const ALT_GR: u32 = 100;

/// Every app that can do something.
#[derive(Default)]
pub(super) struct Controls(Vec<Control>);

struct Control {
    object: DwergControlV1,
    /// The share that it is for.
    share: u32,
    keys: BTreeSet<u32>,
    /// The key that went down for a symbol.
    symbols: BTreeMap<u32, u32>,
    buttons: BTreeSet<u32>,
    fingers: BTreeSet<u32>,
}

impl Controls {
    pub fn add(&mut self, object: DwergControlV1, share: u32) {
        let (keys, symbols, buttons, fingers) = Default::default();
        self.0.push(Control { object, share, keys, symbols, buttons, fingers });
    }

    fn of(&mut self, object: &DwergControlV1) -> Option<&mut Control> {
        self.0.iter_mut().find(|control| control.object == *object)
    }
}

/// A finger of an app among all others.
fn finger_of(share: u32, finger: u32) -> u32 {
    FINGERS.wrapping_add(share.wrapping_mul(MOST_FINGERS)).wrapping_add(finger)
}

impl State {
    /// Where the displays are.
    pub(super) fn zones(&self) -> Vec<Rect> {
        self.desktop.layout().outputs().filter_map(|output| self.outputs.rect(output.id)).collect()
    }

    /// Tells the app of a share that begins where the displays are.
    pub(super) fn control_begins(&self, share: u32) {
        let zones = self.zones();
        for control in self.protocols.controls.0.iter().filter(|control| control.share == share) {
            for zone in &zones {
                let [x, y, width, height] = [zone.x, zone.y, zone.width, zone.height].map(|at| at as i32);
                control.object.zone(x, y, width, height);
            }
        }
    }

    /// The app of a share does nothing any more. What it holds is let go.
    pub(super) fn control_ends(&mut self, share: u32) {
        let mut held = Vec::new();
        for control in self.protocols.controls.0.iter_mut().filter(|control| control.share == share) {
            control.symbols.clear();
            held.extend(
                std::mem::take(&mut control.keys).into_iter().map(|key| HandEvent::Key { key, pressed: false }),
            );
            let buttons = std::mem::take(&mut control.buttons).into_iter();
            held.extend(buttons.map(|button| HandEvent::Button { button, pressed: false }));
            // A cancel would be of every finger on the seat, the user's own too.
            let fingers = std::mem::take(&mut control.fingers).into_iter();
            held.extend(fingers.map(|finger| HandEvent::TouchUp { finger: finger_of(share, finger) }));
        }
        held.into_iter().for_each(|event| self.hands_do(event));
    }

    /// A place that an app says, on the desktop. None in a window that is not to be seen now.
    fn place_of(&self, share: u32, index: i32, at: Point) -> Option<Point> {
        let Ok(index) = usize::try_from(index) else { return Some(at) };
        let corner = match self.part_of_share(share, index)? {
            Of::Output(output) => self.outputs.rect(output)?,
            Of::Window(window) => {
                let layout = self.desktop.layout();
                let window = layout.window(window)?;
                let shown = layout.outputs().any(|output| layout.active_workspace(output.id) == Some(window.workspace));
                if !shown || window.state.minimized {
                    return None;
                }
                window.rect
            }
        };
        Some(Point::new(corner.x + at.x, corner.y + at.y))
    }

    /// Whether an app may press what is at a place, or type where the keyboard is. Nothing answers for the user in what the
    /// desktop asks, and a window that no cast shows is none of the other side's.
    fn may_press(&self, on: Option<WindowId>) -> bool {
        !self.is_modal() && on.is_none_or(|window| !self.private_window(window))
    }

    fn may_press_at(&self, at: Point) -> bool {
        self.may_press(self.under(at).and_then(|(surface, _)| self.xdg.window(&self.base_of(&surface))))
    }

    fn may_type(&self) -> bool {
        self.may_press(self.keyboard_focus().and_then(|surface| self.xdg.window(&self.base_of(&surface))))
    }

    /// The key that has a symbol on the layout in use, with whether that needs Shift and AltGr.
    fn key_of(&mut self, symbol: u32) -> Option<(u32, [bool; 2])> {
        let layout = self.layout_in_use();
        let keyboard = self.seats.keyboard_handle()?;
        keyboard.with_xkb_state(self, |context| {
            let xkb = context.xkb().lock().ok()?;
            // SAFETY: nothing of the keymap is kept.
            let keymap = unsafe { xkb.keymap() };
            let codes = keymap.min_keycode().raw()..=keymap.max_keycode().raw();
            (0..4).find_map(|level| {
                let has = |code: &u32| {
                    let symbols = keymap.key_get_syms_by_level((*code).into(), layout, level);
                    matches!(symbols, [one] if one.raw() == symbol)
                };
                let key = codes.clone().find(has)?.checked_sub(crate::seat::XKB_KEYS)?;
                Some((key, [level & 1 != 0, level & 2 != 0]))
            })
        })
    }

    fn control_types(&mut self, object: &DwergControlV1, key: u32, pressed: bool) {
        let may = self.may_type();
        let Some(control) = self.protocols.controls.of(object) else { return };
        let goes_on = if pressed { may && control.keys.insert(key) } else { control.keys.remove(&key) };
        if goes_on {
            self.hands_do(HandEvent::Key { key, pressed });
        }
    }

    fn control_writes(&mut self, object: &DwergControlV1, symbol: u32, pressed: bool) {
        if !pressed {
            let key = self.protocols.controls.of(object).and_then(|control| control.symbols.remove(&symbol));
            return key.into_iter().for_each(|key| self.control_types(object, key, false));
        }
        if !self.may_type() {
            return;
        }
        let Some((key, needs)) = self.key_of(symbol) else { return self.type_symbol(symbol) };
        let held = self.seats.keyboard_handle().map(|keyboard| keyboard.modifier_state()).unwrap_or_default();
        let has = [held.shift, held.iso_level3_shift];
        let with: Vec<_> = [SHIFT, ALT_GR]
            .into_iter()
            .zip(needs.into_iter().zip(has))
            .filter(|(_, (needs, has))| *needs && !has)
            .collect();
        // They are let go at once, or the next symbol would have them too: a fast typist has two keys down.
        with.iter().for_each(|(key, _)| self.hands_do(HandEvent::Key { key: *key, pressed: true }));
        self.control_types(object, key, true);
        with.iter().rev().for_each(|(key, _)| self.hands_do(HandEvent::Key { key: *key, pressed: false }));
        if let Some(control) = self.protocols.controls.of(object) {
            control.symbols.insert(symbol, key);
        }
    }

    fn control_does(&mut self, object: &DwergControlV1, request: Request) {
        let Some(share) = self.protocols.controls.of(object).map(|control| control.share) else { return };
        let device = match request {
            Request::Key { .. } | Request::Symbol { .. } => Device::Keyboard,
            Request::TouchDown { .. } | Request::TouchMove { .. } | Request::TouchUp { .. } => Device::Touch,
            _ => Device::Pointer,
        };
        if !self.may_control(share, device) || self.is_locked() && !lets_go(&request) {
            return;
        }
        match request {
            Request::MoveBy { x, y } => {
                let by = Point::new(x, y);
                self.hands_do(HandEvent::PointerBy { by, raw: by });
            }
            Request::MoveTo { index, x, y } => {
                if let Some(to) = self.place_of(share, index, Point::new(x, y)) {
                    self.hands_do(HandEvent::PointerTo(to));
                }
            }
            Request::Button { button, pressed } => {
                let (pressed, may) = (pressed != 0, self.may_press_at(self.pointer()));
                let Some(control) = self.protocols.controls.of(object) else { return };
                let goes_on =
                    if pressed { may && control.buttons.insert(button) } else { control.buttons.remove(&button) };
                if goes_on {
                    self.hands_do(HandEvent::Button { button, pressed });
                }
            }
            Request::Scroll { x, y } => {
                let by = [x, y].map(|by| Some(by).filter(|by| *by != 0.));
                self.control_scrolls(AxisSource::Finger, by, [0.; 2]);
            }
            Request::ScrollStop => self.control_scrolls(AxisSource::Finger, [Some(0.); 2], [0.; 2]),
            Request::Turn { x, y } => self.control_scrolls(AxisSource::Wheel, [None; 2], [x, y].map(f64::from)),
            Request::Key { key, pressed } => self.control_types(object, key, pressed != 0),
            Request::Symbol { symbol, pressed } => self.control_writes(object, symbol, pressed != 0),
            Request::TouchDown { finger, index, x, y } if finger < MOST_FINGERS => {
                let Some(at) = self.place_of(share, index, Point::new(x, y)) else { return };
                let may = self.may_press_at(at);
                let new =
                    self.protocols.controls.of(object).is_some_and(|control| may && control.fingers.insert(finger));
                if new {
                    self.hands_do(HandEvent::TouchDown { finger: finger_of(share, finger), at });
                }
            }
            Request::TouchMove { finger, index, x, y } => {
                let is_down = self.protocols.controls.of(object).is_some_and(|one| one.fingers.contains(&finger));
                if let Some(to) = self.place_of(share, index, Point::new(x, y)).filter(|_| is_down) {
                    self.hands_do(HandEvent::TouchMoved { finger: finger_of(share, finger), to });
                }
            }
            Request::TouchUp { finger }
                if self.protocols.controls.of(object).is_some_and(|control| control.fingers.remove(&finger)) =>
            {
                self.hands_do(HandEvent::TouchUp { finger: finger_of(share, finger) });
            }
            _ => {}
        }
    }

    fn control_scrolls(&mut self, source: AxisSource, by: [Option<f64>; 2], turned: [f64; 2]) {
        if self.may_press_at(self.pointer()) {
            self.hands_do(HandEvent::Scroll(Scroll { source, by, turned, speed: 1., natural: false }));
        }
    }
}

/// Whether something ends with it. That is let through in the lock, or it would be held when the user comes back.
fn lets_go(request: &Request) -> bool {
    matches!(
        request,
        Request::Key { pressed: 0, .. }
            | Request::Symbol { pressed: 0, .. }
            | Request::Button { pressed: 0, .. }
            | Request::TouchUp { .. }
    )
}

pub(super) struct Object;

impl Dispatch2<DwergControlV1, State> for Object {
    fn request(
        &self,
        state: &mut State,
        _: &Client,
        object: &DwergControlV1,
        request: Request,
        _: &DisplayHandle,
        _: &mut DataInit<'_, State>,
    ) {
        state.control_does(object, request);
    }

    fn destroyed(&self, state: &mut State, _: ClientId, object: &DwergControlV1) {
        if let Some(share) = state.protocols.controls.of(object).map(|control| control.share) {
            state.control_ends(share);
        }
        state.protocols.controls.0.retain(|control| control.object.is_alive() && control.object != *object);
    }
}
