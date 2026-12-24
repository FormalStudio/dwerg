//! Typing into an app from a popup that does not take the focus.

use dwerg_protocol::client::{dwerg_input_method_v1::DwergInputMethodV1, dwerg_surface_v1::Placement};
use dwerg_test::{Desk, Role};
use wayland_protocols::wp::text_input::zv3::client::{
    zwp_text_input_manager_v3::ZwpTextInputManagerV3,
    zwp_text_input_v3::{ContentHint, ContentPurpose, ZwpTextInputV3},
};

use super::{key, ms, toggle};
use crate::windows::{
    app,
    client::{App, Part},
    rgba, shell,
};

const BLUE: u32 = 0xff35_84e4;
const GREEN: u32 = 0xff2e_c27e;
/// From `linux/input-event-codes.h`.
const A: u32 = 30;
const SHIFT: u32 = 42;

/// An app that fills the output, with a caret in it.
fn editor(desk: &Desk) -> (App, ZwpTextInputV3) {
    let mut app = app(desk);
    let manager: ZwpTextInputManagerV3 = app.bind();
    let input = manager.get_text_input(&app.seat, &app.handle, ());
    app.window((640, 480), GREEN);
    app.sync();
    assert!(app.last(&input, "Enter").is_some(), "it can say where its caret is before anything asks");
    input.enable();
    input.set_content_type(ContentHint::None, ContentPurpose::Url);
    input.set_cursor_rectangle(100, 200, 2, 20);
    input.commit();
    app.sync();
    app.forget();
    (app, input)
}

fn picker(desk: &Desk) -> (App, Part, DwergInputMethodV1) {
    let mut shell = shell(desk);
    let picker = shell.part(Role::Popup, "emoji-picker", None, (200, 100));
    picker.role.set_placement(Placement::Caret);
    let method = picker.role.get_input_method(&shell.handle, ());
    shell.fill(&picker, (200, 100), BLUE);
    (shell, picker, method)
}

fn press(desk: &Desk, code: u32) {
    key(desk, code, true);
    key(desk, code, false);
}

#[test]
fn a_picker_opens_at_the_caret_and_types_while_the_app_keeps_the_focus() {
    let desk = Desk::start(&["640x480"]);
    let (mut app, input) = editor(&desk);
    let (mut shell, picker, method) = picker(&desk);
    toggle(&desk, "emoji-picker");
    desk.frame();
    // Its left edge is 20 left of the caret, and it is 8 under the line. Its shadow reaches 6 to the side and 4 up.
    let at = |x, y| desk.capture(1).at(x, y);
    assert_eq!([at(180, 220 + 8 + 50), at(180, 223), at(73, 270)], [rgba(BLUE), rgba(GREEN), rgba(GREEN)]);
    shell.sync();
    assert_eq!(shell.told(&method), ["Field { active: 1, purpose: Value(Url) }"]);

    press(&desk, A);
    key(&desk, SHIFT, true);
    press(&desk, A);
    key(&desk, SHIFT, false);
    shell.sync();
    let typed: Vec<_> = shell.told(&method).iter().filter(|event| event.contains("text: \"a\"")).copied().collect();
    assert_eq!(typed.len(), 1);
    assert!(typed[0].contains("keysym: 97") && typed[0].contains("state: Value(Pressed)"), "{typed:?}");
    assert!(shell.told(&method).iter().any(|event| event.contains("text: \"A\"")));

    method.commit("héllo".into());
    method.commit("😀".into());
    method.take_back();
    method.take_back();
    method.take_back();
    shell.sync();
    app.sync();
    let told = app.told(&input);
    assert_eq!(
        told.iter().filter(|event| !event.starts_with("Done")).copied().collect::<Vec<_>>(),
        [
            "CommitString { text: Some(\"héllo\") }",
            "CommitString { text: Some(\"😀\") }",
            "DeleteSurroundingText { before_length: 4, after_length: 0 }",
            "DeleteSurroundingText { before_length: 6, after_length: 0 }",
        ]
    );
    assert_eq!(app.told(&app.keyboard), [""; 0], "it heard no key and kept the focus");
    let committed = shell.told(&method).into_iter().filter(|event| event.starts_with("Committed"));
    assert_eq!(committed.collect::<Vec<_>>(), ["Committed { way: Value(Typed) }"; 2]);

    picker.role.close();
    shell.sync();
    press(&desk, A);
    app.sync();
    assert_eq!(app.told(&app.keyboard).iter().filter(|event| event.starts_with("Key {")).count(), 2);
}

#[test]
fn a_held_key_repeats_for_the_picker_until_it_is_let_go() {
    let desk = Desk::start(&["640x480"]);
    let (_app, _input) = editor(&desk);
    let (mut shell, _picker, method) = picker(&desk);
    toggle(&desk, "emoji-picker");
    key(&desk, A, true);
    desk.advance(ms(700));
    key(&desk, A, false);
    desk.advance(ms(700));
    shell.sync();
    let repeated = shell.told(&method).into_iter().filter(|event| event.contains("Repeated")).count();
    assert_eq!(repeated, 7, "after 500 ms, thirty times a second");
}

#[test]
fn a_key_is_let_go_where_it_was_pressed() {
    let desk = Desk::start(&["640x480"]);
    let (mut app, _input) = editor(&desk);
    let (mut shell, picker, method) = picker(&desk);
    key(&desk, SHIFT, true);
    toggle(&desk, "emoji-picker");
    key(&desk, SHIFT, false);
    app.sync();
    assert!(app.last(&app.keyboard, "Key {").unwrap().contains("Released"));
    app.forget();
    key(&desk, A, true);
    picker.role.close();
    shell.sync();
    key(&desk, A, false);
    app.sync();
    assert!(app.last(&app.keyboard, "Key {").is_none(), "it never heard the press");

    app.forget();
    toggle(&desk, "emoji-picker");
    method.give_back();
    shell.sync();
    press(&desk, A);
    app.sync();
    assert!(app.last(&app.keyboard, "Key {").is_some());
    app.forget();
    method.borrow();
    shell.sync();
    press(&desk, A);
    method.destroy();
    shell.sync();
    app.sync();
    assert!(app.last(&app.keyboard, "Key {").is_none());
    assert!(app.last(&app.keyboard, "Leave").is_some(), "without its input method the popup takes the focus");
}

#[test]
fn a_picker_without_a_text_field_opens_in_the_window_and_says_what_became_of_the_text() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    app.window((400, 300), GREEN);
    let (mut shell, _picker, method) = picker(&desk);
    toggle(&desk, "emoji-picker");
    method.commit("x".into());
    shell.sync();
    desk.frame();
    assert_eq!(desk.capture(1).at(320, 240), rgba(BLUE));
    assert_eq!(
        shell.told(&method),
        ["Field { active: 0, purpose: Value(Normal) }", "Committed { way: Value(Copied) }"]
    );
}
