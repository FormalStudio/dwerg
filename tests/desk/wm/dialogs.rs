//! Dialogs that have to be answered before their window can be used again.

use dwerg_comp::control::{Command, Frame};
use dwerg_test::Desk;
use wayland_protocols::xdg::{
    dialog::v1::client::xdg_wm_dialog_v1::XdgWmDialogV1, shell::client::xdg_toplevel::ResizeEdge,
};

use super::{
    BLUE, GREEN, LEFT,
    acts::{ALT, ENTER, F7, RIGHT, keys},
    answer, app, asked, button, carry, drag, ms, place, pointer, pull,
};
use crate::windows::{
    click,
    client::{App, Window},
    window_at,
};

const SUPER: u32 = 125;

/// A blue window of 600 by 400 at 200, 100, and a green dialog of 200 by 100 of it.
fn dialog(desk: &Desk, app: &mut App) -> [Window; 2] {
    dialog_of(desk, app, (600, 400), (200, 100))
}

pub(super) fn dialog_of(desk: &Desk, app: &mut App, window: (i32, i32), size: (i32, i32)) -> [Window; 2] {
    let window = window_at(desk, app, "app", (200., 100.), window, BLUE);
    let dialog = app.bare_window();
    dialog.toplevel.set_parent(Some(&window.toplevel));
    app.bind::<XdgWmDialogV1>().get_xdg_dialog(&dialog.toplevel, &app.handle, ()).set_modal();
    app.paint(&dialog.surface, size, GREEN);
    dialog.surface.commit();
    app.sync();
    [window, dialog]
}

/// How much blue there is of the window at a place where the dialog is not.
fn blue(desk: &Desk) -> u8 {
    let [left, top, ..] = place(desk, 1);
    desk.frame();
    desk.capture(1).at(left as u32 + 10, top as u32 + 10)[2]
}

/// Where a window was drawn when it moved last.
pub(super) fn drawn(desk: &Desk, number: u32) -> [f64; 4] {
    let frames = desk.report().frames;
    let place = |frame: &Frame| frame.places.iter().find(|(id, _)| *id == number).map(|(_, place)| *place);
    frames.iter().rev().find_map(place).unwrap()
}

fn used(desk: &Desk) -> u32 {
    desk.report().windows.last().unwrap().0
}

#[test]
fn a_window_and_its_modal_dialog_go_together_and_only_the_dialog_is_used() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let [window, dialog] = dialog(&desk, &mut app);
    assert_eq!(place(&desk, 2), [400., 250., 200., 100.]);
    carry(&desk, &mut app, &window, (250., 120.), (350., 220.));
    assert_eq!((place(&desk, 1), place(&desk, 2)), ([300., 200., 600., 400.], [500., 350., 200., 100.]));
    // The hand that takes the dialog takes both.
    carry(&desk, &mut app, &dialog, (510., 360.), (410., 260.));
    assert_eq!((place(&desk, 1), place(&desk, 2)), ([200., 100., 600., 400.], [400., 250., 200., 100.]));
    click(&desk, 210., 110.);
    assert_eq!(used(&desk), 2);

    // Its right border follows the hand, and the left one goes the other way.
    pull(&desk, &mut app, &dialog, (598., 300.), ResizeEdge::Right);
    drag(&desk, 628., 300.);
    app.sync();
    assert_eq!(asked(&app, &dialog), (260, 100));
    answer(&mut app, &dialog, GREEN);
    button(&desk, false);
    app.sync();
    desk.frame();
    assert_eq!(place(&desk, 2), [370., 250., 260., 100.]);
}

#[test]
fn the_keys_carry_a_window_with_its_dialog() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let _windows = dialog(&desk, &mut app);
    assert_eq!(used(&desk), 2);
    keys(&desk, &[ALT, F7]);
    keys(&desk, &[RIGHT]);
    keys(&desk, &[ENTER]);
    assert_eq!((place(&desk, 1), place(&desk, 2)), ([210., 100., 600., 400.], [410., 250., 200., 100.]));
}

#[test]
fn nobody_takes_a_window_out_of_fullscreen_by_its_dialog() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let [window, dialog] = dialog(&desk, &mut app);
    window.toplevel.set_fullscreen(None);
    app.sync();
    answer(&mut app, &window, BLUE);
    let stays = |how: &str| {
        let places = (place(&desk, 1), place(&desk, 2));
        assert_eq!(places, ([0., 0., 1280., 800.], [540., 350., 200., 100.]), "{how}");
        assert_eq!(desk.report().fullscreen, [1], "{how}");
    };
    stays("before");
    keys(&desk, &[ALT, F7]);
    keys(&desk, &[RIGHT]);
    stays("the keys");
    keys(&desk, &[ENTER]);
    carry(&desk, &mut app, &dialog, (550., 360.), (750., 460.));
    stays("its app");
    desk.control(&Command::Key { code: SUPER, pressed: true });
    pointer(&desk, 550., 360.);
    button(&desk, true);
    pointer(&desk, 650., 410.);
    pointer(&desk, 750., 460.);
    button(&desk, false);
    desk.control(&Command::Key { code: SUPER, pressed: false });
    stays("the key with the pointer");
}

#[test]
fn a_dialog_is_attached_for_as_long_as_its_app_says_that_it_has_to_be_answered() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (200., 100.), (600, 400), BLUE);
    let dialog = app.bare_window();
    dialog.toplevel.set_parent(Some(&window.toplevel));
    app.paint(&dialog.surface, (200, 100), GREEN);
    dialog.surface.commit();
    let hint = app.bind::<XdgWmDialogV1>().get_xdg_dialog(&dialog.toplevel, &app.handle, ());
    let mut then = || {
        app.sync();
        desk.advance(ms(600));
        blue(&desk)
    };
    assert_eq!(then(), 0xe4);
    hint.set_modal();
    assert!(then() < 165);
    hint.unset_modal();
    assert_eq!(then(), 0xe4);
}

#[test]
fn a_window_is_not_dark_behind_a_dialog_that_is_minimized() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let [_window, dialog] = dialog(&desk, &mut app);
    desk.advance(ms(600));
    assert!(blue(&desk) < 165);
    dialog.toplevel.set_minimized();
    app.sync();
    desk.advance(ms(600));
    assert_eq!(blue(&desk), 0xe4);
}

#[test]
fn a_window_behind_its_dialog_is_as_dark_at_once_on_a_display_that_comes_back() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let _windows = dialog(&desk, &mut app);
    desk.advance(ms(600));
    let dark = blue(&desk);
    desk.control(&Command::Disconnect { output: 1 });
    desk.advance(ms(100));
    desk.control(&Command::Connect { output: "1280x800".into() });
    desk.advance(ms(50));
    let [left, top, ..] = place(&desk, 1);
    assert_eq!(desk.capture(2).at(left as u32 + 10, top as u32 + 10)[2], dark);
}

#[test]
fn a_window_is_darker_behind_its_modal_dialog() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let [_window, dialog] = dialog(&desk, &mut app);
    let light = 0xe4;
    desk.advance(ms(100));
    let on_its_way = blue(&desk);
    assert!(on_its_way < light && on_its_way > 165, "{on_its_way}");
    desk.advance(ms(500));
    let dark = blue(&desk);
    assert!(dark.abs_diff((f64::from(light) * 0.7) as u8) <= 1, "{dark}");
    dialog.toplevel.destroy();
    dialog.xdg.destroy();
    dialog.surface.destroy();
    app.sync();
    desk.advance(ms(100));
    assert!(blue(&desk) > dark);
    desk.advance(ms(250));
    assert_eq!((blue(&desk), used(&desk)), (light, 1));
}

#[test]
fn a_window_is_light_again_once_its_dialog_goes_its_own_way() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let _windows = dialog(&desk, &mut app);
    desk.advance(ms(600));
    assert!(blue(&desk) < 165);
    desk.control(&Command::Settings { toml: "windows.attach-dialogs = false".into() });
    desk.advance(ms(300));
    assert_eq!(blue(&desk), 0xe4);
}

#[test]
fn where_the_user_wants_that_a_modal_dialog_goes_its_own_way() {
    let desk = Desk::start(&["1280x800"]);
    desk.control(&Command::Settings { toml: "windows.attach-dialogs = false".into() });
    let mut app = app(&desk);
    let [_window, dialog] = dialog(&desk, &mut app);
    carry(&desk, &mut app, &dialog, (410., 260.), (910., 560.));
    assert_eq!((place(&desk, 1), place(&desk, 2)), ([200., 100., 600., 400.], [900., 550., 200., 100.]));
    desk.advance(ms(600));
    assert_eq!(blue(&desk), 0xe4);
    pointer(&desk, 210., 110.);
    desk.control(&Command::Button { code: LEFT, pressed: true });
    desk.control(&Command::Button { code: LEFT, pressed: false });
    assert_eq!(used(&desk), 2);
}

#[test]
fn a_window_and_its_dialog_are_one_preview_that_grows_and_is_clicked_as_a_whole() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let _windows = dialog_of(&desk, &mut app, (300, 200), (500, 100));
    let _other = window_at(&desk, &mut app, "other", (700., 400.), (300, 200), GREEN);
    desk.control(&Command::Overview { view: 1 });
    desk.advance(ms(400));
    desk.frame();
    let [window, dialog, other] = [1, 2, 3].map(|number| drawn(&desk, number));
    // Edges are on whole pixels.
    let near = |a: f64, b: f64| assert!((a - b).abs() <= 1., "{a} {b}, {window:?} {dialog:?}");
    let middle = |[x, y, width, height]: [f64; 4]| (x + width / 2., y + height / 2.);
    near(dialog[2], window[2] * 500. / 300.);
    near(middle(dialog).0, middle(window).0);
    near(middle(dialog).1, middle(window).1);
    // The room of a preview is that of the window and its dialog together.
    let apart =
        |a: [f64; 4], b: [f64; 4]| [0, 1].iter().any(|i| a[*i] + a[i + 2] <= b[*i] || b[*i] + b[i + 2] <= a[*i]);
    assert!(apart(dialog, other) && apart(window, other), "{window:?} {dialog:?} {other:?}");

    // The end of the dialog beside its window.
    pointer(&desk, dialog[0] + 5., middle(dialog).1);
    desk.advance(ms(400));
    desk.frame();
    let larger = [1, 2].map(|number| drawn(&desk, number));
    near(larger[1][2], dialog[2] + 10.);
    near(larger[0][2], window[2] * larger[1][2] / dialog[2]);
    near(middle(larger[0]).0, middle(window).0);
    near(middle(larger[0]).1, middle(window).1);
    assert_eq!(used(&desk), 3);
    button(&desk, true);
    button(&desk, false);
    assert_eq!(used(&desk), 2);
}
