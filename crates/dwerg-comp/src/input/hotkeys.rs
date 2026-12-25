//! `xx-hotkey-v1`: keys and buttons that an app hears of while another one has the focus, as push to talk needs it. An app
//! gets combinations, keys that neither write nor go through a text, and the side buttons of a mouse. Never a plain letter,
//! and nothing at all in the lock.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering::Relaxed},
};

use dwerg_protocol::hotkey::server::{
    xx_hotkey_manager_v1::{self, Modifiers as Held, XxHotkeyManagerV1},
    xx_hotkey_v1::{self, DenyReason, XxHotkeyV1},
};
use dwerg_settings::keys::{Modifiers, Works};
use smithay::{
    input::keyboard::{Keysym, ModifiersState, xkb},
    reexports::wayland_server::{Client, DataInit, DisplayHandle, New, Resource, WEnum, backend::ClientId},
    utils::Serial,
    wayland::{Dispatch2, GlobalDispatch2},
};

use crate::{
    State,
    access::{Access, Restricted},
};

/// `BTN_SIDE` to `BTN_TASK` of `linux/input-event-codes.h`.
const SIDE_BUTTONS: std::ops::RangeInclusive<u32> = 0x113..=0x117;

/// What a hotkey is set off with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum What {
    Key(Keysym),
    Button(u32),
}

/// Something that is held down, by its number from `linux/input-event-codes.h`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Down {
    Key(u32),
    Button(u32),
}

type Trigger = (What, Modifiers);

struct Hotkey {
    object: XxHotkeyV1,
    /// What the app has described, and what it was granted.
    wanted: Option<Trigger>,
    bound: Option<Trigger>,
}

/// The hotkeys of all apps.
#[derive(Default)]
pub(super) struct Hotkeys {
    all: Vec<Hotkey>,
    /// What is down and was theirs, with those that hear when it is let go.
    down: Vec<(Down, Vec<XxHotkeyV1>)>,
}

impl Hotkeys {
    pub fn new(display: &DisplayHandle, access: &Access) -> Self {
        display.create_global::<State, XxHotkeyManagerV1, _>(1, Global(Box::new(access.filter(Restricted::Hotkeys))));
        Self::default()
    }

    /// Those that this sets off.
    fn bound_to(&self, is: impl Fn(What) -> bool, held: Modifiers) -> Vec<XxHotkeyV1> {
        let fits = |hotkey: &&Hotkey| hotkey.bound.is_some_and(|(what, with)| with == held && is(what));
        self.all.iter().filter(fits).map(|hotkey| hotkey.object.clone()).collect()
    }
}

/// Whether an app may have this. One of a letter would tell it what is written elsewhere.
fn may_have((what, held): Trigger) -> bool {
    let combined = held.ctrl || held.alt || held.super_;
    match what {
        What::Button(button) => SIDE_BUTTONS.contains(&button),
        // It would have to wait for what else is pressed, and can not be held to talk.
        What::Key(key) if key.is_modifier_key() => false,
        // The keypad has the same keys with and without Num Lock.
        What::Key(key) => combined || !(writes(key) || key.is_keypad_key() || key.is_cursor_key()),
    }
}

/// Whether a key has a part in writing. Enter and Tab do, and so does an accent that waits for its letter.
fn writes(key: Keysym) -> bool {
    let raw = key.raw();
    let is_accent = (Keysym::dead_grave.raw()..=Keysym::dead_longsolidusoverlay.raw()).contains(&raw);
    is_accent || key == Keysym::Multi_key || key == Keysym::ISO_Left_Tab || xkb::keysym_to_utf32(key) != 0
}

pub(super) fn held(state: &ModifiersState) -> Modifiers {
    Modifiers { super_: state.logo, ctrl: state.ctrl, alt: state.alt, shift: state.shift }
}

impl State {
    /// Something went down. Tells the apps that have it as a hotkey, and nobody else gets it then.
    pub(crate) fn sets_off_hotkey(&mut self, down: Down, serial: Serial) -> bool {
        if self.input.hotkeys.all.is_empty() || self.works_over() == Works::Always {
            return false;
        }
        let Some(keyboard) = self.seats.keyboard_handle() else { return false };
        let with = held(&keyboard.modifier_state());
        let is = |what| match (what, down) {
            (What::Key(sym), Down::Key(key)) => self.input.bindings.is_on(sym, key),
            (What::Button(button), Down::Button(pressed)) => button == pressed,
            _ => false,
        };
        let heard = self.input.hotkeys.bound_to(is, with);
        let Some(last) = heard.last() else { return false };
        self.note_use(last.client().map(|client| client.id()), serial);
        let time = self.input_time().millis();
        heard.iter().for_each(|hotkey| hotkey.triggered(serial.into(), time));
        self.input.hotkeys.down.push((down, heard));
        true
    }

    /// Something was let go. Whether it had set off a hotkey. That is told in the lock as well, or an app that was talked
    /// to would go on listening.
    pub(crate) fn ends_hotkey(&mut self, down: Down, serial: Serial) -> bool {
        let all = &mut self.input.hotkeys.down;
        let Some(at) = all.iter().position(|(held, _)| *held == down) else { return false };
        let (_, heard) = all.swap_remove(at);
        let time = self.input_time().millis();
        heard.iter().filter(|one| one.is_alive()).for_each(|hotkey| hotkey.released(serial.into(), time));
        true
    }

    /// Whether the desktop does something with this itself.
    fn is_the_desktops(&self, (what, held): Trigger) -> bool {
        matches!(what, What::Key(sym) if self.input.bindings.has(sym, held))
    }

    /// The user has bound other keys. What the desktop has now is no app's any more.
    pub(super) fn revoke_hotkeys(&mut self) {
        let mut all = std::mem::take(&mut self.input.hotkeys.all);
        for hotkey in &mut all {
            if hotkey.bound.take_if(|trigger| self.is_the_desktops(*trigger)).is_some() {
                hotkey.object.revoked(String::new());
            }
        }
        self.input.hotkeys.all = all;
    }

    fn commit_hotkey(&mut self, object: &XxHotkeyV1) {
        let find = |hotkey: &Hotkey| hotkey.object == *object;
        let Some(at) = self.input.hotkeys.all.iter().position(find) else { return };
        let Some(wanted) = self.input.hotkeys.all[at].wanted else {
            return object.post_error(xx_hotkey_v1::Error::NoTrigger, "a commit without a trigger");
        };
        if !may_have(wanted) {
            object.denied(DenyReason::NotPermitted, String::new());
        } else if self.is_the_desktops(wanted) {
            object.denied(DenyReason::AlreadyBound, String::new());
        } else {
            self.input.hotkeys.all[at].bound = Some(wanted);
            object.bound();
            // What talks while another app has the keyboard may want to be seen there as well.
            if let Some(client) = object.client() {
                self.ask_about_overlays(&client);
            }
        }
    }
}

struct Global(Box<dyn Fn(&Client) -> bool + Send + Sync>);

impl GlobalDispatch2<XxHotkeyManagerV1, State> for Global {
    fn bind(
        &self,
        _: &mut State,
        _: &DisplayHandle,
        _: &Client,
        resource: New<XxHotkeyManagerV1>,
        init: &mut DataInit<'_, State>,
    ) {
        init.init(resource, Manager::default());
    }

    fn can_view(&self, client: &Client) -> bool {
        (self.0)(client)
    }
}

/// Whether an app can not say its id any more, since it has said it or has a hotkey.
#[derive(Default)]
struct Manager(Arc<AtomicBool>);

impl Dispatch2<XxHotkeyManagerV1, State> for Manager {
    fn request(
        &self,
        state: &mut State,
        _: &Client,
        manager: &XxHotkeyManagerV1,
        request: xx_hotkey_manager_v1::Request,
        _: &DisplayHandle,
        init: &mut DataInit<'_, State>,
    ) {
        match request {
            xx_hotkey_manager_v1::Request::SetAppId { app_id } => {
                if app_id.is_empty() || self.0.swap(true, Relaxed) {
                    manager.post_error(xx_hotkey_manager_v1::Error::InvalidAppId, "an id that is empty or too late");
                }
            }
            xx_hotkey_manager_v1::Request::CreateHotkey { id } => {
                let object = init.init(id, Object(self.0.clone()));
                state.input.hotkeys.all.push(Hotkey { object, wanted: None, bound: None });
            }
            _ => {}
        }
    }
}

struct Object(Arc<AtomicBool>);

impl Dispatch2<XxHotkeyV1, State> for Object {
    fn request(
        &self,
        state: &mut State,
        _: &Client,
        object: &XxHotkeyV1,
        request: xx_hotkey_v1::Request,
        _: &DisplayHandle,
        _: &mut DataInit<'_, State>,
    ) {
        use xx_hotkey_v1::Request;
        let mut describe = |what, modifiers: WEnum<Held>| {
            let with = match modifiers {
                WEnum::Value(with) if what != What::Key(Keysym::NoSymbol) => with,
                _ => return object.post_error(xx_hotkey_v1::Error::InvalidTrigger, "no key, or no such modifier"),
            };
            let held = Modifiers {
                super_: with.contains(Held::Super),
                ctrl: with.contains(Held::Ctrl),
                alt: with.contains(Held::Alt),
                shift: with.contains(Held::Shift),
            };
            if let Some(hotkey) = state.input.hotkeys.all.iter_mut().find(|hotkey| hotkey.object == *object) {
                hotkey.wanted = Some((what, held));
            }
        };
        match request {
            Request::SetKeyTrigger { keysym, modifiers } => describe(What::Key(Keysym::new(keysym)), modifiers),
            Request::SetButtonTrigger { button, modifiers } => describe(What::Button(button), modifiers),
            Request::Commit => {
                self.0.store(true, Relaxed);
                state.commit_hotkey(object);
            }
            // There is one seat, and what a hotkey is for is not shown yet.
            _ => {}
        }
    }

    fn destroyed(&self, state: &mut State, _: ClientId, object: &XxHotkeyV1) {
        state.input.hotkeys.all.retain(|hotkey| hotkey.object != *object);
    }
}
