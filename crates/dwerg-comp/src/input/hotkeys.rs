//! `xx-hotkey-v1`: keys and buttons that an app hears of while another one has the focus, as push to talk needs it. An app
//! gets what has Alt or Super, the function and media keys, and the side buttons of a mouse. Any other key is shared with
//! the focused app when Ctrl or Shift is held, unless the shell has the keys, and never given without. Nothing fires in the
//! lock and at a question for a password.

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, PoisonError,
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
    input::keyboard::{Keysym, ModifiersState},
    reexports::wayland_server::{
        Client, DataInit, DisplayHandle, New, Resource, WEnum,
        backend::{ClientId, ObjectId},
        protocol::wl_surface::WlSurface,
    },
    utils::{SERIAL_COUNTER, Serial},
    wayland::{Dispatch2, GlobalDispatch2},
};

use crate::{
    State,
    access::{Access, Kind, Program, Restricted},
    state::ClientState,
};

use super::bindings::Bindings;

/// `BTN_SIDE` to `BTN_TASK` of `linux/input-event-codes.h`.
const SIDE_BUTTONS: std::ops::RangeInclusive<u32> = 0x113..=0x117;

/// How many hotkeys a program has at most, with those that it has not described yet. The portal has those of every app in a
/// sandbox, and it asks the user about each.
const MOST: usize = 64;
const MOST_OF_PORTAL: usize = 1024;

/// How many shared combinations a program gets in [`A_WHILE`], and at all. With one for each letter they
/// could read what is written with Shift, and as well with a few that they change all the time.
const MOST_SHARED: usize = 4;
const A_WHILE: Duration = Duration::from_secs(600);

/// What a hotkey is set off with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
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
    program: Program,
    /// What it was granted.
    bound: Option<Trigger>,
}

/// The hotkeys of all apps.
#[derive(Default)]
pub(super) struct Hotkeys {
    all: HashMap<ObjectId, Hotkey>,
    /// Those that something sets off, by that. A press looks at no others.
    bound: HashMap<Trigger, Vec<XxHotkeyV1>>,
    /// What is down and was theirs, with those that hear when it is let go.
    down: Vec<(Down, Vec<XxHotkeyV1>)>,
    /// The shared combinations that were given, to whom and when.
    shared: Vec<(Program, Trigger, Time)>,
}

impl Hotkeys {
    pub fn new(display: &DisplayHandle, access: &Access) -> Self {
        display.create_global::<State, XxHotkeyManagerV1, _>(1, Global(Box::new(access.filter(Restricted::Hotkeys))));
        Self::default()
    }

    /// Whether there is room for this one, which it has from then on.
    fn admit(&mut self, object: &XxHotkeyV1) -> bool {
        if self.all.contains_key(&object.id()) {
            return true;
        }
        let Some(program) = program_of(object) else { return false };
        let most = if program.is_portal() { MOST_OF_PORTAL } else { MOST };
        let may = self.all.values().filter(|hotkey| hotkey.program == program).count() < most;
        if may {
            self.all.insert(object.id(), Hotkey { object: object.clone(), program, bound: None });
        }
        may
    }

    /// Whether the program of this one gets one more shared combination.
    fn may_share(&mut self, object: &ObjectId, wanted: Trigger, now: Time) -> bool {
        let Self { all, bound, shared, .. } = self;
        shared.retain(|(of, trigger, given)| {
            let mut have = bound.get(trigger).into_iter().flatten().filter_map(|one| all.get(&one.id()));
            now - *given < A_WHILE || have.any(|hotkey| hotkey.program == *of)
        });
        let Some(Hotkey { program, .. }) = all.get(object) else { return false };
        if program.is_portal() {
            return true;
        }
        let its = || shared.iter().filter(|(of, ..)| of == program);
        if its().any(|(_, trigger, _)| *trigger == wanted) {
            return true;
        }
        let may = its().count() < MOST_SHARED;
        if may {
            shared.push((program.clone(), wanted, now));
        }
        may
    }

    /// Has another trigger set this one off, or none.
    fn bind(&mut self, object: &ObjectId, trigger: Option<Trigger>) {
        let Some(hotkey) = self.all.get_mut(object) else { return };
        if let Some(before) = std::mem::replace(&mut hotkey.bound, trigger)
            && let Some(all) = self.bound.get_mut(&before)
        {
            all.retain(|one| one.id() != *object);
            if all.is_empty() {
                self.bound.remove(&before);
            }
        }
        if let Some(trigger) = trigger {
            self.bound.entry(trigger).or_default().push(hotkey.object.clone());
        }
    }
}

fn program_of(hotkey: &XxHotkeyV1) -> Option<Program> {
    hotkey.client()?.get_data::<ClientState>()?.kind.program().cloned()
}

/// Who hears of this when an app has it, and none if no app may. One of a letter would tell it what is written elsewhere.
fn goes(bindings: &Bindings, (what, held): Trigger) -> Option<Goes> {
    let key = match what {
        What::Button(button) => return SIDE_BUTTONS.contains(&button).then_some(Goes::ToThem),
        What::Key(key) => key,
    };
    // A modifier would have to wait for what else is pressed, and can not be held to talk.
    if key.is_modifier_key() || key == Keysym::VoidSymbol {
        None
    } else if held.alt || held.super_ || is_apart(key) && !bindings.is_on_a_letter(key) {
        Some(Goes::ToThem)
    } else {
        // Ctrl+C has to copy whoever asked for it, and Shift+Insert to paste.
        (held.ctrl || held.shift).then_some(Goes::ToAll)
    }
}

/// Whether a key is a function key, a media key or one of the two that nothing uses.
fn is_apart(key: Keysym) -> bool {
    let media = Keysym::XF86_ModeLock.raw() & !0xffff..=Keysym::XF86_ModeLock.raw() | 0xffff;
    (Keysym::F1.raw()..=Keysym::F24.raw()).contains(&key.raw())
        || media.contains(&key.raw())
        || matches!(key, Keysym::Pause | Keysym::Scroll_Lock)
}

pub(super) fn held(state: &ModifiersState) -> Modifiers {
    Modifiers { super_: state.logo, ctrl: state.ctrl, alt: state.alt, shift: state.shift }
}

impl State {
    /// Something went down. Tells the apps that have it as a hotkey. True when nobody else gets it.
    pub(crate) fn sets_off_hotkey(&mut self, down: Down, serial: Serial) -> bool {
        if self.input.hotkeys.bound.is_empty() || self.works_over() == Works::Always {
            return false;
        }
        let Some(keyboard) = self.seats.keyboard_handle() else { return false };
        let with = held(&keyboard.modifier_state());
        let whats: Vec<_> = match down {
            Down::Key(key) => self.input.bindings.symbols_of(key).map(What::Key).collect(),
            Down::Button(button) => vec![What::Button(button)],
        };
        let shell_has_keys = self.shell_has_keys();
        let mut heard = Vec::new();
        let mut is_taken = false;
        for trigger in whats.into_iter().map(|what| (what, with)) {
            let Some(hotkeys) = self.input.hotkeys.bound.get(&trigger) else { continue };
            let takes = goes(&self.input.bindings, trigger) == Some(Goes::ToThem);
            if takes || !shell_has_keys {
                heard.extend(hotkeys.iter().cloned());
                is_taken |= takes;
            }
        }
        if heard.is_empty() {
            return false;
        }
        let time = self.input_time().millis();
        heard.iter().for_each(|hotkey| hotkey.triggered(serial.into(), time));
        // Who writes to one app has not used another one with that.
        if is_taken {
            let apps: Vec<_> = heard.iter().filter_map(|hotkey| Some(hotkey.client()?.id())).collect();
            self.asked_with_hotkey(&apps);
            self.note_use(apps, serial);
        }
        self.input.hotkeys.down.push((down, heard));
        is_taken
    }

    /// Whether what is typed goes to the shell: into its search, a popup, or a panel that was gone to with the keyboard.
    fn shell_has_keys(&self) -> bool {
        self.borrows_keys() || self.keyboard_focus().as_ref().is_some_and(is_shells)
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

    /// What set this one off is let go as far as its app knows, before that hears what is with it now.
    fn release_hotkey(&mut self, object: &XxHotkeyV1) {
        let time = self.input_time().millis();
        for (_, heard) in &mut self.input.hotkeys.down {
            for hotkey in heard.extract_if(.., |one| one == object) {
                hotkey.released(SERIAL_COUNTER.next_serial().into(), time);
            }
        }
    }

    /// Whether the desktop does something with this itself.
    fn is_the_desktops(&self, (what, held): Trigger) -> bool {
        matches!(what, What::Key(sym) if self.input.bindings.has(sym, held))
    }

    /// The user has bound other keys or uses other layouts. What the desktop has now is no app's any more, nor is what writes.
    pub(super) fn revoke_hotkeys(&mut self) {
        let now = self.now();
        let all = self.input.hotkeys.bound.iter().flat_map(|(of, all)| all.iter().map(|one| (*of, one.clone())));
        for (trigger, object) in all.collect::<Vec<_>>() {
            let may = match goes(&self.input.bindings, trigger) {
                None => false,
                Some(Goes::ToThem) => true,
                Some(Goes::ToAll) => self.input.hotkeys.may_share(&object.id(), trigger, now),
            };
            if !may || self.is_the_desktops(trigger) {
                self.input.hotkeys.bind(&object.id(), None);
                self.release_hotkey(&object);
                object.revoked(String::new());
            }
        }
    }

    fn commit_hotkey(&mut self, object: &XxHotkeyV1, wanted: Trigger) {
        let now = self.now();
        let goes = goes(&self.input.bindings, wanted);
        let hotkeys = &mut self.input.hotkeys;
        if goes.is_none() || !hotkeys.admit(object) {
            object.denied(DenyReason::NotPermitted, String::new());
        } else if self.is_the_desktops(wanted) {
            object.denied(DenyReason::AlreadyBound, String::new());
        } else if goes == Some(Goes::ToAll) && !self.input.hotkeys.may_share(&object.id(), wanted, now) {
            object.denied(DenyReason::NotPermitted, String::new());
        } else {
            let hotkeys = &mut self.input.hotkeys;
            if hotkeys.all.get(&object.id()).is_some_and(|hotkey| hotkey.bound != Some(wanted)) {
                hotkeys.bind(&object.id(), Some(wanted));
                self.release_hotkey(object);
            }
            object.bound();
            // What talks while another app has the keyboard may want to be seen there as well.
            if let Some(client) = object.client() {
                self.ask_about_overlays(&client);
            }
        }
    }
}

pub(crate) fn is_shells(surface: &WlSurface) -> bool {
    let client = surface.client();
    client.is_some_and(|client| client.get_data::<ClientState>().is_some_and(|data| data.kind == Kind::Shell))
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
                let object = init.init(id, Object { late: self.0.clone(), wanted: Mutex::default() });
                state.input.hotkeys.admit(&object);
            }
            _ => {}
        }
    }
}

struct Object {
    late: Arc<AtomicBool>,
    /// What the app has described.
    wanted: Mutex<Option<Trigger>>,
}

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
        let describe = |what, modifiers: WEnum<Held>| {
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
            *self.wanted.lock().unwrap_or_else(PoisonError::into_inner) = Some((what, held));
        };
        match request {
            Request::SetKeyTrigger { keysym, modifiers } => describe(What::Key(Keysym::new(keysym)), modifiers),
            Request::SetButtonTrigger { button, modifiers } => describe(What::Button(button), modifiers),
            Request::Commit => {
                self.late.store(true, Relaxed);
                let wanted = *self.wanted.lock().unwrap_or_else(PoisonError::into_inner);
                match wanted {
                    Some(wanted) => state.commit_hotkey(object, wanted),
                    None => object.post_error(xx_hotkey_v1::Error::NoTrigger, "a commit without a trigger"),
                }
            }
            // There is one seat, and what a hotkey is for is not shown yet.
            _ => {}
        }
    }

    fn destroyed(&self, state: &mut State, _: ClientId, object: &XxHotkeyV1) {
        state.input.hotkeys.bind(&object.id(), None);
        state.input.hotkeys.all.remove(&object.id());
    }
}

#[cfg(test)]
mod tests {
    use dwerg_settings::Settings;
    use smithay::input::keyboard::xkb;

    use super::*;

    /// The digits, the letters and what is between and beside them, from `linux/input-event-codes.h`.
    const WRITING: [std::ops::RangeInclusive<u32>; 5] = [2..=13, 16..=27, 30..=41, 43..=53, 86..=86];

    /// Beside an American layout, since what is a letter there can be anything in another one.
    #[test]
    fn no_key_that_writes_is_taken_alone_in_any_layout_there_is() {
        let rules = std::fs::read_to_string("/usr/share/X11/xkb/rules/evdev.lst").unwrap();
        let of = |name: &str| rules.split(name).nth(1).unwrap().split("\n!").next().unwrap().lines().skip(1);
        let layouts = of("! layout").filter_map(|line| Some((line.split_whitespace().next()?, "")));
        let variants = of("! variant").filter_map(|line| {
            let (variant, of) = line.trim().split_once(char::is_whitespace)?;
            Some((of.trim().split(':').next()?, variant))
        });
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let settings = Settings::default();
        let mut count = 0;
        for (layout, variant) in layouts.chain(variants) {
            let (names, variants) = (format!("us,{layout}"), format!(",{variant}"));
            let flags = xkb::KEYMAP_COMPILE_NO_FLAGS;
            let Some(keymap) = xkb::Keymap::new_from_names(&context, "", "", &names, &variants, None, flags) else {
                continue;
            };
            let bindings = Bindings::new(&keymap, &settings.keys);
            for key in WRITING.into_iter().flatten() {
                for sym in bindings.symbols_of(key) {
                    let goes = goes(&bindings, (What::Key(sym), Modifiers::default()));
                    assert_eq!(goes, None, "{sym:?} on key {key} of {layout}({variant})");
                }
            }
            count += 1;
        }
        assert!(count > 100, "{count} layouts");
    }
}
