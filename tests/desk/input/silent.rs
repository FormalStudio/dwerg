//! An input method that does not answer, and what it is not told.

use dwerg_test::{Client, Role};
use wayland_protocols::wp::text_input::zv3::client::zwp_text_input_v3::{ContentHint, ContentPurpose};
use wayland_protocols_misc::zwp_input_method_v2::client::zwp_input_method_manager_v2::ZwpInputMethodManagerV2;

use super::{
    typed::{field, focused, keyboard, method, told, types},
    *,
};
use crate::windows::{BLUE, RED, app, client::App, shell, window_at};

const D: u32 = 32;
const RIGHT: u32 = 106;
const CAPS: u32 = 58;

/// The keys among what a keyboard was told since the last time.
fn keys(app: &mut App, keyboard: &impl wayland_client::Proxy) -> Vec<String> {
    told(app, keyboard).into_iter().filter(|event| event.starts_with("Key ")).collect()
}

fn typed(keys: &[u32]) -> Vec<String> {
    keys.iter().flat_map(|key| [format!("Key {key} down"), format!("Key {key} up")]).collect()
}

#[test]
fn keys_that_an_input_method_does_not_read_are_the_apps_after_a_second() {
    let desk = Desk::start(&["640x480"]);
    let (mut app, _) = focused(&desk);
    let ears = app.keyboard.clone();
    let mut program = shell(&desk);
    let (_method, hears, typist) = method(&mut program);
    key(&desk, SHIFT, true);
    press(&desk, &[A]);
    key(&desk, SHIFT, false);
    press(&desk, &[S]);
    desk.advance(ms(990));
    assert_eq!(told(&mut app, &ears), [""; 0]);
    desk.advance(ms(20));
    let all = [
        "Modifiers 0 0",
        "Modifiers 1 0",
        "Key 42 down",
        "Key 30 down",
        "Key 30 up",
        "Modifiers 0 0",
        "Key 42 up",
        "Key 31 down",
        "Key 31 up",
        "Modifiers 0 0",
    ];
    assert_eq!(told(&mut app, &ears), all, "in order, and with what was held");
    press(&desk, &[D]);
    assert_eq!(told(&mut app, &ears), typed(&[D]), "it does without from now on");

    // It wakes up and works through what the app has long had.
    assert_eq!(keys(&mut program, &hears).len(), 6);
    types(&mut program, &typist, A);
    types(&mut program, &typist, S);
    assert_eq!(told(&mut app, &ears), [""; 0]);
    press(&desk, &[D]);
    assert_eq!(told(&mut app, &ears), typed(&[D]), "it is not through yet");
    desk.advance(ms(600));
    press(&desk, &[D]);
    assert_eq!(told(&mut app, &ears), [""; 0]);
    assert_eq!(keys(&mut program, &hears), typed(&[D]));
    types(&mut program, &typist, D);
    assert_eq!(keys(&mut app, &ears), typed(&[D]));

    // The user hears of it the first time only.
    press(&desk, &[A]);
    desk.advance(ms(1010));
    assert_eq!(keys(&mut app, &ears), typed(&[A]));
    assert_eq!(desk.log().matches("the input method does not answer").count(), 1);
}

#[test]
fn an_input_method_that_reads_and_says_nothing_to_five_letters_does_without_the_keyboard() {
    let desk = Desk::start(&["640x480"]);
    let (mut app, _) = focused(&desk);
    let ears = app.keyboard.clone();
    let mut program = shell(&desk);
    let (_method, hears, _typist) = method(&mut program);
    let mut given = 0;
    for _ in 0..5 {
        press(&desk, &[A]);
        given += keys(&mut program, &hears).len();
        desk.advance(ms(700));
    }
    assert_eq!((given, told(&mut app, &ears)), (10, vec![]));
    press(&desk, &[S]);
    assert_eq!(keys(&mut app, &ears), typed(&[A, A, A, A, A, S]));
    assert_eq!(keys(&mut program, &hears), [""; 0]);
}

#[test]
fn an_input_method_can_use_a_key_without_a_word() {
    let desk = Desk::start(&["640x480"]);
    let (mut app, _) = focused(&desk);
    let ears = app.keyboard.clone();
    let mut program = shell(&desk);
    let (method, hears, _typist) = method(&mut program);
    for _ in 0..12 {
        press(&desk, &[RIGHT]);
        key(&desk, SHIFT, true);
        key(&desk, SHIFT, false);
        assert_eq!(keys(&mut program, &hears), typed(&[RIGHT, SHIFT]));
        desk.advance(ms(700));
    }
    // One word every now and then is enough for letters, and it is quick typing that brings many before one.
    for _ in 0..4 {
        for _ in 0..4 {
            press(&desk, &[A]);
            press(&desk, &[S]);
            assert_eq!(keys(&mut program, &hears), typed(&[A, S]));
            desk.advance(ms(100));
        }
        desk.advance(ms(1000));
        method.set_preedit_string("ああ".into(), 0, 0);
        method.commit(0);
        program.sync();
    }
    assert_eq!(told(&mut app, &ears), [""; 0]);
}

#[test]
fn kept_keys_are_only_for_what_they_were_typed_into() {
    let desk = Desk::start(&["640x480"]);
    let (mut app, _) = focused(&desk);
    let ears = app.keyboard.clone();
    let mut program = shell(&desk);
    let (_method, _hears, typist) = method(&mut program);
    press(&desk, &[A]);
    let mut other = crate::windows::app(&desk);
    window_at(&desk, &mut other, "other", (320., 100.), (200, 200), RED);
    let hears = other.keyboard.clone();
    other.sync();
    other.forget();
    press(&desk, &[S]);
    // It is slow, and hands on what it was given for the first one.
    types(&mut program, &typist, A);
    assert_eq!(keys(&mut other, &hears), [""; 0]);
    types(&mut program, &typist, S);
    types(&mut program, &typist, A);
    assert_eq!(keys(&mut other, &hears), typed(&[S, A]));
    app.forget();

    press(&desk, &[A]);
    desk.control(&Command::Lock(true));
    desk.advance(ms(2000));
    desk.control(&Command::Lock(false));
    desk.advance(ms(2000));
    assert_eq!(keys(&mut other, &hears), [""; 0]);
    assert_eq!(keys(&mut app, &ears), [""; 0]);
}

#[test]
fn a_key_that_an_input_method_got_is_not_held_for_anybody_else() {
    let desk = Desk::start(&["640x480"]);
    let (_app, _) = focused(&desk);
    let mut program = shell(&desk);
    let (_method, hears, _typist) = method(&mut program);
    key(&desk, A, true);
    let mut other = crate::windows::app(&desk);
    window_at(&desk, &mut other, "other", (320., 100.), (200, 200), RED);
    other.sync();
    assert!(other.last(&other.keyboard, "Enter").is_some_and(|enter| enter.contains("keys: []")));
    desk.control(&Command::Lock(true));
    let mut screen = App::new(desk.connect_as(Client::Lock).connection.clone());
    let part = screen.part(Role::Lock, "", Some(0), (0, 0));
    screen.fill(&part, (640, 480), BLUE);
    assert!(screen.last(&screen.keyboard, "Enter").is_some_and(|enter| enter.contains("keys: []")));
    screen.forget();
    key(&desk, A, false);
    let ears = screen.keyboard.clone();
    assert_eq!(keys(&mut screen, &ears), [""; 0]);
    assert_eq!(keys(&mut program, &hears), typed(&[A]));
}

#[test]
fn an_app_knows_what_is_held_when_an_input_method_goes() {
    let desk = Desk::start(&["640x480"]);
    let (mut app, _) = focused(&desk);
    let ears = app.keyboard.clone();
    let mut program = shell(&desk);
    let (method, grab, _typist) = method(&mut program);
    press(&desk, &[CAPS]);
    key(&desk, SHIFT, true);
    app.sync();
    app.forget();
    grab.release();
    method.destroy();
    program.sync();
    app.sync();
    let held = app.last(&ears, "Modifiers").unwrap_or_default().to_owned();
    assert!(held.contains("mods_depressed: 1") && held.contains("mods_locked: 2"), "before any key: {held}");
    app.forget();
    key(&desk, A, true);
    key(&desk, SHIFT, false);
    assert_eq!(told(&mut app, &ears), ["Key 30 down", "Modifiers 0 0"], "it never heard of the press of Shift");
}

#[test]
fn an_app_and_an_input_method_know_what_is_held_when_a_field_changes() {
    let desk = Desk::start(&["640x480"]);
    let (mut app, _) = focused(&desk);
    let ears = app.keyboard.clone();
    let mut program = shell(&desk);
    let (_method, hears, _typist) = method(&mut program);
    app.sync();
    let input = field(&mut app, ContentPurpose::Normal);
    app.forget();
    key(&desk, SHIFT, true);
    input.set_content_type(ContentHint::None, ContentPurpose::Password);
    input.commit();
    app.sync();
    press(&desk, &[A]);
    assert_eq!(told(&mut app, &ears), ["Modifiers 1 0", "Key 30 down", "Key 30 up"]);
    input.set_content_type(ContentHint::None, ContentPurpose::Normal);
    input.commit();
    app.sync();
    told(&mut program, &hears);
    key(&desk, SHIFT, false);
    press(&desk, &[A]);
    let heard = told(&mut program, &hears);
    assert_eq!(heard, ["Key 42 up", "Modifiers 0 0", "Key 30 down", "Key 30 up"]);
}

#[test]
fn a_grab_taken_in_private_does_not_tell_what_is_held() {
    for locked in [true, false] {
        let desk = Desk::start(&["640x480"]);
        let (mut app, _) = focused(&desk);
        let mut program = shell(&desk);
        let (method, grab, _typist) = method(&mut program);
        app.sync();
        if locked {
            desk.control(&Command::Lock(true));
        } else {
            field(&mut app, ContentPurpose::Password);
        }
        key(&desk, SHIFT, true);
        grab.release();
        let grab = method.grab_keyboard(&program.handle, ());
        let heard = told(&mut program, &grab);
        assert!(heard.contains(&"Modifiers 0 0".to_owned()), "{heard:?}");
        assert!(!heard.iter().any(|event| event.starts_with("Modifiers 1")), "{heard:?}");
    }
}

#[test]
fn a_field_for_a_password_is_one_while_another_input_method_begins() {
    let desk = Desk::start(&["640x480"]);
    let (mut app, _) = focused(&desk);
    let ears = app.keyboard.clone();
    let mut program = shell(&desk);
    let (first, grab, _typist) = method(&mut program);
    app.sync();
    let input = field(&mut app, ContentPurpose::Password);
    grab.release();
    first.destroy();
    program.sync();
    let again = program.bind::<ZwpInputMethodManagerV2>().get_input_method(&program.seat, &program.handle, ());
    let grab = again.grab_keyboard(&program.handle, ());
    program.sync();
    // The app has not answered yet that it is still in the field, then it has.
    press(&desk, &[S]);
    app.sync();
    input.enable();
    input.set_content_type(ContentHint::None, ContentPurpose::Password);
    input.commit();
    app.sync();
    press(&desk, &[S]);
    assert_eq!(keys(&mut program, &grab), [""; 0]);
    assert_eq!(keys(&mut app, &ears), typed(&[S, S]));
}

#[test]
fn an_input_method_that_takes_the_place_of_another_is_told_of_the_field_in_use() {
    let desk = Desk::start(&["640x480"]);
    let (mut app, _) = focused(&desk);
    let mut program = shell(&desk);
    let (first, _grab, _typist) = method(&mut program);
    app.sync();
    let input = field(&mut app, ContentPurpose::Normal);
    first.destroy();
    let again = program.bind::<ZwpInputMethodManagerV2>().get_input_method(&program.seat, &program.handle, ());
    program.sync();
    app.forget();
    app.sync();
    // An app tells of its field again when it has left it.
    let asked = app.told(&input);
    let at = |what: &str| asked.iter().rposition(|event| event.starts_with(what));
    assert!(at("Leave").is_some() && at("Leave") < at("Enter"), "{asked:?}");
    input.enable();
    input.commit();
    app.sync();
    program.sync();
    assert!(program.last(&again, "Activate").is_some());
}

#[test]
fn an_input_method_that_was_refused_takes_nothing_from_the_first() {
    let desk = Desk::start(&["640x480"]);
    let (_app, _) = focused(&desk);
    let mut program = shell(&desk);
    let (_method, hears, _typist) = method(&mut program);
    let mut late = shell(&desk);
    let second = late.bind::<ZwpInputMethodManagerV2>().get_input_method(&late.seat, &late.handle, ());
    let refused = second.grab_keyboard(&late.handle, ());
    late.sync();
    assert!(late.last(&second, "Unavailable").is_some());
    refused.release();
    second.destroy();
    late.sync();
    press(&desk, &[A]);
    assert_eq!(keys(&mut program, &hears), typed(&[A]));
}

#[test]
fn a_program_can_type_into_a_field_for_a_password_that_is_an_apps() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let ears = app.keyboard.clone();
    window_at(&desk, &mut app, "app", (100., 100.), (200, 200), RED);
    field(&mut app, ContentPurpose::Password);
    let mut program = shell(&desk);
    let typist = keyboard(&mut program, None);
    types(&mut program, &typist, A);
    assert_eq!(keys(&mut app, &ears), typed(&[A]));
}
