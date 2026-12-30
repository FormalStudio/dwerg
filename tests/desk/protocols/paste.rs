//! Text from a popup of the shell for an app without a text field: what the app hears, and that the clipboard stays whose
//! it was.

use std::os::fd::AsFd;

use dwerg_comp::control::Command;
use dwerg_protocol::client::{dwerg_input_method_v1::DwergInputMethodV1, dwerg_surface_v1::Placement};
use dwerg_test::{Desk, Role};
use wayland_client::{
    Proxy,
    protocol::{wl_data_device::WlDataDevice, wl_keyboard::WlKeyboard},
};
use wayland_protocols::{
    ext::data_control::v1::client::ext_data_control_manager_v1::ExtDataControlManagerV1,
    xdg::activation::v1::client::xdg_activation_v1::XdgActivationV1,
};

use super::clipboard::{TEXT, offered, paste, source, with_clipboard};
use crate::windows::{
    BLUE, click,
    client::{App, Made, Part},
    shell,
};

/// From `linux/input-event-codes.h`.
const A: u32 = 30;
const V: u32 = 47;
const DOT: u32 = 52;

/// The types that text is offered as.
fn types() -> Option<Vec<String>> {
    Some([TEXT, "UTF8_STRING", "text/plain", "TEXT", "STRING"].map(str::to_owned).into())
}

pub struct Picker {
    shell: App,
    part: Part,
    method: DwergInputMethodV1,
}

impl Picker {
    pub fn new(desk: &Desk) -> Self {
        let mut shell = shell(desk);
        let part = shell.part(Role::Popup, "emoji-picker", None, (200, 100));
        part.role.set_placement(Placement::Caret);
        let method = part.role.get_input_method(&shell.handle, ());
        shell.fill(&part, (200, 100), BLUE);
        Self { shell, part, method }
    }

    pub fn open(&mut self, desk: &Desk) {
        desk.control(&Command::Toggle { name: "emoji-picker".into() });
        self.shell.sync();
    }

    /// Opens it with the token of an app, and says whether it did.
    pub fn opens_with(&mut self, desk: &Desk, token: &str) -> bool {
        self.shell.bind::<XdgActivationV1>().activate(token.into(), &self.part.surface);
        self.shell.sync();
        desk.report().surfaces.iter().any(|surface| surface.name == "emoji-picker" && surface.open)
    }

    pub fn close(&mut self) {
        self.part.role.close();
        self.shell.sync();
    }

    /// Types this, and says what became of it.
    pub fn commit(&mut self, text: &str) -> String {
        self.asks(text);
        self.answers().pop().unwrap()
    }

    /// Types this. An X11 app has it some time later.
    pub fn asks(&mut self, text: &str) {
        self.method.commit(text.into());
        self.shell.sync();
    }

    /// What became of all that it has typed since it was asked the last time.
    pub fn answers(&mut self) -> Vec<String> {
        self.shell.sync();
        let told = self.shell.told(&self.method).into_iter().filter(|event| event.starts_with("Committed"));
        let told = told.map(str::to_owned).collect();
        self.shell.forget();
        told
    }
}

/// The keys that an app heard, with the modifiers that were held.
fn keys(app: &App, keyboard: &WlKeyboard) -> Vec<(u32, u32)> {
    let number = |event: &str, name: &str| {
        let (_, rest) = event.split_once(&format!("{name}: ")).unwrap();
        rest.split([',', ' ']).next().unwrap().parse::<u32>().unwrap()
    };
    let (mut held, mut keys) = (0, Vec::new());
    for event in app.told(keyboard) {
        if event.starts_with("Modifiers") {
            held = number(event, "mods_depressed");
        } else if event.starts_with("Key ") && event.contains("Pressed") {
            keys.push((held, number(event, "key")));
        }
    }
    keys
}

fn read(app: &mut App, owner: &mut App, device: &WlDataDevice) -> Vec<u8> {
    let Some(Made::Offer(offer)) = app.made(device).pop() else { panic!("nothing is offered") };
    paste(app, owner, |pipe| offer.receive(TEXT.into(), pipe.as_fd()))
}

fn press(desk: &Desk, code: u32) {
    for pressed in [true, false] {
        desk.control(&Command::Key { code, pressed });
    }
}

#[test]
fn an_app_without_a_text_field_pastes_and_the_clipboard_stays_as_it_was() {
    let desk = Desk::start(&["640x480"]);
    let mut history = shell(&desk);
    let control: ExtDataControlManagerV1 = history.bind();
    let all = control.get_data_device(&history.seat, &history.handle, ());
    let (mut owner, manager, device) = with_clipboard(&desk, "first", 0.);
    let copied = source(&mut owner, &manager, &[TEXT, "text/html"], b"abc");
    device.set_selection(Some(&copied), 0);
    owner.sync();
    let (mut app, _, other) = with_clipboard(&desk, "second", 300.);
    let mut picker = Picker::new(&desk);
    picker.open(&desk);
    history.sync();
    history.forget();
    app.forget();

    for text in ["😀", "👋🏽"] {
        assert_eq!(picker.commit(text), "Committed { way: Value(Pasted) }");
        app.sync();
        assert_eq!(offered(&app, &other), types());
        assert_eq!(read(&mut app, &mut owner, &other), text.as_bytes());
    }
    let keyboard = app.keyboard.clone();
    assert_eq!(keys(&app, &keyboard), [(4, V), (4, V)], "Ctrl+V");
    let Some(Made::Offer(pasted)) = app.made(&other).pop() else { panic!() };

    // Its own clipboard is back before the next key.
    picker.close();
    app.sync();
    assert_eq!(offered(&app, &other), types(), "it may read late");
    app.forget();
    press(&desk, A);
    app.sync();
    assert_eq!(app.order(&[other.id(), keyboard.id()])[..3], ["DataOffer", "Selection", "Key"]);
    assert_eq!(keys(&app, &keyboard).last().map(|key| key.1), Some(A));
    assert_eq!(read(&mut app, &mut owner, &other), b"abc");
    assert_eq!(paste(&mut app, &mut owner, |pipe| pasted.receive(TEXT.into(), pipe.as_fd())), "👋🏽".as_bytes());
    history.sync();
    assert!(history.told(&all).is_empty(), "a history hears nothing");
    owner.sync();
    assert_eq!(owner.last(&copied, "Cancelled"), None);
}

#[test]
fn a_press_in_the_app_ends_the_paste_too() {
    let desk = Desk::start(&["640x480"]);
    let (mut app, _, device) = with_clipboard(&desk, "second", 300.);
    let mut picker = Picker::new(&desk);
    picker.open(&desk);
    assert_eq!(picker.commit("x"), "Committed { way: Value(Pasted) }");
    picker.close();
    click(&desk, 310., 110.);
    app.sync();
    assert_eq!(offered(&app, &device), None);
}

#[test]
fn a_terminal_gets_shift_too_and_the_key_is_the_one_with_the_v() {
    let desk = Desk::start(&["640x480"]);
    desk.control(&Command::Settings { toml: "keyboard.layouts = [\"us(dvorak)\"]".into() });
    let (mut app, ..) = with_clipboard(&desk, "org.gnome.Ptyxis", 300.);
    let mut picker = Picker::new(&desk);
    picker.open(&desk);
    app.forget();
    assert_eq!(picker.commit("→"), "Committed { way: Value(Pasted) }");
    app.sync();
    assert_eq!(keys(&app, &app.keyboard), [(5, DOT)]);
}

/// Toolkits read their own copy and no offer while they own the clipboard.
#[test]
fn an_app_that_owns_the_clipboard_gets_the_text_typed() {
    let desk = Desk::start(&["640x480"]);
    let (mut app, manager, device) = with_clipboard(&desk, "first", 0.);
    let copied = source(&mut app, &manager, &[TEXT], b"abc");
    device.set_selection(Some(&copied), 0);
    app.sync();
    let mut picker = Picker::new(&desk);
    picker.open(&desk);
    app.forget();
    assert_eq!(picker.commit("a😀"), "Committed { way: Value(Typed) }");
    app.sync();
    let order = app.order(&[app.keyboard.id()]);
    assert_eq!(order.iter().filter(|event| **event == "Keymap").count(), 2, "one for the text, and its own again");
    assert_eq!(keys(&app, &app.keyboard).len(), 2);
    assert!(app.told(&app.keyboard).iter().all(|event| !event.contains("mods_depressed: 4")));
    assert_eq!((app.last(&copied, "Cancelled"), app.last(&device, "Selection")), (None, None));
}

#[test]
fn without_a_window_the_text_is_copied() {
    let desk = Desk::start(&["640x480"]);
    let mut picker = Picker::new(&desk);
    assert_eq!(picker.commit("too early"), "Committed { way: Value(NotDelivered) }");
    picker.open(&desk);
    assert_eq!(picker.commit("😀"), "Committed { way: Value(Copied) }");
    picker.close();
    let (mut app, _, device) = with_clipboard(&desk, "first", 0.);
    assert_eq!(offered(&app, &device), types());
    let shell = &mut picker.shell;
    assert_eq!(read(&mut app, shell, &device), "😀".as_bytes());
}
