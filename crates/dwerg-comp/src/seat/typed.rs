//! Keys that a program types: `virtual-keyboard-v1`, and `input-method-v2` of the user's own input method.
//!
//! They go to the app that has the keyboard and are nobody else's: no key of the desktop, no hotkey, nothing of what the real
//! keyboard holds, and no press of the user's. A program can have a layout of its own, which the app is given before its keys
//! and which is taken back before a real one. What the desktop asks the user gets none, and no input method hears what is
//! typed there.

use std::collections::BTreeSet;

use smithay::{
    backend::input::{Event, InputEvent, KeyState, KeyboardKeyEvent},
    input::keyboard::{KeymapFile, KeymapFileId, SerializedMods, xkb},
    reexports::{
        wayland_protocols::wp::text_input::zv3::server::zwp_text_input_v3::{ContentHint, ContentPurpose},
        wayland_server::{
            DisplayHandle, Resource,
            backend::ObjectId,
            protocol::{wl_keyboard, wl_keyboard::WlKeyboard, wl_surface::WlSurface},
        },
    },
    utils::SERIAL_COUNTER,
    wayland::{
        input_method::{InputMethodManagerState, InputMethodSeat},
        text_input::TextInputSeat,
        virtual_keyboard::{
            VirtualKeyboardBackend, VirtualKeyboardDevice, VirtualKeyboardHandler, VirtualKeyboardManagerState,
            VirtualKeyboardSpecialEvent,
        },
    },
};

use super::{XKB_KEYS, silent::Silence};
use crate::{
    State,
    access::{Access, Restricted},
    input::hotkeys::is_shells,
};

/// The number of the one key in the layout of a symbol. It is no modifier and no key of the desktop in any other.
const SYMBOL_KEY: u32 = 30;

/// The layouts of the symbols that were typed last, with the newest at the end.
#[derive(Default)]
struct Symbols(Vec<(u32, KeymapFile)>);

impl Symbols {
    /// More than a text has of them at a time.
    const MOST: usize = 128;

    fn layout(&mut self, symbol: u32) -> Option<KeymapFile> {
        let layout = match self.0.iter().position(|(of, _)| *of == symbol) {
            Some(at) => self.0.remove(at).1,
            None => layout_of(symbol)?,
        };
        if self.0.len() == Self::MOST {
            self.0.remove(0);
        }
        self.0.push((symbol, layout.clone()));
        Some(layout)
    }
}

/// A layout with one key, which has this symbol. It names all it needs itself: this is made between two inputs, where
/// nothing may be read from the disk. Xwayland refuses a layout without virtual modifiers or a compatibility map, and xkbcommon
/// only writes the parts of that map that a key uses.
fn layout_of(symbol: u32) -> Option<KeymapFile> {
    let (key, name) = (SYMBOL_KEY + XKB_KEYS, xkb::keysym_get_name(symbol.into()));
    let text = format!(
        "xkb_keymap {{ xkb_keycodes {{ minimum = 8; maximum = 255; <K> = {key}; }}; \
         xkb_types {{ virtual_modifiers NumLock; \
         type \"ONE_LEVEL\" {{ modifiers = none; level_name[Level1] = \"Any\"; }}; }}; \
         xkb_compat {{ virtual_modifiers NumLock; interpret {name} {{ repeat = False; }}; }}; \
         xkb_symbols {{ key <K> {{ type = \"ONE_LEVEL\", [ {name} ] }}; }}; }};"
    );
    let context = xkb::Context::new(xkb::CONTEXT_NO_DEFAULT_INCLUDES | xkb::CONTEXT_NO_ENVIRONMENT_NAMES);
    let (format, flags) = (xkb::KEYMAP_FORMAT_TEXT_V1, xkb::KEYMAP_COMPILE_NO_FLAGS);
    xkb::Keymap::new_from_string(&context, text, format, flags).map(|keymap| KeymapFile::new(&keymap))
}

pub struct Typed {
    _keyboards: VirtualKeyboardManagerState,
    _methods: InputMethodManagerState,
    /// What each keyboard says is held, once it has said so.
    modifiers: Vec<(VirtualKeyboardDevice, SerializedMods)>,
    /// The keys that are down, and the surface that heard of each.
    down: Vec<(VirtualKeyboardDevice, u32, WlSurface)>,
    /// The keyboards of the focused app that were given another layout.
    told: Vec<(WlKeyboard, KeymapFileId)>,
    /// The keys of the real keyboard whose press went to the app and not to an input method.
    pub(super) to_app: BTreeSet<u32>,
    /// The input method that the user has.
    method: Option<ObjectId>,
    /// It has the keyboard.
    grabbed: bool,
    pub(super) silence: Silence,
    /// The surface whose field was for a password when its app was asked to tell of it again.
    secret: Option<WlSurface>,
    /// The focused app knows of other modifiers than those of the real keyboard.
    pub(super) holds: bool,
    symbols: Symbols,
}

impl Typed {
    pub fn new(display: &DisplayHandle, access: &Access) -> Self {
        Self {
            _keyboards: VirtualKeyboardManagerState::new::<State, _>(
                display,
                access.filter(Restricted::VirtualKeyboard),
            ),
            _methods: InputMethodManagerState::new::<State, _>(display, access.filter(Restricted::InputMethod)),
            modifiers: Vec::new(),
            down: Vec::new(),
            told: Vec::new(),
            to_app: BTreeSet::new(),
            method: None,
            grabbed: false,
            silence: Silence::default(),
            secret: None,
            holds: false,
            symbols: Symbols::default(),
        }
    }
}

/// Who hears of a key of the real keyboard.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Hears {
    /// An input method of the user's, before the app does.
    Method,
    App,
    /// It was pressed for an input method that is gone.
    Nobody,
}

impl State {
    /// Who gets a key of the real keyboard. A release goes where the press went.
    pub(super) fn who_hears(&mut self, key: u32, pressed: bool) -> Hears {
        if pressed {
            self.look_at_letters();
        }
        let grabbed = self.seats.seat().input_method().keyboard_grabbed();
        if !pressed {
            return match self.seats.typed.to_app.remove(&key) {
                true => Hears::App,
                false if grabbed => Hears::Method,
                false => Hears::Nobody,
            };
        }
        if grabbed && !self.method_hangs() && !self.is_private() {
            return Hears::Method;
        }
        self.seats.typed.to_app.insert(key);
        Hears::App
    }

    pub(crate) fn look_at_methods(&mut self) {
        let method = self.seats.seat().input_method();
        let (is, grabbed) = (method.instance_id(), method.keyboard_grabbed());
        let same = is == self.seats.typed.method;
        let had_keys = std::mem::replace(&mut self.seats.typed.grabbed, grabbed);
        if had_keys && !grabbed || !same {
            self.forget_silence(same);
            // What changed while the input method had the keyboard is news to the app.
            self.reads_by_seat();
        }
        if !same && is.is_some() {
            self.ask_for_field();
        }
        self.seats.typed.method = is;
    }

    /// An input method that has just begun is not told of the field in use, so the app is made to tell of it again. Until it
    /// has, a field for a password is still one.
    pub(super) fn ask_for_field(&mut self) {
        let input = self.seats.seat().text_input().clone();
        if let Some(field) = input.text_field() {
            let secret = asks_secret(&field.surface, field.content_hint, field.content_purpose);
            self.seats.typed.secret = secret.then_some(field.surface);
        }
        input.leave();
        input.enter();
    }

    /// The surface with the keyboard, when that is in a field for a password.
    fn secret_field(&self) -> Option<WlSurface> {
        match self.seats.seat().text_input().text_field() {
            Some(field) => {
                asks_secret(&field.surface, field.content_hint, field.content_purpose).then_some(field.surface)
            }
            None => self.seats.typed.secret.clone().filter(|secret| Some(secret) == self.keyboard_focus().as_ref()),
        }
    }

    /// Whether an input method hears nothing of what the user types: the desktop asks, or an app does for a password.
    pub(crate) fn is_private(&self) -> bool {
        self.asks_for_desktop(self.keyboard_focus().as_ref()) || self.secret_field().is_some()
    }

    /// Whether an input method may write into a field that an app tells of, and hear what is in it.
    pub(super) fn field_is_for_methods(
        &mut self,
        surface: &WlSurface,
        hint: ContentHint,
        purpose: ContentPurpose,
    ) -> bool {
        self.seats.typed.secret = None;
        !self.asks_for_desktop(Some(surface)) && !self.method_hangs() && !asks_secret(surface, hint, purpose)
    }

    /// The surface that a program types into. A password manager can do that in an app, and nothing answers for the user in
    /// what the desktop itself asks.
    fn typed_into(&self, device: Option<&VirtualKeyboardDevice>) -> Option<WlSurface> {
        // Only the shell's own keyboard can answer its dialogs. The lock has a separate connection.
        if let Some(focus) = self.keyboard_focus()
            && is_shells(&focus)
            && !self.is_locked()
            && device.and_then(|d| d.client()).is_some_and(|client| Some(client) == focus.client())
            && self.seats.seat().text_input().text_field().is_some_and(|field| field.surface == focus)
        {
            return Some(focus);
        }
        let secret = self.secret_field().is_some_and(|surface| is_shells(&surface));
        self.keyboard_focus().filter(|focus| !secret && !self.asks_for_desktop(Some(focus)))
    }

    fn keyboards_of(&self, surface: &WlSurface) -> Vec<WlKeyboard> {
        let keyboard = self.seats.keyboard_handle();
        let Some((keyboard, client)) = keyboard.zip(surface.client()) else { return Vec::new() };
        keyboard.client_keyboards(&client).collect()
    }

    /// Has the focused app read what comes next by the layout and the modifiers of a program's keyboard.
    fn reads_by(&mut self, device: &VirtualKeyboardDevice, surface: &WlSurface) {
        let Some(keyboard) = self.seats.keyboard_handle() else { return };
        let seats = keyboard.keymap_file();
        let keymap = device.keymap().unwrap_or_else(|| seats.clone());
        for to in self.keyboards_of(surface) {
            let told = self.seats.typed.told.iter().position(|(keyboard, _)| *keyboard == to);
            if told.map_or(seats.id(), |at| self.seats.typed.told[at].1) == keymap.id() {
                continue;
            }
            send_keymap(&keymap, &to);
            if let Some(at) = told {
                self.seats.typed.told.remove(at);
            }
            if keymap.id() != seats.id() {
                self.seats.typed.told.push((to, keymap.id()));
            }
        }
        let said = self.seats.typed.modifiers.iter().find(|(of, _)| of == device);
        let mut modifiers = said.map(|(_, modifiers)| *modifiers).unwrap_or_default();
        // An input method was told the layout in use and hands the keys on as it got them.
        let method = self.seats.seat().input_method().keyboard_grab_client();
        if method.is_some() && method == device.client() {
            modifiers.layout_effective = keyboard.modifier_state().serialized.layout_effective;
        }
        self.seats.typed.holds = true;
        self.tell_held(surface, modifiers);
    }

    pub(crate) fn tell_held(&self, surface: &WlSurface, held: SerializedMods) {
        let serial = SERIAL_COUNTER.next_serial().into();
        for to in self.keyboards_of(surface) {
            to.modifiers(serial, held.depressed, held.latched, held.locked, held.layout_effective);
        }
    }

    fn typed_key(&mut self, device: VirtualKeyboardDevice, key: u32, pressed: bool) {
        let held = self.seats.typed.down.iter().position(|(of, down, _)| (of, *down) == (&device, key));
        let to = match held {
            Some(_) if pressed => return,
            Some(at) => self.seats.typed.down.remove(at).2,
            None if !pressed => return,
            None => {
                if self.comes_too_late(device.client().as_ref(), Some(key)) {
                    return;
                }
                let Some(to) = self.typed_into(Some(&device)) else { return };
                self.reads_by(&device, &to);
                self.seats.typed.down.push((device, key, to.clone()));
                to
            }
        };
        let serial = SERIAL_COUNTER.next_serial();
        if pressed {
            self.hears_else();
        }
        self.tell_key(&to, key, pressed, serial.into());
    }

    /// Has the focused app get a symbol that no key of the user's layout has: by a layout with that symbol alone, which is
    /// taken back before the next key.
    pub(crate) fn type_symbol(&mut self, symbol: u32) {
        let Some(surface) = self.typed_into(None) else { return };
        let Some(keymap) = self.seats.typed.symbols.layout(symbol) else {
            tracing::debug!(symbol, "a symbol is not typed");
            return;
        };
        self.reads_by_seat();
        for to in self.keyboards_of(&surface) {
            send_keymap(&keymap, &to);
            self.seats.typed.told.push((to, keymap.id()));
        }
        self.seats.typed.holds = true;
        self.tell_held(&surface, SerializedMods::default());
        self.hears_else();
        for pressed in [true, false] {
            self.tell_key(&surface, SYMBOL_KEY, pressed, SERIAL_COUNTER.next_serial().into());
        }
    }

    pub(crate) fn tell_key(&self, surface: &WlSurface, key: u32, pressed: bool, serial: u32) {
        let state = if pressed { wl_keyboard::KeyState::Pressed } else { wl_keyboard::KeyState::Released };
        for to in self.keyboards_of(surface) {
            to.key(serial, self.input_time().millis(), key, state);
        }
    }

    /// The app reads by the real keyboard again. Before a key of that, and before the app loses the keyboard.
    pub(crate) fn reads_by_seat(&mut self) {
        let typed = &mut self.seats.typed;
        let told = std::mem::take(&mut typed.told);
        if !std::mem::take(&mut typed.holds) {
            return;
        }
        let Some(keyboard) = self.seats.keyboard_handle() else { return };
        if !told.is_empty() {
            // Its number is another key in the other layout.
            for (_, key, surface) in std::mem::take(&mut self.seats.typed.down) {
                self.tell_key(&surface, key, false, SERIAL_COUNTER.next_serial().into());
            }
            for (to, _) in told {
                send_keymap(&keyboard.keymap_file(), &to);
            }
        }
        self.tell_seats_held();
    }

    /// Tells the app what is held on the real keyboard.
    pub(super) fn tell_seats_held(&self) {
        if let Some((surface, keyboard)) = self.keyboard_focus().zip(self.seats.keyboard_handle()) {
            self.tell_held(&surface, keyboard.modifier_state().serialized);
        }
    }

    /// The keyboard goes to another surface, and with that nothing is held any more for the one that had it.
    pub(super) fn leaves_typed(&mut self) {
        self.reads_by_seat();
        self.seats.typed.down.clear();
        self.seats.typed.secret = None;
        self.forget_kept();
    }
}

/// Whether a field is one for a password. `SensitiveData` only asks that nothing is stored, as an app can of a private window,
/// where people write as well. In a field of the shell's it is a password too.
fn asks_secret(surface: &WlSurface, hint: ContentHint, purpose: ContentPurpose) -> bool {
    matches!(purpose, ContentPurpose::Password | ContentPurpose::Pin)
        || hint.contains(ContentHint::HiddenText)
        || hint.contains(ContentHint::SensitiveData) && is_shells(surface)
}

fn send_keymap(keymap: &KeymapFile, to: &WlKeyboard) {
    if let Err(error) = keymap.send(to) {
        tracing::warn!(%error, "an app was not given the layout of what types into it");
    }
}

impl VirtualKeyboardHandler for State {
    fn process_virtual_keyboard_event(&mut self, event: InputEvent<VirtualKeyboardBackend>) {
        match event {
            InputEvent::Keyboard { event } => {
                let key = event.key_code().raw() - XKB_KEYS;
                self.typed_key(event.device(), key, event.state() == KeyState::Pressed);
            }
            InputEvent::Special(VirtualKeyboardSpecialEvent::Modifiers {
                device,
                mods_depressed: depressed,
                mods_latched: latched,
                mods_locked: locked,
                group: layout_effective,
            }) => {
                let all = &mut self.seats.typed.modifiers;
                all.retain(|(of, _)| *of != device);
                all.push((device.clone(), SerializedMods { depressed, latched, locked, layout_effective }));
                // A program can hold Ctrl for a click.
                let late = self.comes_too_late(device.client().as_ref(), None);
                if let Some(to) = self.typed_into(Some(&device)).filter(|_| !late) {
                    self.reads_by(&device, &to);
                }
            }
            InputEvent::DeviceRemoved { device } => {
                self.seats.typed.modifiers.retain(|(of, _)| *of != device);
                self.reads_by_seat();
            }
            // The layout is told with the next key.
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{fs::File, os::unix::fs::MetadataExt as _};

    use super::*;

    #[test]
    fn the_layout_of_a_symbol_is_made_once() {
        let mut symbols = Symbols::default();
        let mut file = |symbol: u32| {
            let mut file = None;
            let layout = symbols.layout(symbol).unwrap();
            layout.with_fd(true, |fd, _| file = Some(File::from(fd.try_clone_to_owned().unwrap()))).unwrap();
            // The number of a descriptor is given out again, this one is not.
            file.unwrap().metadata().unwrap().ino()
        };
        let face = 0x0101_f600;
        let first = file(face);
        // Another one that is as new would have a file of its own beside the first.
        assert_ne!(file(0x0101_f680), first);
        assert_eq!(file(face), first);
        for symbol in 0..Symbols::MOST as u32 * 2 {
            file(0x0100_4e00 + symbol);
        }
        assert_eq!(symbols.0.len(), Symbols::MOST);
    }

    #[test]
    fn the_layout_of_a_symbol_has_that_on_its_key() {
        for symbol in [0x0101_f600, 0x0100_4e2d, 0xff0d, 0xe9, 0x31] {
            let mut read = None;
            let layout = layout_of(symbol).unwrap();
            let maps = |fd: std::os::fd::BorrowedFd<'_>, size| {
                let context = xkb::Context::new(xkb::CONTEXT_NO_DEFAULT_INCLUDES);
                let (format, flags) = (xkb::KEYMAP_FORMAT_TEXT_V1, xkb::KEYMAP_COMPILE_NO_FLAGS);
                // SAFETY: the file is sealed.
                read = unsafe {
                    xkb::Keymap::new_from_fd(&context, fd.try_clone_to_owned().unwrap(), size, format, flags)
                }
                .unwrap();
            };
            layout.with_fd(true, maps).unwrap();
            let syms = read.unwrap();
            let syms = syms.key_get_syms_by_level((SYMBOL_KEY + XKB_KEYS).into(), 0, 0);
            assert_eq!(syms.iter().map(|sym| sym.raw()).collect::<Vec<_>>(), [symbol]);
        }
    }
}
