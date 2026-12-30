//! Text from a popup of the shell for an X11 app.

use dwerg_comp::control::Command;
use dwerg_test::Desk;
use x11rb::protocol::{Event, xkb::ConnectionExt as _, xproto::ConnectionExt as _};
use xkbcommon::xkb;

use super::{
    client::{X11App, x11_app},
    key, open,
};
use crate::{
    a11y::typed_by,
    input::typed::{focused, keyboard},
    protocols::paste::Picker,
    windows::{BLUE, shell},
};

const KEY_A: u32 = 30;
const CONTROL: u32 = 29;
const CAPS_LOCK: u32 = 58;

/// Of two keys without Shift and with it, in the first group and in the second.
const TEXT: &str = "a😀A🚀α中Α一";

pub(super) const TYPED: &str = "Committed { way: Value(Typed) }";

/// What the app reads out of the keys it heard, as toolkits do: what each means now, and what is held.
pub(super) fn read(app: &X11App) -> Vec<([u32; 2], u16)> {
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

/// Has the picker type this, and says what became of it.
fn commit(desk: &Desk, picker: &mut Picker, text: &str) -> String {
    picker.asks(text);
    desk.settle();
    let mut answers = picker.answers();
    assert_eq!(answers.len(), 1);
    answers.remove(0)
}

/// The characters with nothing held.
pub(super) fn text(text: &str) -> Vec<([u32; 2], u16)> {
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
        assert_eq!(commit(&desk, &mut picker, part), TYPED);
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
        assert_eq!(commit(&desk, &mut picker, "x😀"), TYPED);
        desk.settle();
        assert_eq!(read(&app), text("x😀"), "before {layout}");
        desk.control(&Command::Settings { toml: format!("keyboard.layouts = [\"{layout}\"]") });
    }
    assert_eq!(commit(&desk, &mut picker, "x😀"), TYPED);
    desk.settle();
    assert_eq!(read(&app), text("x😀"));
}

/// The layouts that programs type by: that of tools like `wtype`, one with nothing in it that no key needs, and one whose
/// keys have longer names than X11 has room for.
#[test]
fn every_kind_of_app_reads_the_same_by_the_layout_of_a_program() {
    const SHIFT: u32 = 1;
    let symbols = |a: &str, b: &str| {
        format!(
            "xkb_symbols \"(unnamed)\" {{ \
             key <{a}> {{ type = \"TWO_LEVEL\", [ a, A ], [ Greek_alpha, Greek_ALPHA ] }}; \
             key <{b}> {{ type = \"TWO_LEVEL\", [ U1F600, U1F680 ], [ U4E2D, U4E00 ] }}; }};"
        )
    };
    let whole =
        "xkb_types \"(unnamed)\" { include \"complete\" }; xkb_compatibility \"(unnamed)\" { include \"complete\" };";
    let bare = "xkb_types { type \"TWO_LEVEL\" { modifiers = Shift; map[Shift] = Level2; }; };";
    let desk = Desk::start(&["640x480"]);
    let mut program = shell(&desk);
    let (mut app, _) = focused(&desk);
    let mut typed = typed_by(&app);
    app.sync();
    let x11 = x11_app(&desk);
    // Only a client that says so is told of the group, which every toolkit does.
    assert!(x11.connection.xkb_use_extension(1, 0).unwrap().reply().unwrap().supported);
    for (sections, [a, b]) in [(whole, ["K1", "K2"]), (bare, ["K1", "K2"]), (whole, ["FIRST_KEY", "FIRST_KEZ"])] {
        let layout = format!(
            "xkb_keymap {{ xkb_keycodes \"(unnamed)\" {{ minimum = 8; maximum = 10; <{a}> = 9; <{b}> = 10; }}; {sections} {} }};",
            symbols(a, b)
        );
        let keyboard = keyboard(&mut program, Some(&layout));
        let mut types = || {
            for (held, group) in [(0, 0), (SHIFT, 0), (0, 1), (SHIFT, 1)] {
                keyboard.modifiers(held, 0, 0, group);
                for (key, pressed) in [(1, 1), (1, 0), (2, 1), (2, 0)] {
                    keyboard.key(0, key, pressed);
                }
            }
            keyboard.modifiers(0, 0, 0, 0);
            program.sync();
            desk.settle();
        };
        types();
        app.sync();
        assert_eq!(typed(), TEXT, "a Wayland app by {layout}");

        let window = x11.window("field", (0, 0, 200, 200), BLUE);
        open(&desk, &x11, window, "field");
        x11.events();
        types();
        assert_eq!(letters(&x11), TEXT, "an X11 app by {layout}");
        x11.connection.destroy_window(window).unwrap();
        x11.sync();
        desk.until("the other app has the keyboard", |report| !report.windows.iter().any(|(.., of)| of == "field"));
        desk.settle();
        keyboard.destroy();
        program.sync();
        // The keyboard came and went.
        typed = typed_by(&app);
        app.sync();
    }
}

/// What the keys that an app heard type by the level and the group that each came with.
fn letters(app: &X11App) -> String {
    let keys = app.events().into_iter().filter_map(|event| match event {
        Event::KeyPress(key) => Some((key.detail, u16::from(key.state))),
        _ => None,
    });
    let letter = |(code, state): (u8, u16)| {
        let map = app.connection.get_keyboard_mapping(code, 1).unwrap().reply().unwrap();
        let at = usize::from(state >> 13 & 3) * 2 + usize::from(state & 1);
        char::from_u32(xkb::keysym_to_utf32(xkb::Keysym::new(map.keysyms[at]))).unwrap()
    };
    keys.map(letter).collect()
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
        assert_eq!(commit(&desk, &mut picker, part), TYPED);
    }
    desk.settle();
    assert_eq!(read(&app), text("🚀🔥🌙"));
}
