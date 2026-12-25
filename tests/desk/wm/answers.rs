//! Apps that do not answer any more.

use dwerg_comp::control::Command;
use dwerg_protocol::client::dwerg_desktop_v1::{DwergDesktopV1, WindowAction};
use dwerg_test::{Desk, Role};
use wayland_client::Proxy;

use super::{button, drag, grab, place, pointer};
use crate::windows::{
    BLUE, GREEN, app,
    client::{App, Part},
    ms, shell, window_at,
};

/// Whether the shell was told last that the first window hangs.
fn hangs(shell: &mut App, model: &DwergDesktopV1) -> Option<bool> {
    let [last] = all_hang(shell, model, [1]);
    last
}

/// The same for several.
fn all_hang<const N: usize>(shell: &mut App, model: &DwergDesktopV1, numbers: [u32; N]) -> [Option<bool>; N] {
    shell.sync();
    let last = numbers.map(|number| {
        shell.last(model, &format!("Window {{ window: {number},")).map(|event| event.contains("Hanging"))
    });
    shell.forget();
    last
}

fn scene(desk: &Desk) -> (App, DwergDesktopV1, App) {
    let mut shell = shell(desk);
    let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    shell.sync();
    shell.forget();
    (shell, model, app(desk))
}

/// The shell's dialog of the first window, open and with a picture.
fn dialog(shell: &mut App) -> Part {
    let dialog = shell.part(Role::WindowDialog, "1", None, (100, 50));
    shell.fill(&dialog, (100, 50), GREEN);
    dialog.role.open();
    dialog.surface.commit();
    shell.sync();
    dialog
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
    let dialog = dialog(&mut shell);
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

#[test]
fn all_windows_of_it_that_were_used_hang() {
    let desk = Desk::start(&["1280x800"]);
    let (mut shell, model, mut app) = scene(&desk);
    for i in 0..3 {
        window_at(&desk, &mut app, "a", (20. + 150. * f64::from(i), 100.), (100, 100), BLUE);
    }
    let use_it = |i: i32| {
        pointer(&desk, 70. + 150. * f64::from(i), 150.);
        press(&desk);
    };
    let mut told = || all_hang(&mut shell, &model, [1, 2, 3]).map(|last| last == Some(true));
    use_it(0);
    desk.advance(ms(2000));
    use_it(1);
    desk.advance(ms(3001));
    assert_eq!(told(), [true, true, false], "five seconds after the first question");
    use_it(2);
    assert_eq!(told(), [false, false, true], "nobody has to wait for what is known");
    model.wait_for_window(2);
    assert_eq!(told(), [false; 3]);
    desk.advance(ms(5001));
    assert_eq!(told(), [true; 3]);
    app.sync();
    assert_eq!(told(), [false; 3]);
}

#[test]
fn what_is_done_right_after_an_answer_is_asked_about_too() {
    let desk = Desk::start(&["1280x800"]);
    let (mut shell, model, mut app) = scene(&desk);
    window_at(&desk, &mut app, "a", (100., 100.), (200, 200), BLUE);
    pointer(&desk, 150., 150.);
    let answered = |app: &mut App| {
        press(&desk);
        app.sync();
        desk.advance(ms(500));
    };
    // A press waits until the app was left alone for a second.
    answered(&mut app);
    press(&desk);
    hangs(&mut shell, &model);
    desk.advance(ms(5499));
    assert_eq!(hangs(&mut shell, &model), None);
    desk.advance(ms(2));
    assert_eq!(hangs(&mut shell, &model), Some(true));
    app.sync();
    desk.advance(ms(1001));

    // Closing does not wait.
    answered(&mut app);
    model.close_window(1);
    hangs(&mut shell, &model);
    desk.advance(ms(4999));
    assert_eq!(hangs(&mut shell, &model), None);
    desk.advance(ms(2));
    assert_eq!(hangs(&mut shell, &model), Some(true));
    app.sync();
    desk.advance(ms(1001));

    // Nor is an app asked that was not used.
    answered(&mut app);
    hangs(&mut shell, &model);
    desk.advance(ms(10_000));
    assert_eq!(hangs(&mut shell, &model), None);
}

#[test]
fn a_window_that_is_gone_is_not_counted_and_typing_is_a_use() {
    let desk = Desk::start(&["1280x800"]);
    let (mut shell, model, mut app) = scene(&desk);
    let first = window_at(&desk, &mut app, "a", (100., 100.), (200, 200), BLUE);
    window_at(&desk, &mut app, "a", (400., 100.), (200, 200), BLUE);
    pointer(&desk, 150., 150.);
    press(&desk);
    desk.advance(ms(1000));
    // An app that hears nothing can still have asked for this.
    first.toplevel.destroy();
    app.flush();
    desk.until("the window is gone", |report| report.windows.len() == 1);
    desk.advance(ms(1000));
    for pressed in [true, false] {
        desk.control(&Command::Key { code: 67, pressed });
    }
    all_hang(&mut shell, &model, [2]);
    desk.advance(ms(4999));
    assert_eq!(all_hang(&mut shell, &model, [2]), [None], "five seconds from its own first use");
    desk.advance(ms(2));
    assert_eq!(all_hang(&mut shell, &model, [2]), [Some(true)]);
}

#[test]
fn its_dialog_goes_where_the_window_goes_and_is_no_target_in_the_overview() {
    let desk = Desk::start(&["1280x800", "1280x800"]);
    let (mut shell, model, mut app) = scene(&desk);
    let window = window_at(&desk, &mut app, "a", (100., 100.), (300, 300), BLUE);
    dialog(&mut shell);
    desk.advance(ms(200));
    let is_in_the_middle = || {
        let [x, y, width, height] = place(&desk, 1);
        let surface = &desk.report().surfaces[0];
        let [left, top, ..] = surface.rect.unwrap();
        // Of a display of 1280 pixels.
        assert_eq!((left, top), (x % 1280. + width / 2. - 50., y + height / 2. - 25.));
        surface.output
    };
    is_in_the_middle();
    grab(&desk, &mut app, &window, 110., 110.);
    drag(&desk, 210., 310.);
    button(&desk, false);
    assert_eq!(place(&desk, 1)[..2], [200., 300.]);
    is_in_the_middle();
    model.act_on_window(1, WindowAction::OutputRight);
    shell.sync();
    desk.advance(ms(1000));
    assert!(place(&desk, 1)[0] >= 1280.);
    assert_eq!(is_in_the_middle(), desk.report().outputs[1].number);

    desk.control(&Command::Overview { view: 1 });
    desk.advance(ms(1000));
    let report = desk.report();
    let shown = report.frames.iter().rev().find_map(|frame| frame.places.iter().find(|(number, _)| *number == 1));
    let [x, y, width, height] = shown.unwrap().1;
    shell.sync();
    shell.forget();
    pointer(&desk, 1280. + x % 1280. + width / 2., y + height / 2.);
    shell.sync();
    assert_eq!(shell.last(&shell.pointer, "Enter"), None, "a preview is one thing");
    desk.control(&Command::Overview { view: 0 });
    desk.advance(ms(1000));
    let [x, y, width, height] = place(&desk, 1);
    pointer(&desk, x + width / 2., y + height / 2.);
    shell.sync();
    assert!(shell.last(&shell.pointer, "Enter").is_some());
}

/// Its process is this one here.
#[test]
fn a_window_of_the_shell_that_hangs_can_be_ended_and_no_process_with_it() {
    let desk = Desk::start(&["1280x800"]);
    let (mut shell, model, mut app) = scene(&desk);
    window_at(&desk, &mut shell, "a", (100., 100.), (200, 200), BLUE);
    window_at(&desk, &mut app, "b", (400., 100.), (200, 200), BLUE);
    pointer(&desk, 150., 150.);
    press(&desk);
    desk.advance(ms(5001));
    model.end_window(1);
    shell.flush();
    desk.until("the window is gone", |report| report.windows.len() == 1);
}
