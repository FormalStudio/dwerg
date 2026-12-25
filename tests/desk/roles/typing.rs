//! Typing into an app from a popup that does not take the focus.

use dwerg_comp::control::Touch;
use dwerg_protocol::client::{dwerg_input_method_v1::DwergInputMethodV1, dwerg_surface_v1::Placement};
use dwerg_test::{Desk, Role};
use wayland_protocols::wp::text_input::zv3::client::{
    zwp_text_input_manager_v3::ZwpTextInputManagerV3,
    zwp_text_input_v3::{ContentHint, ContentPurpose, ZwpTextInputV3},
};

use super::{button, key, ms, point, toggle};
use crate::windows::{
    app,
    client::{App, Part, Popup, Window},
    rgba, shell,
};

const BLUE: u32 = 0xff35_84e4;
const GREEN: u32 = 0xff2e_c27e;
const RED: u32 = 0xffe0_1b24;
/// From `linux/input-event-codes.h`.
const A: u32 = 30;
const SHIFT: u32 = 42;

/// An app that fills the output, with a caret in it.
fn editor(desk: &Desk) -> (App, ZwpTextInputV3, Window) {
    let mut app = app(desk);
    let manager: ZwpTextInputManagerV3 = app.bind();
    let input = manager.get_text_input(&app.seat, &app.handle, ());
    let window = app.window((640, 480), GREEN);
    app.sync();
    assert!(app.last(&input, "Enter").is_some(), "it can say where its caret is before anything asks");
    has_a_caret(&mut app, &input, (100, 200));
    app.forget();
    (app, input, window)
}

/// A field of the focused surface is in use, with a caret 20 high.
fn has_a_caret(app: &mut App, input: &ZwpTextInputV3, (x, y): (i32, i32)) {
    input.enable();
    input.set_content_type(ContentHint::None, ContentPurpose::Url);
    input.set_cursor_rectangle(x, y, 2, 20);
    input.commit();
    app.sync();
}

/// What the app was told to type and to delete.
fn typed(app: &mut App, input: &ZwpTextInputV3) -> Vec<String> {
    app.sync();
    let told = app.told(input).into_iter();
    told.filter(|event| event.starts_with("Commit") || event.starts_with("Delete")).map(str::to_owned).collect()
}

/// What became of each text.
fn answers(shell: &mut App, method: &DwergInputMethodV1) -> Vec<String> {
    shell.sync();
    let told = shell.told(method).into_iter();
    told.filter_map(|event| event.strip_prefix("Committed { way: Value(")?.strip_suffix(") }"))
        .map(str::to_owned)
        .collect()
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
    let (mut app, input, _window) = editor(&desk);
    let (mut shell, picker, method) = picker(&desk);
    toggle(&desk, "emoji-picker");
    desk.advance(ms(200));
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
    let plain: Vec<_> = shell.told(&method).iter().filter(|event| event.contains("text: \"a\"")).copied().collect();
    assert_eq!(plain.len(), 1);
    assert!(plain[0].contains("keysym: 97") && plain[0].contains("state: Value(Pressed)"), "{plain:?}");
    assert!(shell.told(&method).iter().any(|event| event.contains("text: \"A\"")));

    method.commit("héllo".into());
    method.commit("😀".into());
    method.take_back();
    method.take_back();
    method.take_back();
    shell.sync();
    assert_eq!(
        typed(&mut app, &input),
        [
            "CommitString { text: Some(\"héllo\") }",
            "CommitString { text: Some(\"😀\") }",
            "DeleteSurroundingText { before_length: 4, after_length: 0 }",
            "DeleteSurroundingText { before_length: 6, after_length: 0 }",
        ]
    );
    assert_eq!(app.told(&app.keyboard), [""; 0], "it heard no key and kept the focus");
    assert_eq!(answers(&mut shell, &method), ["Typed"; 2]);

    picker.role.close();
    shell.sync();
    press(&desk, A);
    app.sync();
    assert_eq!(app.told(&app.keyboard).iter().filter(|event| event.starts_with("Key {")).count(), 2);
}

#[test]
fn a_held_key_repeats_for_the_picker_until_it_is_let_go() {
    let desk = Desk::start(&["640x480"]);
    let _editor = editor(&desk);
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
    let (mut app, _input, _window) = editor(&desk);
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
    desk.frame();
    assert_eq!(desk.capture(1).at(320, 240), rgba(BLUE));
    assert_eq!(answers(&mut shell, &method), ["NotDelivered"], "it is not on the clipboard either");
    assert_eq!(shell.last(&method, "Field"), Some("Field { active: 0, purpose: Value(Normal) }"));
}

#[test]
fn text_reaches_only_the_window_the_picker_was_opened_for_and_only_while_it_is_open() {
    let desk = Desk::start(&["640x480"]);
    let (mut app, input, _window) = editor(&desk);
    let (mut shell, picker, method) = picker(&desk);
    method.commit("before".into());
    shell.sync();
    toggle(&desk, "emoji-picker");
    method.commit("in time".into());
    assert_eq!(answers(&mut shell, &method), ["NotDelivered", "Typed"]);
    app.window((640, 480), RED);
    has_a_caret(&mut app, &input, (10, 10));
    method.commit("for the first window".into());
    method.take_back();
    assert_eq!(answers(&mut shell, &method), ["NotDelivered", "Typed", "NotDelivered"]);
    picker.role.close();
    method.commit("too late".into());
    assert_eq!(answers(&mut shell, &method)[3..], ["NotDelivered"]);
    assert_eq!(typed(&mut app, &input), ["CommitString { text: Some(\"in time\") }"]);
}

#[test]
fn text_can_be_taken_back_after_a_press_on_the_picker_and_not_once_the_app_heard_something() {
    let desk = Desk::start(&["640x480"]);
    let (mut app, input, _window) = editor(&desk);
    let (mut shell, picker, method) = picker(&desk);
    toggle(&desk, "emoji-picker");
    desk.frame();
    let tooltip = shell.bare_popup(None, &shell.below((60, 40), (100, 0, 20, 20)));
    picker.role.get_popup(&tooltip.popup);
    shell.show_popup(&tooltip, (60, 40), RED);
    let deleted = |app: &mut App, shell: &mut App| {
        app.forget();
        method.take_back();
        shell.sync();
        typed(app, &input).iter().filter(|event| event.starts_with("Delete")).count()
    };
    let click = |x, y| {
        point(&desk, x, y);
        button(&desk, true);
        button(&desk, false);
    };
    let write = |shell: &mut App| {
        method.commit("x".into());
        shell.sync();
    };
    write(&mut shell);
    click(120., 300.);
    assert_eq!(deleted(&mut app, &mut shell), 1, "after a press on the picker");
    write(&mut shell);
    click(200., 260.);
    assert_eq!(deleted(&mut app, &mut shell), 1, "after one on what hangs from it");

    write(&mut shell);
    method.give_back();
    shell.sync();
    press(&desk, A);
    assert_eq!(deleted(&mut app, &mut shell), 0, "the app typed something behind it");
    write(&mut shell);
    has_a_caret(&mut app, &input, (100, 300));
    assert_eq!(deleted(&mut app, &mut shell), 0, "another field");
}

#[test]
fn a_picker_over_a_menu_of_the_app_has_the_keys_and_the_menu_stays() {
    let desk = Desk::start(&["640x480"]);
    let (mut app, input, window) = editor(&desk);
    let menu = app.bare_popup(Some(&window.xdg), &app.below((100, 60), (10, 10, 20, 20)));
    menu.popup.grab(&app.seat, 0);
    app.show_popup(&menu, (100, 60), RED);
    has_a_caret(&mut app, &input, (10, 10));
    let (mut shell, _picker, method) = picker(&desk);
    app.forget();
    toggle(&desk, "emoji-picker");
    press(&desk, A);
    shell.sync();
    app.sync();
    assert!(shell.told(&method).iter().any(|event| event.contains("text: \"a\"")));
    assert_eq!(app.told(&app.keyboard), [""; 0]);
    // The caret is at 20, 40, and the picker 8 under its line.
    point(&desk, 150., 130.);
    button(&desk, true);
    button(&desk, false);
    method.commit("x".into());
    shell.sync();
    assert!(shell.last(&shell.pointer, "Button").is_some(), "it has its presses as well");
    assert_eq!(typed(&mut app, &input).len(), 1);
    assert_eq!(app.told(&menu.popup), [""; 0], "the menu is still there");
}

/// Opens the picker's menu, which is 60 by 40, 10 to the right in the picker and 30 down.
fn skin_tones(shell: &mut App, picker: &Part) -> Popup {
    let menu = shell.bare_popup(None, &shell.below((60, 40), (10, 10, 20, 20)));
    picker.role.get_popup(&menu.popup);
    menu.popup.grab(&shell.seat, 0);
    shell.show_popup(&menu, (60, 40), RED);
    menu
}

fn close(shell: &mut App, menu: Popup) {
    menu.popup.destroy();
    menu.xdg.destroy();
    menu.surface.destroy();
    shell.sync();
}

/// An app with a field in a popover of its own, as a file manager renames in.
fn renaming(desk: &Desk) -> (App, ZwpTextInputV3, Popup) {
    let (mut app, input, window) = editor(desk);
    let popover = app.bare_popup(Some(&window.xdg), &app.below((100, 60), (10, 10, 20, 20)));
    popover.popup.grab(&app.seat, 0);
    app.show_popup(&popover, (100, 60), RED);
    has_a_caret(&mut app, &input, (10, 10));
    app.forget();
    (app, input, popover)
}

/// What the keyboard told a client of its focus and of keys.
fn heard(app: &App) -> Vec<&str> {
    let of = |event: &&str| ["Enter", "Leave", "Key "].iter().any(|kind| event.starts_with(kind));
    app.told(&app.keyboard).into_iter().filter(of).collect()
}

#[test]
fn a_menu_of_the_picker_has_the_keys_through_it_and_leaves_the_app_everything() {
    let desk = Desk::start(&["640x480"]);
    let (mut app, input, popover) = renaming(&desk);
    let (mut shell, picker, method) = picker(&desk);
    toggle(&desk, "emoji-picker");
    method.commit("one".into());
    let menu = skin_tones(&mut shell, &picker);
    press(&desk, A);
    method.commit("three".into());
    shell.sync();
    assert!(shell.last(&menu.popup, "PopupDone").is_none());
    assert!(shell.told(&method).iter().any(|event| event.contains("text: \"a\"")));
    assert_eq!(heard(&shell), [""; 0]);
    assert_eq!(answers(&mut shell, &method), ["Typed"; 2]);

    close(&mut shell, menu);
    method.take_back();
    method.take_back();
    shell.sync();
    assert_eq!(
        typed(&mut app, &input),
        [
            "CommitString { text: Some(\"one\") }",
            "CommitString { text: Some(\"three\") }",
            "DeleteSurroundingText { before_length: 5, after_length: 0 }",
            "DeleteSurroundingText { before_length: 3, after_length: 0 }",
        ]
    );
    assert_eq!(heard(&app), [""; 0], "it kept the focus");
    assert_eq!(app.told(&popover.popup), [""; 0], "and what it had open");
}

#[test]
fn a_menu_of_a_picker_that_gave_the_keys_back_has_them_until_it_closes() {
    let desk = Desk::start(&["640x480"]);
    let (mut app, _input, popover) = renaming(&desk);
    let (mut shell, picker, method) = picker(&desk);
    toggle(&desk, "emoji-picker");
    method.give_back();
    shell.sync();
    let click = || {
        point(&desk, 150., 130.);
        button(&desk, true);
        button(&desk, false);
    };
    let keys = |app: &mut App| {
        app.sync();
        let keys = app.told(&app.keyboard).into_iter().filter(|event| event.starts_with("Key {")).count();
        app.forget();
        keys
    };
    click();
    let menu = skin_tones(&mut shell, &picker);
    shell.forget();
    press(&desk, A);
    key(&desk, SHIFT, true);
    shell.sync();
    assert!(shell.last(&menu.popup, "PopupDone").is_none());
    assert_eq!(shell.told(&method).len(), 3, "{:?}", shell.told(&method));
    assert_eq!(keys(&mut app), 0);

    close(&mut shell, menu);
    app.sync();
    assert!(app.last(&app.keyboard, "Modifiers").unwrap().contains("mods_depressed: 1"), "it is still held");
    app.forget();
    key(&desk, SHIFT, false);
    assert_eq!(keys(&mut app), 0, "it never heard the press");
    shell.forget();
    press(&desk, A);
    shell.sync();
    assert_eq!(shell.told(&method), [""; 0]);
    assert_eq!(keys(&mut app), 2);

    click();
    skin_tones(&mut shell, &picker);
    key(&desk, A, true);
    drop(shell);
    app.sync();
    desk.advance(ms(1000));
    key(&desk, A, false);
    app.sync();
    assert_eq!(heard(&app), [""; 0], "neither the key nor that the menu had it");
    press(&desk, A);
    assert_eq!(keys(&mut app), 2);
    assert_eq!(app.told(&popover.popup), [""; 0]);
}

#[test]
fn a_press_beside_the_pickers_menu_closes_it_and_one_beside_the_picker_closes_both() {
    let desk = Desk::start(&["640x480"]);
    let (mut app, _input, popover) = renaming(&desk);
    let (mut shell, picker, _method) = picker(&desk);
    let is_open = || desk.report().surfaces[0].open;
    let done = |shell: &mut App, menu: &Popup| {
        shell.sync();
        shell.last(&menu.popup, "PopupDone").is_some()
    };
    // The caret is at 20, 40, so the picker is from 8, 68 to 208, 168 and its menu from 18, 98 to 78, 138.
    let on_menu = |shell: &mut App| {
        let menu = skin_tones(shell, &picker);
        desk.advance(ms(1000));
        point(&desk, 40., 120.);
        button(&desk, true);
        button(&desk, false);
        shell.sync();
        assert!(shell.last(&shell.pointer, "Button").is_some(), "the menu has its own");
        assert!(!done(shell, &menu));
        shell.forget();
        menu
    };
    toggle(&desk, "emoji-picker");
    let menu = on_menu(&mut shell);
    app.forget();
    point(&desk, 40., 50.);
    app.sync();
    assert!(app.last(&app.pointer, "Enter").is_none(), "the app is out of reach");
    point(&desk, 150., 130.);
    button(&desk, true);
    button(&desk, false);
    assert!(done(&mut shell, &menu) && is_open());
    assert!(shell.last(&shell.pointer, "Button").is_none(), "the press is over with that");
    close(&mut shell, menu);

    let menu = on_menu(&mut shell);
    point(&desk, 500., 400.);
    button(&desk, true);
    button(&desk, false);
    assert!(done(&mut shell, &menu) && !is_open());
    close(&mut shell, menu);

    toggle(&desk, "emoji-picker");
    let menu = on_menu(&mut shell);
    desk.touch(Touch::Down { finger: 0, x: 500., y: 400. });
    desk.touch(Touch::Up { finger: 0 });
    assert!(done(&mut shell, &menu) && !is_open());
    app.sync();
    assert_eq!([app.last(&app.pointer, "Button"), app.last(&app.touch, "Down")], [None; 2]);
    assert_eq!(app.told(&popover.popup), [""; 0], "what the app has open stays");
    assert_eq!(heard(&app), [""; 0]);
}

#[test]
fn a_picker_opens_at_the_caret_when_the_pointer_is_on_another_output() {
    let desk = Desk::start(&["640x480", "640x480"]);
    let _editor = editor(&desk);
    let (mut shell, _picker, _method) = picker(&desk);
    let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    point(&desk, 900., 300.);
    // As a button of the shell does. After a key it is the window's output for every popup.
    model.toggle_surface("emoji-picker".into());
    shell.sync();
    let picker = desk.report().surfaces[0].clone();
    assert_eq!((picker.open, picker.output, picker.rect), (true, 1, Some([80., 228., 200., 100.])));
}
