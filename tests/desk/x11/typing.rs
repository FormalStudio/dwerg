//! Text from a popup of the shell for an X11 app.

use dwerg_comp::control::Command;
use dwerg_test::Desk;
use x11rb::protocol::{Event, xproto::ConnectionExt as _};

use super::{
    client::{X11App, x11_app},
    key, open,
};
use crate::{protocols::paste::Picker, windows::BLUE};

const KEY_A: u32 = 30;
const CONTROL: u32 = 29;
const CAPS_LOCK: u32 = 58;

const TYPED: &str = "Committed { way: Value(Typed) }";

/// What the app reads out of the keys it heard, as toolkits do: what each means now, and what is held.
fn read(app: &X11App) -> Vec<([u32; 2], u16)> {
    let keys = app.events().into_iter().filter_map(|event| match event {
        Event::KeyPress(key) => Some((key.detail, key.state.into())),
        _ => None,
    });
    keys.map(|(code, held)| (meaning(app, code), held)).collect()
}

/// What a key means without Shift and with it.
fn meaning(app: &X11App, code: u8) -> [u32; 2] {
    let map = app.connection.get_keyboard_mapping(code, 1).unwrap().reply().unwrap();
    [map.keysyms[0], map.keysyms[1]]
}

/// The characters with nothing held.
fn text(text: &str) -> Vec<([u32; 2], u16)> {
    let sym = |letter| if (letter as u32) < 0x100 { letter as u32 } else { 0x100_0000 + letter as u32 };
    text.chars().map(|letter| ([sym(letter); 2], 0)).collect()
}

#[test]
fn an_x11_app_gets_the_text_typed_whatever_is_held_and_its_clipboard_stays() {
    let desk = Desk::start(&["640x480"]);
    let app = x11_app(&desk);
    let window = app.window("field", (0, 0, 200, 200), BLUE);
    open(&desk, &app, window, "field");
    let clipboard = app.atom("CLIPBOARD");
    app.connection.set_selection_owner(window, clipboard, x11rb::CURRENT_TIME).unwrap();
    key(&desk, CAPS_LOCK);
    desk.control(&Command::Key { code: CONTROL, pressed: true });
    let mut picker = Picker::new(&desk);
    picker.open(&desk);
    app.events();

    for part in ["😀", "👩🏽\u{200d}🤝\u{200d}👨🏿", "É→é", "😀"] {
        assert_eq!(picker.commit(part), TYPED);
        desk.settle();
        assert_eq!(read(&app), text(part));
    }
    // The next keys mean what they did, with what is held and locked.
    picker.close();
    desk.settle();
    assert_eq!(read(&app), []);
    key(&desk, KEY_A);
    desk.settle();
    assert_eq!(read(&app), [([0x61, 0x41], 0b110)]);
    let owner = app.connection.get_selection_owner(clipboard).unwrap().reply().unwrap().owner;
    assert_eq!(owner, window);
}

#[test]
fn text_is_typed_right_after_the_layout_changed() {
    let desk = Desk::start(&["640x480"]);
    let app = x11_app(&desk);
    let window = app.window("field", (0, 0, 200, 200), BLUE);
    open(&desk, &app, window, "field");
    let mut picker = Picker::new(&desk);
    picker.open(&desk);
    app.events();
    for layout in ["us(dvorak)", "es", "us"] {
        assert_eq!(picker.commit("x😀"), TYPED);
        desk.settle();
        assert_eq!(read(&app), text("x😀"), "before {layout}");
        desk.control(&Command::Settings { toml: format!("keyboard.layouts = [\"{layout}\"]") });
    }
    assert_eq!(picker.commit("x😀"), TYPED);
    desk.settle();
    assert_eq!(read(&app), text("x😀"));
}

/// An app asks what a key means when it comes to it, which can be after the next text.
#[test]
fn a_key_keeps_its_meaning_for_the_texts_after_it() {
    let desk = Desk::start(&["640x480"]);
    let app = x11_app(&desk);
    let window = app.window("field", (0, 0, 200, 200), BLUE);
    open(&desk, &app, window, "field");
    let mut picker = Picker::new(&desk);
    picker.open(&desk);
    app.events();
    for part in ["🚀", "🔥", "🌙"] {
        assert_eq!(picker.commit(part), TYPED);
    }
    desk.settle();
    assert_eq!(read(&app), text("🚀🔥🌙"));
}
