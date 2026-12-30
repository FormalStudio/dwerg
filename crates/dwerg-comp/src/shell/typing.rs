//! Typing into the focused app from a popup of the shell. The popup gets the keys and the app keeps the focus, so its
//! caret and its selection stay.

use std::{ffi::OsStr, time::Duration};

use dwerg_protocol::server::{
    dwerg_input_method_v1::{self, DwergInputMethodV1, KeyState, Modifiers, Purpose, Way},
    dwerg_surface_v1::Reason,
};
use smithay::{
    input::keyboard::{
        Keycode, Keysym, ModifiersState,
        xkb::{self, compose},
    },
    reexports::{
        wayland_protocols::wp::text_input::zv3::server::zwp_text_input_v3::ContentHint,
        wayland_server::{
            Client, DataInit, DisplayHandle, Resource, backend::ClientId, protocol::wl_surface::WlSurface,
        },
    },
    wayland::{Dispatch2, xdg_activation::XdgActivationTokenData},
};

use crate::{State, TimerId};

/// The input method of a popup.
pub(super) struct Typing {
    pub object: DwergInputMethodV1,
    /// Keys go to the popup.
    borrowed: bool,
    /// What the shell knows of the field, while the popup is open.
    told: Option<(bool, Purpose)>,
    /// What had the focus when the popup opened, which is who it types for.
    into: Option<WlSurface>,
    /// The bytes of each commit since the popup opened, or none for one that nobody took.
    commits: Vec<Option<u32>>,
}

impl Typing {
    pub fn new(object: DwergInputMethodV1) -> Self {
        Self { object, borrowed: false, told: None, into: None, commits: Vec::new() }
    }
}

/// A key that is held and types again and again.
struct Repeat {
    code: Keycode,
    timer: TimerId,
}

/// Turns keys into text.
pub(super) struct Keys {
    compose: Option<compose::State>,
    repeat: Option<Repeat>,
}

impl Keys {
    pub fn new() -> Self {
        let set = |name| std::env::var_os(name).filter(|value| !value.is_empty());
        let locale = ["LC_ALL", "LC_CTYPE", "LANG"].into_iter().find_map(set).unwrap_or_else(|| "C".into());
        Self { compose: table(&locale).map(|table| compose::State::new(&table, compose::STATE_NO_FLAGS)), repeat: None }
    }

    /// What a key types: nothing in the middle of a sequence, and all of it at its end.
    fn text(&mut self, sym: Keysym, modifiers: &ModifiersState) -> String {
        if modifiers.ctrl || modifiers.alt || modifiers.logo {
            return String::new();
        }
        let plain = || sym.key_char().filter(|c| !c.is_control()).map(String::from).unwrap_or_default();
        let Some(compose) = &mut self.compose else { return plain() };
        if compose.feed(sym) == compose::FeedResult::Ignored {
            return String::new();
        }
        match compose.status() {
            compose::Status::Nothing => plain(),
            compose::Status::Composing => String::new(),
            compose::Status::Composed => {
                let text = compose.utf8().unwrap_or_default();
                compose.reset();
                text
            }
            compose::Status::Cancelled => {
                compose.reset();
                String::new()
            }
        }
    }
}

fn table(locale: &OsStr) -> Option<compose::Table> {
    let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
    let table = compose::Table::new_from_locale(&context, locale, compose::COMPILE_NO_FLAGS);
    if table.is_err() {
        tracing::info!(?locale, "no compose sequences for this locale");
    }
    table.ok()
}

fn bits(modifiers: &ModifiersState) -> Modifiers {
    let mut bits = Modifiers::empty();
    bits.set(Modifiers::Shift, modifiers.shift);
    bits.set(Modifiers::Ctrl, modifiers.ctrl);
    bits.set(Modifiers::Alt, modifiers.alt);
    bits.set(Modifiers::Super, modifiers.logo);
    bits.set(Modifiers::CapsLock, modifiers.caps_lock);
    bits.set(Modifiers::NumLock, modifiers.num_lock);
    bits
}

impl State {
    /// The popup that has the keys while the app has the focus, for itself or for a menu that it has open.
    fn borrower(&self) -> Option<&Typing> {
        // Another menu of the shell has the keys itself. One of the app has the focus, and what it holds can be typed into.
        let menu = self.menu().is_some_and(|menu| self.shell_output(&self.xdg.base(menu)).is_some());
        if menu || self.is_modal() {
            return None;
        }
        let open = self.shell.surfaces.iter().find(|s| s.open && s.typing.is_some())?;
        open.typing.as_ref().filter(|typing| typing.borrowed || self.typists_menu().is_some())
    }

    /// Whether the next key goes to a popup that types into the focused app.
    pub(crate) fn borrows_keys(&self) -> bool {
        self.borrower().is_some()
    }

    /// The open popup that types into the focused app, if there is one.
    pub(crate) fn shell_typist(&self) -> Option<&WlSurface> {
        self.shell.surfaces.iter().find(|s| s.open && s.typing.is_some()).map(|s| &s.surface)
    }

    /// A key that was pressed or let go while a popup had borrowed the keyboard.
    pub(crate) fn borrowed_key(&mut self, code: Keycode, sym: Keysym, modifiers: ModifiersState, pressed: bool) {
        if self.shell.keys.repeat.as_ref().is_some_and(|repeat| repeat.code == code) {
            self.stop_repeat();
        }
        if self.borrower().is_none() {
            return;
        }
        self.shell_was_used();
        let state = if pressed { KeyState::Pressed } else { KeyState::Released };
        let text = if pressed { self.shell.keys.text(sym, &modifiers) } else { String::new() };
        self.send_key(sym, text.clone(), modifiers, state);
        let Some(keyboard) = self.seats.keyboard_handle().filter(|_| pressed) else { return };
        if keyboard.key_repeats(code) {
            self.stop_repeat();
            let (_, delay) = keyboard.repeat_info();
            self.repeat(code, sym, text, modifiers, Duration::from_millis(delay.max(0) as u64));
        }
    }

    fn send_key(&mut self, sym: Keysym, text: String, modifiers: ModifiersState, state: KeyState) {
        let time = self.milliseconds();
        if let Some(typing) = self.borrower() {
            typing.object.key(time, sym.raw(), text, bits(&modifiers), state);
        }
    }

    fn repeat(&mut self, code: Keycode, sym: Keysym, text: String, modifiers: ModifiersState, wait: Duration) {
        let rate = self.seats.keyboard_handle().map_or(0, |keyboard| keyboard.repeat_info().0);
        if rate <= 0 {
            return;
        }
        let timer = self.after(wait, move |state| {
            state.shell.keys.repeat = None;
            if state.borrows_keys() {
                state.send_key(sym, text.clone(), modifiers, KeyState::Repeated);
                state.repeat(code, sym, text, modifiers, Duration::from_secs(1) / rate as u32);
            }
        });
        self.shell.keys.repeat = Some(Repeat { code, timer });
    }

    fn stop_repeat(&mut self) {
        if let Some(repeat) = self.shell.keys.repeat.take() {
            self.cancel(repeat.timer);
        }
    }

    /// The popup does not borrow the keys any more, or a menu of it closed. If nothing has them now, the app does.
    pub(crate) fn may_have_given_back(&mut self) {
        if !self.borrows_keys() {
            self.stop_repeat();
            self.tell_modifiers();
        }
    }

    fn tell_modifiers(&mut self) {
        if let Some(keyboard) = self.seats.keyboard_handle() {
            keyboard.advertise_modifier_state(self);
        }
    }

    /// A popup opens: it borrows the keyboard, and hears what it types into.
    pub(super) fn start_typing(&mut self, i: usize) {
        let field = self.field();
        let focus = self.keyboard_focus();
        let Some(typing) = &mut self.shell.surfaces[i].typing else { return };
        (typing.borrowed, typing.told, typing.into) = (true, Some(field), focus);
        typing.object.field(field.0.into(), field.1);
        if let Some(compose) = &mut self.shell.keys.compose {
            compose.reset();
        }
    }

    /// A button of the focused app asks for a popup that types into it. Only the user's last press or key opens one, and one
    /// time, so that an app can only answer them. It does not come over what the user has open.
    pub(crate) fn open_for_app(&mut self, surface: &WlSurface, token: &XdgActivationTokenData) {
        let of = |s: &super::RoleSurface| s.surface == *surface && s.typing.is_some() && !s.open;
        let Some(i) = self.shell.surfaces.iter().position(of) else { return };
        let Some((client, (serial, _))) = token.client_id.as_ref().zip(token.serial.as_ref()) else { return };
        if self.has_popup_of_user() {
            return;
        }
        let focus = self.keyboard_focus().and_then(|focus| focus.client());
        if focus.is_some_and(|focus| focus.id() == *client) && self.take_press_for_menu(client, *serial) {
            self.shell_was_used();
            self.set_open(i, true, Reason::Key);
        }
    }

    /// A popup closes, or has no input method any more.
    pub(super) fn stop_typing(&mut self, i: usize) {
        let Some(typing) = &mut self.shell.surfaces[i].typing else { return };
        (typing.borrowed, typing.told, typing.into) = (false, None, None);
        typing.commits.clear();
        self.stop_repeat();
        self.tell_modifiers();
    }

    /// Whether a text field is in use, and what for.
    pub(crate) fn field(&self) -> (bool, Purpose) {
        let field = self.text_field();
        // An app can say that a field is secret with its hint alone, whatever it is for.
        let secret = (ContentHint::HiddenText | ContentHint::SensitiveData).bits();
        let purpose = field.as_ref().and_then(|field| match Purpose::try_from(field.purpose) {
            Ok(Purpose::Pin) => Some(Purpose::Pin),
            _ if field.hint & secret != 0 => Some(Purpose::Password),
            purpose => purpose.ok(),
        });
        (field.is_some(), purpose.unwrap_or(Purpose::Normal))
    }

    /// The focus went to another field or to none.
    pub(crate) fn field_changed(&mut self) {
        let field = self.field();
        for typing in self.shell.surfaces.iter_mut().filter_map(|s| s.typing.as_mut()) {
            if typing.told.is_some_and(|told| told != field) {
                typing.told = Some(field);
                typing.object.field(field.0.into(), field.1);
            }
        }
        self.forget_commits();
        self.tell_field(false);
    }

    /// The app hears of something else than commits next, from the user or from a program that types.
    pub(crate) fn hears_else(&mut self) {
        self.end_paste();
        self.give_up_x11_texts();
        self.forget_commits();
    }

    /// What is before the caret is not known any more.
    fn forget_commits(&mut self) {
        self.shell.surfaces.iter_mut().filter_map(|s| s.typing.as_mut()).for_each(|typing| typing.commits.clear());
    }

    fn typing_request(&mut self, object: &DwergInputMethodV1, request: dwerg_input_method_v1::Request) {
        let of = |typing: &super::typing::Typing| typing.object == *object;
        let Some(i) = self.shell.surfaces.iter().position(|s| s.typing.as_ref().is_some_and(of)) else { return };
        let open = self.shell.surfaces[i].open;
        let focus = self.keyboard_focus();
        let into = self.shell.surfaces[i].typing.as_ref().and_then(|typing| typing.into.as_ref());
        // The user may have gone somewhere else while this was on its way.
        let same = open && into == focus.as_ref();
        let mut in_field = false;
        if matches!(request, dwerg_input_method_v1::Request::Paste) {
            let way = match focus.filter(|_| same) {
                Some(focus) if self.types_into_x11() => return self.paste_after_x11(focus, object),
                Some(_) => self.paste_clipboard(),
                None => Way::NotDelivered,
            };
            return self.tell_way(object, way);
        }
        let way = match &request {
            dwerg_input_method_v1::Request::Commit { text } if same && focus.is_none() => Some(self.copy_text(text)),
            dwerg_input_method_v1::Request::Commit { text } if same => {
                in_field = self.type_text(text);
                if in_field { Some(Way::Typed) } else { self.paste_text(text, object) }
            }
            _ => Some(Way::NotDelivered),
        };
        let Some(typing) = &mut self.shell.surfaces[i].typing else { return };
        match request {
            dwerg_input_method_v1::Request::Borrow => typing.borrowed = open,
            dwerg_input_method_v1::Request::GiveBack => {
                typing.borrowed = false;
                self.may_have_given_back();
            }
            dwerg_input_method_v1::Request::Commit { text } => {
                if open {
                    typing.commits.push(in_field.then_some(text.len() as u32));
                }
                if let Some(way) = way {
                    self.tell_way(object, way);
                }
            }
            dwerg_input_method_v1::Request::TakeBack => {
                if let Some(bytes) = typing.commits.pop().flatten() {
                    self.delete_before_caret(bytes);
                }
            }
            _ => {}
        }
    }
}

pub struct Object;

impl Dispatch2<DwergInputMethodV1, State> for Object {
    fn request(
        &self,
        state: &mut State,
        _: &Client,
        object: &DwergInputMethodV1,
        request: dwerg_input_method_v1::Request,
        _: &DisplayHandle,
        _: &mut DataInit<'_, State>,
    ) {
        state.typing_request(object, request);
    }

    fn destroyed(&self, state: &mut State, _: ClientId, object: &DwergInputMethodV1) {
        let of = |typing: &Typing| typing.object == *object;
        if let Some(i) = state.shell.surfaces.iter().position(|s| s.typing.as_ref().is_some_and(of)) {
            state.stop_typing(i);
            state.shell.surfaces[i].typing = None;
            state.refresh_focus();
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]
mod tests {
    use super::*;

    fn keys(table: &str) -> Keys {
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let format = compose::FORMAT_TEXT_V1;
        let table = compose::Table::new_from_buffer(&context, table, "C", format, compose::COMPILE_NO_FLAGS);
        Keys { compose: Some(compose::State::new(&table.unwrap(), compose::STATE_NO_FLAGS)), repeat: None }
    }

    #[test]
    fn a_dead_key_types_with_the_next_one() {
        let mut keys = keys("<dead_acute> <e> : \"é\"\n");
        let mut text = |sym| keys.text(sym, &ModifiersState::default());
        assert_eq!([Keysym::e, Keysym::dead_acute, Keysym::e, Keysym::e].map(&mut text), ["e", "", "é", "e"]);
        assert_eq!([Keysym::dead_acute, Keysym::x, Keysym::x].map(&mut text), ["", "", "x"]);
    }

    #[test]
    fn a_shortcut_and_a_key_without_a_character_type_nothing() {
        let mut keys = keys("");
        let ctrl = ModifiersState { ctrl: true, ..ModifiersState::default() };
        assert_eq!(keys.text(Keysym::a, &ctrl), "");
        for sym in [Keysym::Return, Keysym::Escape, Keysym::Left, Keysym::Shift_L] {
            assert_eq!(keys.text(sym, &ModifiersState::default()), "");
        }
    }
}
