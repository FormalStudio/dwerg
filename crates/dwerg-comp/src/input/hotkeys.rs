//! `xx-hotkey-v1`: keys and buttons that an app hears of while another one has the focus, as push to talk needs it. An app
//! gets combinations, keys that neither write nor go through a text, and the side buttons of a mouse. What writes is shared
//! with the focused app when Ctrl or Shift is held, unless the shell has the keys, and never given without. Nothing fires in
//! the lock and at a question for a password.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::Duration,
};

use dwerg_anim::Time;

use dwerg_protocol::hotkey::server::{
    xx_hotkey_manager_v1::{self, Modifiers as Held, XxHotkeyManagerV1},
    xx_hotkey_v1::{self, DenyReason, XxHotkeyV1},
};
use dwerg_settings::keys::{Modifiers, Works};
use smithay::{
    input::keyboard::{Keysym, ModifiersState, xkb},
    reexports::wayland_server::{
        Client, DataInit, DisplayHandle, New, Resource, WEnum, backend::ClientId, protocol::wl_surface::WlSurface,
    },
    utils::Serial,
    wayland::{Dispatch2, GlobalDispatch2},
};

use crate::{
    State,
    access::{Access, Kind, Restricted},
    state::ClientState,
};

/// `BTN_SIDE` to `BTN_TASK` of `linux/input-event-codes.h`.
const SIDE_BUTTONS: std::ops::RangeInclusive<u32> = 0x113..=0x117;

/// How many shared combinations the programs of one kind get in [`A_WHILE`], and at all. With one for each letter they
/// could read what is written with Shift, and as well with a few that they change all the time.
const MOST_SHARED: usize = 4;
const A_WHILE: Duration = Duration::from_secs(600);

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

/// Who hears of a hotkey.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Goes {
    /// The apps that asked for it, and nobody else.
    ToThem,
    /// The focused app as well, as if there were no hotkey.
    ToAll,
}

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
    /// The shared combinations that were given, to whom and when.
    shared: Vec<(Kind, Trigger, Time)>,
}

impl Hotkeys {
    pub fn new(display: &DisplayHandle, access: &Access) -> Self {
        display.create_global::<State, XxHotkeyManagerV1, _>(1, Global(Box::new(access.filter(Restricted::Hotkeys))));
        Self::default()
    }

    /// Whether this app gets one more shared combination.
    fn may_share(&mut self, kind: &Kind, wanted: Trigger, now: Time) -> bool {
        let all = &self.all;
        self.shared.retain(|(of, trigger, given)| {
            let has = |hotkey: &Hotkey| hotkey.bound == Some(*trigger) && kind_of(&hotkey.object).as_ref() == Some(of);
            now - *given < A_WHILE || all.iter().any(has)
        });
        let its = || self.shared.iter().filter(|(of, ..)| of == kind);
        if its().any(|(_, trigger, _)| *trigger == wanted) {
            return true;
        }
        let may = its().count() < MOST_SHARED;
        if may {
            self.shared.push((kind.clone(), wanted, now));
        }
        may
    }
}

fn kind_of(hotkey: &XxHotkeyV1) -> Option<Kind> {
    Some(hotkey.client()?.get_data::<ClientState>()?.kind.clone())
}

/// Who hears of this when an app has it, and none if no app may. One of a letter would tell it what is written elsewhere.
fn goes((what, held): Trigger) -> Option<Goes> {
    match what {
        What::Button(button) => SIDE_BUTTONS.contains(&button).then_some(Goes::ToThem),
        // It would have to wait for what else is pressed, and can not be held to talk.
        What::Key(key) if key.is_modifier_key() => None,
        // The keypad has the same keys with and without Num Lock.
        What::Key(key) if !(writes(key) || key.is_keypad_key() || key.is_cursor_key()) => Some(Goes::ToThem),
        What::Key(_) if held.alt || held.super_ => Some(Goes::ToThem),
        // Ctrl+C has to copy whoever asked for it.
        What::Key(_) => (held.ctrl || held.shift).then_some(Goes::ToAll),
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
    /// Something went down. Tells the apps that have it as a hotkey. True when nobody else gets it.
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
        let shell_has_keys = self.shell_has_keys();
        let mut heard = Vec::new();
        let mut taken_by = None;
        for hotkey in &self.input.hotkeys.all {
            let Some(trigger) = hotkey.bound.filter(|(what, held)| *held == with && is(*what)) else { continue };
            if goes(trigger) == Some(Goes::ToThem) {
                taken_by = Some(hotkey.object.client().map(|client| client.id()));
            } else if shell_has_keys {
                continue;
            }
            heard.push(hotkey.object.clone());
        }
        if heard.is_empty() {
            return false;
        }
        let time = self.input_time().millis();
        heard.iter().for_each(|hotkey| hotkey.triggered(serial.into(), time));
        self.input.hotkeys.down.push((down, heard));
        // Who writes to one app has not used another one with that.
        let Some(client) = taken_by else { return false };
        self.note_use(client, serial);
        true
    }

    /// Whether what is typed goes to the shell: into its search, a popup, or a panel that was gone to with the keyboard.
    fn shell_has_keys(&self) -> bool {
        let has = |surface: WlSurface| {
            surface.client().and_then(|client| Some(client.get_data::<ClientState>()?.kind == Kind::Shell))
        };
        self.borrows_keys() || self.keyboard_focus().and_then(has) == Some(true)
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
        let now = self.now();
        let goes = goes(wanted);
        if goes.is_none() {
            object.denied(DenyReason::NotPermitted, String::new());
        } else if self.is_the_desktops(wanted) {
            object.denied(DenyReason::AlreadyBound, String::new());
        } else if goes == Some(Goes::ToAll)
            && !kind_of(object).is_some_and(|kind| self.input.hotkeys.may_share(&kind, wanted, now))
        {
            object.denied(DenyReason::NotPermitted, String::new());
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
