//! Alt+Tab and its kin.

use dwerg_comp::control::{Command, Level};
use dwerg_protocol::client::dwerg_desktop_v1::DwergDesktopV1;
use dwerg_test::{Desk, Role};
use wayland_client::Proxy;

use super::{ESCAPE, button, pointer};
use crate::windows::{
    BLUE, GREEN, app,
    client::{App, Part, Window},
    ms, shell, window_at,
};

const TAB: u32 = 15;
const Q: u32 = 16;
const W: u32 = 17;
const ENTER: u32 = 28;
const ABOVE_TAB: u32 = 41;
const SHIFT: u32 = 42;
const ALT: u32 = 56;
const F6: u32 = 64;
const F9: u32 = 67;
const DOWN: u32 = 108;
const RIGHT: u32 = 106;
const SUPER: u32 = 125;
/// GNOME's blue.
const ACCENT: [u8; 4] = [0x35, 0x84, 0xe4, 255];

pub(super) fn key(desk: &Desk, code: u32, pressed: bool) {
    desk.control(&Command::Key { code, pressed });
}

/// Presses a key and lets go of it.
pub(super) fn tap(desk: &Desk, code: u32) {
    key(desk, code, true);
    key(desk, code, false);
}

fn tap_with_shift(desk: &Desk, code: u32) {
    key(desk, SHIFT, true);
    tap(desk, code);
    key(desk, SHIFT, false);
}

/// Presses keys one after the other while Alt is held.
fn with_alt(desk: &Desk, codes: &[u32]) {
    key(desk, ALT, true);
    codes.iter().for_each(|code| tap(desk, *code));
    key(desk, ALT, false);
}

/// The number of the window that was used last.
pub(super) fn used(desk: &Desk) -> u32 {
    desk.report().windows.last().unwrap().0
}

fn settings(desk: &Desk, toml: &str) {
    desk.control(&Command::Settings { toml: toml.into() });
}

/// Windows of these apps beside each other, numbered from 1 and each used after the one before it.
pub(super) fn windows(desk: &Desk, app: &mut App, names: &[&str]) -> Vec<Window> {
    let at = |i: usize| (20. + 150. * i as f64, 100.);
    let open = |(i, name): (usize, &&str)| window_at(desk, app, name, at(i), (100, 100), BLUE);
    names.iter().enumerate().map(open).collect()
}

/// The shell's switcher with a first picture, and the model that says what is in it.
pub(super) fn switcher(desk: &Desk) -> (App, Part, DwergDesktopV1) {
    let mut shell = shell(desk);
    let part = shell.part(Role::Switcher, "switcher", None, (200, 40));
    shell.fill(&part, (200, 40), GREEN);
    let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    shell.sync();
    shell.forget();
    (shell, part, model)
}

/// What the shell was told last: the window, all of them and the mode.
pub(super) fn told(shell: &mut App, model: &DwergDesktopV1) -> String {
    shell.sync();
    let last = shell.last(model, "Switcher ").unwrap_or_default().to_owned();
    shell.forget();
    last
}

pub(super) fn says(window: u32, windows: &[u32], mode: &str) -> String {
    let bytes: Vec<_> = windows.iter().flat_map(|id| id.to_ne_bytes()).collect();
    format!("Switcher {{ window: {window}, windows: {bytes:?}, mode: Value({mode}) }}")
}

pub(super) fn draw(shell: &mut App, part: &Part) {
    part.role.ready(shell.serial(&part.role));
    shell.fill(part, (200, 40), GREEN);
}

#[test]
fn a_tap_goes_to_the_app_used_before_and_back() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    windows(&desk, &mut app, &["a", "b", "b", "c"]);
    with_alt(&desk, &[TAB]);
    assert_eq!(used(&desk), 3, "the window of it that was used last");
    with_alt(&desk, &[TAB]);
    assert_eq!(used(&desk), 4);
    with_alt(&desk, &[TAB, TAB]);
    assert_eq!(used(&desk), 1, "the third app");
    key(&desk, ALT, true);
    tap(&desk, TAB);
    tap_with_shift(&desk, TAB);
    tap_with_shift(&desk, TAB);
    assert_eq!(used(&desk), 1, "nothing before Alt is let go");
    key(&desk, ALT, false);
    assert_eq!(used(&desk), 3, "round to the last one");
    key(&desk, SUPER, true);
    key(&desk, TAB, true);
    desk.advance(ms(499));
    key(&desk, SUPER, false);
    assert_eq!(used(&desk), 1);
    key(&desk, TAB, false);
    key(&desk, ALT, true);
    key(&desk, TAB, true);
    desk.advance(ms(510));
    key(&desk, TAB, false);
    key(&desk, ALT, false);
    assert_eq!(used(&desk), 4, "a key that is held goes on");
}

#[test]
fn an_app_hears_nothing_of_a_switch_but_that_it_lost_the_keyboard() {
    let desk = Desk::start(&["1280x800"]);
    let (mut one, mut other) = (app(&desk), app(&desk));
    windows(&desk, &mut one, &["a"]);
    windows(&desk, &mut other, &["b"]);
    let heard = |app: &mut App| {
        app.sync();
        let events = app.told(&app.keyboard).into_iter();
        let names: Vec<_> = events.map(|event| event.split(' ').next().unwrap().to_owned()).collect();
        app.forget();
        names
    };
    heard(&mut one);
    heard(&mut other);
    key(&desk, ALT, true);
    tap(&desk, TAB);
    tap(&desk, RIGHT);
    tap(&desk, F9);
    assert_eq!(heard(&mut other), ["Key", "Modifiers", "Leave"]);
    key(&desk, ALT, false);
    assert_eq!((heard(&mut one), heard(&mut other)), (vec![], vec!["Enter".into(), "Modifiers".into()]));
    with_alt(&desk, &[TAB]);
    assert_eq!(heard(&mut one), ["Enter", "Modifiers"]);
}

#[test]
fn escape_a_press_a_dialog_and_a_lost_key_leave_everything_as_it_was() {
    let desk = Desk::start(&["1280x800"]);
    let (mut shell, part, _) = switcher(&desk);
    let mut app = app(&desk);
    windows(&desk, &mut app, &["a", "b"]);
    let is_open = || desk.report().surfaces[0].open;
    let begin = || {
        key(&desk, ALT, true);
        tap(&desk, TAB);
    };
    begin();
    tap(&desk, ESCAPE);
    key(&desk, ALT, false);
    assert_eq!(used(&desk), 2);

    pointer(&desk, 60., 150.);
    begin();
    app.sync();
    app.forget();
    button(&desk, true);
    button(&desk, false);
    key(&desk, ALT, false);
    app.sync();
    assert_eq!(used(&desk), 2);
    assert_eq!(app.last(&app.pointer, "Button"), None, "the window below does not get it");

    begin();
    shell.sync();
    draw(&mut shell, &part);
    desk.advance(ms(151));
    assert!(is_open());
    button(&desk, true);
    button(&desk, false);
    assert!(!is_open());
    key(&desk, ALT, false);
    assert_eq!(used(&desk), 2);

    begin();
    let dialog = shell.part(Role::Dialog, "question", None, (100, 100));
    shell.fill(&dialog, (100, 100), GREEN);
    dialog.role.open();
    dialog.surface.commit();
    shell.sync();
    key(&desk, ALT, false);
    assert_eq!(used(&desk), 2);
    dialog.role.close();
    shell.sync();
    desk.advance(ms(200));

    begin();
    desk.control(&Command::KeyLost { code: ALT });
    assert_eq!(used(&desk), 2);
    app.sync();
    assert!(app.last(&app.keyboard, "Enter").is_some(), "it has the keyboard again");
}

#[test]
fn the_shell_shows_it_after_a_while_and_hears_of_every_step() {
    let desk = Desk::start(&["1280x800"]);
    let (mut shell, part, model) = switcher(&desk);
    let mut app = app(&desk);
    windows(&desk, &mut app, &["a", "b", "a", "c"]);
    let all = [4, 3, 1, 2];
    let is_open = || desk.report().surfaces[0].open;
    key(&desk, ALT, true);
    tap(&desk, TAB);
    shell.sync();
    draw(&mut shell, &part);
    assert_eq!(told(&mut shell, &model), says(3, &all, "Apps"));
    desk.advance(ms(149));
    assert!(!is_open());
    desk.advance(ms(2));
    assert!(is_open());
    for (code, window, mode) in [
        (ABOVE_TAB, 1, "AppWindows"),
        (RIGHT, 3, "AppWindows"),
        (TAB, 2, "Apps"),
        (RIGHT, 4, "Apps"),
        (DOWN, 4, "Apps"),
        (TAB, 3, "Apps"),
        (DOWN, 3, "AppWindows"),
    ] {
        tap(&desk, code);
        assert_eq!(told(&mut shell, &model), says(window, &all, mode));
    }
    model.select_window(1);
    assert_eq!(told(&mut shell, &model), says(1, &all, "AppWindows"));
    model.select_window(2);
    assert_eq!(told(&mut shell, &model), says(2, &all, "Apps"));
    model.select_window(77);
    assert_eq!(told(&mut shell, &model), "");
    tap(&desk, ENTER);
    assert_eq!(used(&desk), 2);
    assert!(!is_open());
    key(&desk, ALT, false);
    model.select_window(1);
    assert_eq!(told(&mut shell, &model), "", "there is no switch any more");

    key(&desk, ALT, true);
    tap(&desk, TAB);
    model.activate_window(1);
    shell.sync();
    assert_eq!(used(&desk), 1, "a click on it");
    tap(&desk, F9);
    key(&desk, ALT, false);
    assert_eq!(used(&desk), 1);

    // A tap shows nothing at all.
    shell.forget();
    with_alt(&desk, &[TAB]);
    shell.sync();
    draw(&mut shell, &part);
    desk.advance(ms(500));
    assert_eq!(shell.last(&part.role, "Opened"), None);
}

#[test]
fn the_windows_of_one_app() {
    let desk = Desk::start(&["1280x800"]);
    let (mut shell, _, model) = switcher(&desk);
    let mut app = app(&desk);
    windows(&desk, &mut app, &["b", "a", "a", "a"]);
    key(&desk, ALT, true);
    tap(&desk, ABOVE_TAB);
    assert_eq!(told(&mut shell, &model), says(3, &[4, 3, 2, 1], "AppWindows"));
    tap(&desk, ABOVE_TAB);
    key(&desk, ALT, false);
    assert_eq!(used(&desk), 2);
    key(&desk, ALT, true);
    tap_with_shift(&desk, ABOVE_TAB);
    key(&desk, ALT, false);
    assert_eq!(used(&desk), 3, "the last of them");
}

#[test]
fn windows_and_apps_are_closed_from_it_and_leave_it() {
    let desk = Desk::start(&["1280x800"]);
    let (mut shell, _, model) = switcher(&desk);
    let mut app = app(&desk);
    let all = windows(&desk, &mut app, &["a", "b", "b", "c"]);
    let closing = |app: &mut App| -> Vec<usize> {
        app.sync();
        let asked = |window: &Window| app.last(&window.toplevel, "Close").is_some();
        let asked = all.iter().enumerate().filter(|(_, window)| asked(window)).map(|(i, _)| i + 1).collect();
        app.forget();
        asked
    };
    key(&desk, ALT, true);
    tap(&desk, TAB);
    tap(&desk, W);
    assert_eq!(closing(&mut app), [3]);
    tap(&desk, Q);
    assert_eq!(closing(&mut app), [2, 3]);
    all[2].toplevel.destroy();
    app.sync();
    assert_eq!(told(&mut shell, &model), says(2, &[4, 2, 1], "Apps"), "the other one of the app");
    all[1].toplevel.destroy();
    app.sync();
    assert_eq!(told(&mut shell, &model), says(1, &[4, 1], "Apps"), "the next app");
    all[0].toplevel.destroy();
    all[3].toplevel.destroy();
    app.sync();
    assert_eq!(desk.report().windows, []);
    // The keys are the app's again.
    let last = windows(&desk, &mut app, &["d"]);
    app.forget();
    tap(&desk, W);
    app.sync();
    assert!(app.last(&app.keyboard, "Key ").is_some() && last[0].toplevel.is_alive());
    key(&desk, ALT, false);
}

#[test]
fn it_goes_to_minimized_windows_other_workspaces_and_the_dialog_in_use() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let all = windows(&desk, &mut app, &["a", "b"]);
    all[0].toplevel.set_minimized();
    app.sync();
    desk.advance(ms(500));
    let ground = desk.capture(1).at(60, 150);
    with_alt(&desk, &[TAB]);
    desk.advance(ms(500));
    assert_eq!(used(&desk), 1);
    assert!(desk.capture(1).at(60, 150) != ground);

    desk.control(&Command::Wish {
        app: "a-dialog".into(),
        place: Some((300., 300.)),
        level: Level::Normal,
        listed: true,
        focus: true,
    });
    let dialog = app.bare_window();
    dialog.toplevel.set_app_id("a-dialog".into());
    dialog.toplevel.set_parent(Some(&all[0].toplevel));
    app.paint(&dialog.surface, (50, 50), GREEN);
    dialog.surface.commit();
    app.sync();
    assert_eq!(used(&desk), 3);
    with_alt(&desk, &[TAB]);
    assert_eq!(used(&desk), 2, "the dialog is one with its window");
    with_alt(&desk, &[TAB]);
    assert_eq!(used(&desk), 3, "and has the keyboard again");

    // On an empty workspace nothing is in use, so the first one is the one used last.
    key(&desk, SUPER, true);
    tap(&desk, 109);
    key(&desk, SUPER, false);
    with_alt(&desk, &[TAB]);
    assert_eq!(used(&desk), 3);
    app.sync();
    app.forget();
    tap(&desk, F9);
    app.sync();
    assert!(app.last(&app.keyboard, "Key ").is_some(), "its workspace is the one that is shown");
}

#[test]
fn without_a_popup_the_window_is_shown_in_front_with_a_frame() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    window_at(&desk, &mut app, "a", (100., 100.), (200, 200), GREEN);
    window_at(&desk, &mut app, "b", (150., 150.), (200, 200), BLUE);
    window_at(&desk, &mut app, "a", (600., 100.), (100, 100), BLUE);
    let at = |x: u32, y: u32| {
        desk.frame();
        desk.capture(1).at(x, y)
    };
    let (green, blue) = (at(110, 110), at(200, 200));
    key(&desk, ALT, true);
    tap(&desk, F6);
    assert_eq!([at(102, 200), at(200, 200), at(298, 200), at(110, 110)], [ACCENT, green, ACCENT, green]);
    tap(&desk, F6);
    assert_eq!((at(602, 150), at(200, 200)), (ACCENT, blue), "that is its other window");
    tap(&desk, F6);
    key(&desk, ALT, false);
    assert_eq!((used(&desk), at(102, 200), at(200, 200)), (1, green, green));

    key(&desk, ALT, true);
    tap(&desk, ESCAPE);
    assert_eq!(at(602, 150), ACCENT, "the window used before");
    tap(&desk, ESCAPE);
    assert_eq!((at(152, 200), at(602, 150)), (ACCENT, blue));
    tap(&desk, ENTER);
    key(&desk, ALT, false);
    assert_eq!((used(&desk), at(152, 200)), (2, blue));
}

#[test]
fn with_nothing_to_hold_it_goes_there_after_a_while() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    settings(&desk, "keys.alt-tab = [\"F9\"]");
    windows(&desk, &mut app, &["a", "b", "c"]);
    tap(&desk, F9);
    desk.advance(ms(1400));
    tap(&desk, F9);
    desk.advance(ms(1499));
    assert_eq!(used(&desk), 3);
    desk.advance(ms(2));
    assert_eq!(used(&desk), 1);
}

#[test]
fn the_settings_say_what_it_goes_through_and_where_it_opens() {
    let desk = Desk::start(&["640x480", "640x480"]);
    let (mut shell, part, model) = switcher(&desk);
    let mut app = app(&desk);
    windows(&desk, &mut app, &["a", "b", "b"]);
    key(&desk, SUPER, true);
    tap(&desk, 109);
    key(&desk, SUPER, false);
    windows(&desk, &mut app, &["a", "c"]);
    let mut goes = |modifier: u32| {
        key(&desk, modifier, true);
        tap(&desk, TAB);
        let said = told(&mut shell, &model);
        tap(&desk, ESCAPE);
        key(&desk, modifier, false);
        said
    };
    assert_eq!(goes(ALT), says(4, &[5, 4, 1, 3, 2], "Apps"));
    settings(&desk, "switcher.alt-tab = \"windows\"");
    assert_eq!(goes(ALT), says(4, &[5, 4], "Windows"), "those of the workspace");
    assert_eq!(goes(SUPER), says(4, &[5, 4, 1, 3, 2], "Apps"));
    settings(&desk, "switcher = { super-tab = \"windows\", workspace = \"all\" }");
    assert_eq!(goes(SUPER), says(4, &[5, 4, 3, 2, 1], "Windows"));
    settings(&desk, "switcher.workspace = \"current\"");
    assert_eq!(goes(ALT), says(4, &[5, 4], "Apps"));

    let opens_on = |shell: &mut App| {
        key(&desk, ALT, true);
        tap(&desk, TAB);
        shell.sync();
        draw(shell, &part);
        desk.advance(ms(200));
        let there = desk.report().surfaces[0].output;
        tap(&desk, ESCAPE);
        key(&desk, ALT, false);
        desk.advance(ms(200));
        there
    };
    pointer(&desk, 1000., 200.);
    let primary = opens_on(&mut shell);
    settings(&desk, "switcher.display = \"pointer\"");
    let outputs = desk.report().outputs;
    assert_eq!([primary, opens_on(&mut shell)], [outputs[0].number, outputs[1].number]);
}
