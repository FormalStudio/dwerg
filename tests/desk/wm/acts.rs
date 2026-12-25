//! What keys and the window menu do with a window.

use dwerg_comp::control::Command;
use dwerg_protocol::client::dwerg_desktop_v1::WindowAction;
use dwerg_test::Desk;

use super::{ESCAPE, button, place, pointer};
use crate::windows::{
    BLUE, GREEN, app,
    client::{App, Window},
    ms, shell, window_at,
};

const ENTER: u32 = 28;
const CTRL: u32 = 29;
const ALT: u32 = 56;
const F7: u32 = 65;
const F8: u32 = 66;
const UP: u32 = 103;
const LEFT: u32 = 105;
const RIGHT: u32 = 106;
const DOWN: u32 = 108;

fn key(desk: &Desk, code: u32, pressed: bool) {
    desk.control(&Command::Key { code, pressed });
}

/// Presses keys together and lets go of them.
fn keys(desk: &Desk, codes: &[u32]) {
    codes.iter().for_each(|code| key(desk, *code, true));
    codes.iter().rev().for_each(|code| key(desk, *code, false));
}

/// Draws what a window was asked for.
fn answer(app: &mut App, window: &Window, color: u32) {
    app.sync();
    let told = app.last(&window.toplevel, "Configure ").unwrap();
    let number = |name: &str| {
        let from = told.find(name).unwrap() + name.len();
        told[from..].split(|c: char| !c.is_ascii_digit()).next().unwrap().parse().unwrap()
    };
    let size = (number("width: "), number("height: "));
    app.ack(&window.xdg);
    app.paint(&window.surface, size, color);
    window.surface.commit();
    app.sync();
}

#[test]
fn arrow_keys_carry_a_window_and_the_pointer_goes_along() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (100., 100.), (400, 200), BLUE);
    keys(&desk, &[ALT, F7]);
    keys(&desk, &[RIGHT]);
    keys(&desk, &[DOWN]);
    keys(&desk, &[CTRL, DOWN]);
    assert_eq!(place(&desk, 1), [110., 111., 400., 200.]);
    pointer(&desk, 400., 300.);
    assert_eq!(place(&desk, 1), [200., 200., 400., 200.], "it hangs from the pointer by its middle");
    app.sync();
    let typed = app.told(&app.keyboard).iter().filter(|event| event.starts_with("Key ")).count();
    app.forget();
    keys(&desk, &[ENTER]);
    keys(&desk, &[RIGHT]);
    app.sync();
    assert_eq!(place(&desk, 1), [200., 200., 400., 200.]);
    let after = app.told(&app.keyboard).iter().filter(|event| event.starts_with("Key ")).count();
    assert!(typed <= 4 && after == 2, "only the modifiers before, and the arrow is the app's again: {typed} {after}");

    keys(&desk, &[ALT, F7]);
    key(&desk, LEFT, true);
    desk.advance(ms(1500));
    key(&desk, LEFT, false);
    assert!(place(&desk, 1)[0] < 100., "a key that is held goes on");
    keys(&desk, &[ESCAPE]);
    assert_eq!(place(&desk, 1), [200., 200., 400., 200.]);

    keys(&desk, &[ALT, F7]);
    keys(&desk, &[UP]);
    button(&desk, true);
    button(&desk, false);
    pointer(&desk, 900., 700.);
    assert_eq!(place(&desk, 1), [200., 190., 400., 200.], "a click lets go");
}

#[test]
fn arrow_keys_choose_an_edge_and_pull_it() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (100., 100.), (400, 200), BLUE);
    keys(&desk, &[ALT, F8]);
    keys(&desk, &[RIGHT]);
    assert_eq!(place(&desk, 1), [100., 100., 400., 200.], "the first one says which edge");
    for _ in 0..3 {
        keys(&desk, &[RIGHT]);
        answer(&mut app, &window, BLUE);
    }
    assert_eq!(place(&desk, 1), [100., 100., 430., 200.]);
    keys(&desk, &[UP]);
    keys(&desk, &[UP]);
    answer(&mut app, &window, BLUE);
    assert_eq!(place(&desk, 1), [100., 90., 430., 210.]);
    keys(&desk, &[ESCAPE]);
    answer(&mut app, &window, BLUE);
    assert_eq!(place(&desk, 1), [100., 100., 400., 200.], "both ways are taken back");

    keys(&desk, &[ALT, F8]);
    pointer(&desk, 90., 200.);
    pointer(&desk, 60., 200.);
    answer(&mut app, &window, BLUE);
    keys(&desk, &[ENTER]);
    let [left, _, width, _] = place(&desk, 1);
    assert!(left < 100. && left + width == 500., "the pointer took the edge it came to: {left} {width}");
}

#[test]
fn the_shell_is_told_what_can_be_done_and_does_it() {
    let desk = Desk::start(&["1280x800", "1280x800"]);
    let (mut app, mut shell) = (app(&desk), shell(&desk));
    let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    let window = window_at(&desk, &mut app, "app", (100., 100.), (400, 200), BLUE);
    let mut other = crate::windows::app(&desk);
    let behind = window_at(&desk, &mut other, "other", (600., 100.), (100, 100), GREEN);
    let menu = |shell: &mut App, app: &mut App, window: &Window| {
        shell.sync();
        shell.forget();
        window.toplevel.show_window_menu(&app.seat, 0, 10, 20);
        app.sync();
        shell.sync();
        shell.last(&model, "WindowMenu").map(ToString::to_string)
    };
    crate::windows::click(&desk, 150., 150.);
    assert_eq!(menu(&mut shell, &mut other, &behind), None, "it is not in use");
    let told = menu(&mut shell, &mut app, &window).unwrap();
    assert!(told.contains("Maximize | Move | Resize | WorkspaceNext | OutputRight)"), "{told}");
    window.toplevel.set_min_size(400, 200);
    window.toplevel.set_max_size(400, 200);
    window.surface.commit();
    let told = menu(&mut shell, &mut app, &window).unwrap();
    assert!(told.contains("(Move | WorkspaceNext | OutputRight)"), "it has one size: {told}");

    model.act_on_window(1, WindowAction::OutputRight);
    shell.sync();
    assert!(place(&desk, 1)[0] >= 1280.);
    let told = menu(&mut shell, &mut app, &window).unwrap();
    assert!(told.contains("OutputLeft"), "it went along with the focus: {told}");
    model.act_on_window(1, WindowAction::OutputLeft);
    model.act_on_window(1, WindowAction::Move);
    shell.sync();
    keys(&desk, &[RIGHT]);
    keys(&desk, &[ENTER]);
    assert_eq!(place(&desk, 1)[0], 110.);
    model.act_on_window(1, WindowAction::Move | WindowAction::Resize);
    assert!(shell.is_dead(), "that is not one thing");
}
