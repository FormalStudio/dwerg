//! Apps that do not answer any more.

use dwerg_protocol::client::dwerg_desktop_v1::DwergDesktopV1;
use dwerg_test::{Desk, Role};
use wayland_client::Proxy;

use super::{button, pointer};
use crate::windows::{BLUE, GREEN, app, client::App, ms, shell, window_at};

/// Whether the shell was told last that the first window hangs.
fn hangs(shell: &mut App, model: &DwergDesktopV1) -> Option<bool> {
    shell.sync();
    let last = shell.last(model, "Window { window: 1,").map(|event| event.contains("Hanging"));
    shell.forget();
    last
}

fn press(desk: &Desk) {
    button(desk, true);
    button(desk, false);
}

#[test]
fn an_app_that_is_used_and_does_not_answer_hangs_until_it_does() {
    let desk = Desk::start(&["1280x800"]);
    let mut shell = shell(&desk);
    let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    let mut app = app(&desk);
    window_at(&desk, &mut app, "a", (100., 100.), (200, 200), BLUE);
    pointer(&desk, 150., 150.);
    app.sync();
    hangs(&mut shell, &model);
    desk.advance(ms(10_000));
    assert_eq!(hangs(&mut shell, &model), None, "nobody has used it");

    press(&desk);
    app.sync();
    desk.advance(ms(10_000));
    assert_eq!(hangs(&mut shell, &model), None, "it has answered");

    press(&desk);
    desk.advance(ms(4999));
    assert_eq!(hangs(&mut shell, &model), None);
    desk.advance(ms(2));
    assert_eq!(hangs(&mut shell, &model), Some(true));
    model.wait_for_window(1);
    assert_eq!(hangs(&mut shell, &model), Some(false));
    desk.advance(ms(5001));
    assert_eq!(hangs(&mut shell, &model), Some(true), "it was given as long again");
    app.sync();
    assert_eq!(hangs(&mut shell, &model), Some(false), "it goes on");

    // An app that is asked to close and does nothing is one more.
    desk.advance(ms(1001));
    model.close_window(1);
    shell.sync();
    desk.advance(ms(5001));
    assert_eq!(hangs(&mut shell, &model), Some(true));
}

#[test]
fn its_dialog_belongs_to_the_window() {
    let desk = Desk::start(&["1280x800"]);
    let mut shell = shell(&desk);
    let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    let (mut app, mut other) = (app(&desk), app(&desk));
    window_at(&desk, &mut app, "a", (100., 100.), (300, 300), BLUE);
    pointer(&desk, 150., 150.);
    press(&desk);
    window_at(&desk, &mut other, "b", (600., 100.), (300, 300), BLUE);
    let dialog = shell.part(Role::WindowDialog, "1", None, (100, 50));
    shell.fill(&dialog, (100, 50), GREEN);
    dialog.role.open();
    dialog.surface.commit();
    shell.sync();
    desk.advance(ms(200));
    let picture = desk.capture(1);
    let [r, g, b, _] = picture.at(610, 110);
    let dark = picture.at(110, 110);
    let near = |a: u8, b: u8| (f64::from(a) * 0.7 - f64::from(b)).abs() <= 2.;
    assert!(near(r, dark[0]) && near(g, dark[1]) && near(b, dark[2]), "{dark:?}");
    assert_eq!(picture.at(250, 250), [0x2e, 0xc2, 0x7e, 255], "in the middle of the window");
    let rect = desk.report().surfaces[0].rect;
    assert_eq!(rect, Some([200., 225., 100., 50.]));

    // While the other window is used, the dialog has no keyboard. A press on it brings its window in front.
    pointer(&desk, 700., 200.);
    press(&desk);
    other.sync();
    shell.sync();
    assert!(shell.last(&shell.keyboard, "Leave").is_some());
    shell.forget();
    pointer(&desk, 250., 250.);
    press(&desk);
    shell.sync();
    assert!(shell.last(&shell.pointer, "Button").is_some());
    assert!(shell.last(&shell.keyboard, "Enter").is_some());
    assert_eq!(desk.report().windows.last().unwrap().0, 1);

    // It hangs since the first press, so it can be ended, and the other one can not.
    desk.advance(ms(5001));
    model.end_window(2);
    shell.sync();
    desk.advance(ms(500));
    assert_eq!(desk.report().windows.len(), 2);
    assert!(dialog.surface.is_alive());
}
