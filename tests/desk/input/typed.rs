//! Keys that a program types, and an input method that has the keys before the app.

use std::{fs::File, io::Write as _, os::fd::AsFd as _};

use dwerg_protocol::hotkey::client::xx_hotkey_manager_v1::{Modifiers, XxHotkeyManagerV1 as Manager};
use dwerg_test::{Client, Role};
use wayland_client::{Proxy, protocol::wl_keyboard::KeymapFormat};
use wayland_protocols::wp::text_input::zv3::client::{
    zwp_text_input_manager_v3::ZwpTextInputManagerV3,
    zwp_text_input_v3::{ContentHint, ContentPurpose, ZwpTextInputV3},
};
use wayland_protocols_misc::{
    zwp_input_method_v2::client::{
        zwp_input_method_keyboard_grab_v2::ZwpInputMethodKeyboardGrabV2,
        zwp_input_method_manager_v2::ZwpInputMethodManagerV2, zwp_input_method_v2::ZwpInputMethodV2,
    },
    zwp_virtual_keyboard_v1::client::{
        zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1, zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1,
    },
};

use super::{
    hotkeys::{F9, NONE, SYM_F9, SYM_X, wants},
    *,
};
use crate::windows::{BLUE, GREEN, RED, app, client::App, shell, window_at};

/// One key, which types a face.
const FACES: &str = r#"xkb_keymap {
    xkb_keycodes "faces" { minimum = 8; maximum = 255; <K1> = 38; };
    xkb_types "faces" { include "complete" };
    xkb_compatibility "faces" { include "complete" };
    xkb_symbols "faces" { key <K1> { [ U1F600 ] }; };
};"#;
/// Control among the modifiers of every layout.
const HOLDS_CTRL: u32 = 1 << 2;
const ENTER: u32 = 28;

/// A keyboard of a program, with a layout of its own or with that of the desktop.
pub fn keyboard(program: &mut App, layout: Option<&str>) -> ZwpVirtualKeyboardV1 {
    let manager: ZwpVirtualKeyboardManagerV1 = program.bind();
    let keyboard = manager.create_virtual_keyboard(&program.seat, &program.handle, ());
    let mut file = File::from(rustix::fs::memfd_create("dwerg-test", rustix::fs::MemfdFlags::CLOEXEC).unwrap());
    let format = if layout.is_some() { KeymapFormat::XkbV1 } else { KeymapFormat::NoKeymap };
    let text = format!("{}\0", layout.unwrap_or_default());
    file.write_all(text.as_bytes()).unwrap();
    keyboard.keymap(format as u32, file.as_fd(), text.len() as u32);
    program.sync();
    keyboard
}

pub fn types(program: &mut App, keyboard: &ZwpVirtualKeyboardV1, key: u32) {
    keyboard.key(0, key, 1);
    keyboard.key(0, key, 0);
    program.sync();
}

/// What a keyboard was told since the last time, without what differs from run to run.
pub fn told(app: &mut App, keyboard: &impl Proxy) -> Vec<String> {
    app.sync();
    let short = |event: &str| {
        let name = event.split(' ').next().unwrap();
        let after = |name: &str| event.split(&format!(" {name}: ")).nth(1)?.split([',', ' ', '}']).next();
        let state =
            if event.contains("(Pressed)") { Some("down") } else { event.contains("(Released)").then_some("up") };
        let values = ["size", "key", "mods_depressed", "group"].into_iter().filter_map(after);
        std::iter::once(name).chain(values).chain(state).collect::<Vec<_>>().join(" ")
    };
    let told = app.told(keyboard).into_iter().map(short).collect();
    app.forget();
    told
}

/// An app with the focus, and the layout it was given at the start.
pub fn focused(desk: &Desk) -> (App, String) {
    let mut app = app(desk);
    let ears = app.keyboard.clone();
    let layout = told(&mut app, &ears).into_iter().find(|event| event.starts_with("Keymap")).unwrap();
    window_at(desk, &mut app, "app", (100., 100.), (200, 200), GREEN);
    app.forget();
    (app, layout)
}

#[test]
fn what_a_program_types_goes_to_the_app_and_is_no_key_of_the_desktop() {
    let desk = Desk::start(&["640x480"]);
    let (mut app, _) = focused(&desk);
    let (ears, mut program) = (app.keyboard.clone(), shell(&desk));
    let keyboard = keyboard(&mut program, None);
    done(&desk);
    keyboard.modifiers(HOLDS_CTRL, 0, 0, 0);
    types(&mut program, &keyboard, A);
    let heard = told(&mut app, &ears);
    assert_eq!(heard.last_chunk().unwrap(), &["Modifiers 4 0", "Key 30 down", "Key 30 up"].map(str::to_owned));

    // A real key is one without the Ctrl of the program, and the desktop's keys are nothing a program can press.
    press(&desk, &[S]);
    assert_eq!(told(&mut app, &ears), ["Modifiers 0 0", "Key 31 down", "Key 31 up"]);
    types(&mut program, &keyboard, SUPER);
    assert_eq!(done(&desk), [""; 0]);

    // What it still held when it went is let go of.
    keyboard.key(0, A, 1);
    program.sync();
    app.sync();
    app.forget();
    keyboard.destroy();
    program.sync();
    assert_eq!(told(&mut app, &ears), ["Key 30 up", "Modifiers 0 0"]);
}

#[test]
fn a_program_that_types_sets_off_no_hotkey_alone_or_together_with_the_user() {
    let desk = Desk::start(&["640x480"]);
    let (mut editor, _) = focused(&desk);
    let (mut discord, mut program) = (app(&desk), shell(&desk));
    let manager = discord.bind::<Manager>();
    let (talk, _) = wants(&mut discord, &manager, SYM_F9, NONE);
    let (cut, _) = wants(&mut discord, &manager, SYM_X, Modifiers::Ctrl);
    let mut fired = || {
        discord.sync();
        let fired = [&talk, &cut].map(|hotkey| discord.told(hotkey).len());
        discord.forget();
        fired
    };
    let keyboard = keyboard(&mut program, None);
    let ears = editor.keyboard.clone();
    types(&mut program, &keyboard, F9);
    keyboard.key(0, CTRL, 1);
    keyboard.modifiers(HOLDS_CTRL, 0, 0, 0);
    types(&mut program, &keyboard, X);
    assert_eq!(fired(), [0, 0], "all of it is the program's");
    told(&mut editor, &ears);

    press(&desk, &[X]);
    assert_eq!(fired(), [0, 0], "the program holds Ctrl and the user presses the last key");
    assert_eq!(told(&mut editor, &ears), ["Modifiers 0 0", "Key 45 down", "Key 45 up"]);
    keyboard.key(0, CTRL, 0);
    keyboard.modifiers(0, 0, 0, 0);
    program.sync();

    key(&desk, CTRL, true);
    types(&mut program, &keyboard, X);
    assert_eq!(fired(), [0, 0], "the user holds Ctrl and the program presses the last key");
    key(&desk, X, true);
    key(&desk, X, false);
    key(&desk, CTRL, false);
    press(&desk, &[F9]);
    assert_eq!(fired(), [2, 2], "the user's own keys do");
}

#[test]
fn a_layout_of_its_own_is_the_apps_until_a_real_key() {
    let desk = Desk::start(&["640x480"]);
    let (mut app, layout) = focused(&desk);
    let (ears, mut program) = (app.keyboard.clone(), shell(&desk));
    let keyboard = keyboard(&mut program, Some(FACES));
    desk.settle();
    assert_eq!(told(&mut app, &ears), [""; 0], "nothing is typed yet");
    keyboard.key(0, A, 1);
    program.sync();
    let heard = told(&mut app, &ears);
    assert!(heard[0].starts_with("Keymap") && heard[0] != layout, "{heard:?}");
    assert_eq!(heard[1..], ["Modifiers 0 0", "Key 30 down"]);

    // The same number is another key now, so the one that is down comes up first.
    press(&desk, &[A]);
    let back = ["Key 30 up", &layout, "Modifiers 0 0", "Key 30 down", "Key 30 up"];
    assert_eq!(told(&mut app, &ears), back);
    keyboard.key(0, A, 0);
    program.sync();
    assert_eq!(told(&mut app, &ears), [""; 0]);

    types(&mut program, &keyboard, A);
    app.sync();
    app.forget();
    keyboard.destroy();
    program.sync();
    assert_eq!(told(&mut app, &ears), [&layout, "Modifiers 0 0"], "it is given back when the program is done");
}

#[test]
fn an_app_that_loses_the_keyboard_reads_by_the_real_one_again() {
    let desk = Desk::start(&["640x480"]);
    let (mut app, layout) = focused(&desk);
    let (ears, mut program) = (app.keyboard.clone(), shell(&desk));
    let keyboard = keyboard(&mut program, Some(FACES));
    desk.settle();
    keyboard.key(0, A, 1);
    program.sync();
    app.sync();
    app.forget();
    let mut other = crate::windows::app(&desk);
    let hears = other.keyboard.clone();
    window_at(&desk, &mut other, "other", (320., 100.), (200, 200), RED);
    assert_eq!(told(&mut app, &ears), ["Key 30 up", &layout, "Modifiers 0 0", "Leave"]);
    other.forget();
    keyboard.key(0, A, 0);
    program.sync();
    assert_eq!(told(&mut other, &hears), [""; 0], "it did not hear of the press");
}

#[test]
fn an_input_method_has_the_keys_before_the_app_and_writes_into_its_field() {
    let desk = Desk::start(&["640x480"]);
    let (mut app, _) = focused(&desk);
    let ears = app.keyboard.clone();
    let field = field(&mut app, ContentPurpose::Normal);
    let mut program = shell(&desk);
    let (method, hears, keyboard) = method(&mut program);
    app.sync();
    assert_eq!(
        app.told(&field).last().map(|event| event.starts_with("Enter")),
        Some(true),
        "it is asked for its field"
    );
    field.enable();
    field.commit();
    app.sync();
    program.sync();
    assert!(program.last(&method, "Activate").is_some());
    program.forget();
    app.forget();

    press(&desk, &[A]);
    assert_eq!(told(&mut app, &ears), [""; 0]);
    let keys = |heard: Vec<String>| heard.into_iter().filter(|event| event.starts_with("Key ")).collect::<Vec<_>>();
    assert_eq!(keys(told(&mut program, &hears)), ["Key 30 down", "Key 30 up"]);
    // What it has no use for it hands on, and what it has made of the others it writes.
    types(&mut program, &keyboard, A);
    assert_eq!(keys(told(&mut app, &ears)), ["Key 30 down", "Key 30 up"]);
    let dones = 1;
    method.commit_string("あ".into());
    method.commit(dones);
    program.sync();
    app.sync();
    assert!(app.last(&field, "CommitString").is_some_and(|event| event.contains("あ")));
}

pub type Method = (ZwpInputMethodV2, ZwpInputMethodKeyboardGrabV2, ZwpVirtualKeyboardV1);

/// An input method that has the keys, and a keyboard of the same program.
pub fn method(program: &mut App) -> Method {
    let method = program.bind::<ZwpInputMethodManagerV2>().get_input_method(&program.seat, &program.handle, ());
    let hears = method.grab_keyboard(&program.handle, ());
    (method, hears, keyboard(program, None))
}

/// Tries all that a program can type, and says which keys of it and of the user arrived, and whether text did. Then it is
/// told what the program heard of the user's.
fn tries(
    desk: &Desk,
    program: &mut App,
    (method, hears, keyboard): &Method,
    app: &mut App,
    field: &ZwpTextInputV3,
) -> (Vec<String>, bool, Vec<String>) {
    let ears = app.keyboard.clone();
    app.sync();
    app.forget();
    program.forget();
    press(desk, &[S]);
    keyboard.modifiers(HOLDS_CTRL, 0, 0, 0);
    types(program, keyboard, ENTER);
    for serial in 0..8 {
        method.commit_string("yes".into());
        method.commit(serial);
    }
    program.sync();
    app.sync();
    let wrote = app.told(field).iter().any(|event| event.contains("yes"));
    let all = |heard: Vec<String>| heard.into_iter().filter(|event| !event.starts_with("Modifiers 0"));
    (all(told(app, &ears)).collect(), wrote, all(told(program, hears)).collect())
}

/// Uses a field with a text of this kind in what has the keyboard.
pub fn field(app: &mut App, purpose: ContentPurpose) -> ZwpTextInputV3 {
    let field = app.bind::<ZwpTextInputManagerV3>().get_text_input(&app.seat, &app.handle, ());
    app.sync();
    field.enable();
    field.set_content_type(ContentHint::None, purpose);
    field.commit();
    app.sync();
    field
}

#[test]
fn each_commit_of_a_field_is_answered_and_the_answer_leaves_what_is_being_composed() {
    let desk = Desk::start(&["640x480"]);
    let (mut app, _) = focused(&desk);
    // Chromium says where its caret is only when the serial of a `done` is the number of its commits.
    let input = field(&mut app, ContentPurpose::Normal);
    assert_eq!(app.told(&input).last().unwrap(), &"Done { serial: 1 }");
    app.forget();
    input.set_cursor_rectangle(10, 20, 1, 16);
    input.commit();
    app.sync();
    assert_eq!(app.told(&input), ["Done { serial: 2 }"]);
    app.forget();
    assert_eq!(desk.report().caret, Some([110., 120., 1., 16.]));

    desk.control(&Command::Compose { done: None, open: Some("ni".into()) });
    let composed = r#"PreeditString { text: Some("ni"), cursor_begin: 2, cursor_end: 2 }"#;
    app.sync();
    assert_eq!(app.told(&input), [composed, "Done { serial: 2 }"]);
    app.forget();
    input.commit();
    app.sync();
    assert_eq!(app.told(&input), [composed, "Done { serial: 3 }"]);

    // A password has a caret too.
    input.set_content_type(ContentHint::None, ContentPurpose::Password);
    input.commit();
    app.sync();
    assert_eq!(app.told(&input).last().unwrap(), &"Done { serial: 4 }");
}

const OF_THE_USER: [&str; 2] = ["Key 31 down", "Key 31 up"];

#[test]
fn nothing_that_a_program_types_reaches_what_the_desktop_asks_and_it_hears_nothing_of_what_the_user_does_there() {
    for role in [Role::Dialog, Role::WindowDialog, Role::Popup, Role::Panel, Role::Banner] {
        let desk = Desk::start(&["640x480"]);
        let _app = focused(&desk);
        let mut program = shell(&desk);
        let method = method(&mut program);
        let mut asks = opens(&desk, role);
        // GPUI says of all that has the keyboard that it is a field.
        let input = field(&mut asks, ContentPurpose::Normal);
        program.sync();
        assert!(program.last(&method.0, "Activate").is_none(), "{role:?}");
        let tried = tries(&desk, &mut program, &method, &mut asks, &input);
        assert_eq!(tried, (OF_THE_USER.map(str::to_owned).into(), false, vec![]), "{role:?}");
        types(&mut program, &method.2, TAB);
        types(&mut program, &method.2, ENTER);
        let ears = asks.keyboard.clone();
        assert_eq!(told(&mut asks, &ears), [""; 0], "{role:?}");
    }
}

#[test]
fn a_program_that_types_has_nothing_of_a_locked_session_and_works_on_after_it() {
    let desk = Desk::start(&["640x480"]);
    let (mut app, _) = focused(&desk);
    let text = field(&mut app, ContentPurpose::Normal);
    let mut program = shell(&desk);
    let method = method(&mut program);
    let works = |app: &mut App, program: &mut App| {
        text.enable();
        text.commit();
        app.sync();
        let (heard, wrote, spied) = tries(&desk, program, &method, app, &text);
        assert!(heard.contains(&"Key 28 down".to_owned()) && wrote, "{heard:?}");
        assert!(spied.contains(&"Key 31 down".to_owned()), "{spied:?}");
    };
    works(&mut app, &mut program);
    desk.control(&Command::Lock(true));
    let tried = tries(&desk, &mut program, &method, &mut app, &text);
    assert_eq!(tried, (vec![], false, vec![]), "before there is a picture of the lock");

    let mut screen = App::new(desk.connect_as(Client::Lock).connection.clone());
    let part = screen.part(Role::Lock, "", Some(0), (0, 0));
    screen.fill(&part, (640, 480), BLUE);
    let password = field(&mut screen, ContentPurpose::Normal);
    let tried = tries(&desk, &mut program, &method, &mut screen, &password);
    assert_eq!(tried, (OF_THE_USER.map(str::to_owned).into(), false, vec![]));

    desk.control(&Command::Lock(false));
    works(&mut app, &mut program);
}

/// The shell with a part that has the keyboard.
pub fn opens(desk: &Desk, role: Role) -> App {
    let mut shell = shell(desk);
    if role == Role::Search {
        desk.control(&Command::Overview { view: 1 });
    }
    // The dialog about a window has its number for a name.
    let name = if role == Role::WindowDialog { "1" } else { "field" };
    let output = matches!(role, Role::Search | Role::Panel | Role::Dash).then_some(0);
    let part = shell.part(role, name, output, (300, 200));
    if matches!(role, Role::Panel | Role::Dash | Role::Banner) {
        part.role.set_keyboard(1);
    }
    shell.fill(&part, (300, 200), BLUE);
    if !matches!(role, Role::Search | Role::Panel | Role::Dash) {
        part.role.open();
    }
    part.surface.commit();
    shell.sync();
    desk.advance(ms(1000));
    shell
}

#[test]
fn a_field_of_the_shells_is_closed_to_programs_when_it_asks_for_a_password() {
    use ContentPurpose::{Normal, Password};
    for (first, then) in [(Normal, Normal), (Password, Password), (Normal, Password)] {
        let desk = Desk::start(&["640x480"]);
        let mut program = shell(&desk);
        let method = method(&mut program);
        let mut search = opens(&desk, Role::Search);
        let input = field(&mut search, first);
        if first != then {
            input.set_content_type(ContentHint::None, then);
            input.commit();
            search.sync();
        }
        let open = then == Normal;
        let (heard, wrote, spied) = tries(&desk, &mut program, &method, &mut search, &input);
        assert_eq!(heard.contains(&"Key 31 down".to_owned()), !open, "{first:?}, {then:?}: {heard:?}");
        assert_eq!(heard.contains(&"Key 28 down".to_owned()), open, "{first:?}, {then:?}: {heard:?}");
        assert_eq!((wrote, !spied.is_empty()), (open, open), "{first:?}, {then:?}: {spied:?}");
    }
}

#[test]
fn a_field_for_a_password_tells_an_input_method_nothing() {
    use ContentPurpose::{Normal, Password};
    for (role, hint, purpose, tells) in [
        (Role::Search, ContentHint::None, Normal, true),
        (Role::Search, ContentHint::None, Password, false),
        (Role::Search, ContentHint::HiddenText, Normal, false),
        (Role::Search, ContentHint::SensitiveData, Normal, false),
        (Role::Dialog, ContentHint::None, Normal, false),
    ] {
        let desk = Desk::start(&["640x480"]);
        let mut program = shell(&desk);
        let (method, ..) = method(&mut program);
        let mut asks = opens(&desk, role);
        let input = asks.bind::<ZwpTextInputManagerV3>().get_text_input(&asks.seat, &asks.handle, ());
        asks.sync();
        input.enable();
        input.set_surrounding_text("secret".into(), 6, 6);
        input.set_content_type(hint, purpose);
        input.commit();
        asks.sync();
        program.sync();
        assert_eq!(program.last(&method, "SurroundingText").is_some(), tells, "{role:?}, {hint:?}, {purpose:?}");
    }
}

#[test]
fn a_field_for_a_password_in_an_app_tells_an_input_method_nothing_and_not_what_is_typed() {
    use ContentPurpose::{Normal, Password, Pin};
    for (hint, purpose, open) in [
        (ContentHint::None, Normal, true),
        (ContentHint::None, Password, false),
        (ContentHint::None, Pin, false),
        (ContentHint::HiddenText, Normal, false),
        // Not to be stored, as in a private window.
        (ContentHint::SensitiveData, Normal, true),
    ] {
        let desk = Desk::start(&["640x480"]);
        let (mut app, _) = focused(&desk);
        let ears = app.keyboard.clone();
        let mut program = shell(&desk);
        let (method, hears, _keyboard) = method(&mut program);
        app.sync();
        let input = app.bind::<ZwpTextInputManagerV3>().get_text_input(&app.seat, &app.handle, ());
        app.sync();
        app.forget();
        input.enable();
        input.set_surrounding_text("secret".into(), 6, 6);
        input.set_content_type(hint, purpose);
        input.commit();
        app.sync();
        press(&desk, &[S]);
        program.sync();
        let knows = ["Activate", "SurroundingText", "ContentType"].map(|event| program.last(&method, event).is_some());
        assert_eq!(knows, [open; 3], "{hint:?}, {purpose:?}");
        if open {
            let kind = program.last(&method, "ContentType").unwrap();
            assert_eq!(kind.contains("SensitiveData"), hint == ContentHint::SensitiveData, "{kind}");
        }
        assert_eq!(told(&mut program, &hears).contains(&"Key 31 down".to_owned()), open, "{hint:?}, {purpose:?}");
        assert_eq!(told(&mut app, &ears).contains(&"Key 31 down".to_owned()), !open, "{hint:?}, {purpose:?}");
    }
}
