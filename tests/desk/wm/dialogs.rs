//! Dialogs that have to be answered before their window can be used again.

use dwerg_comp::control::Command;
use dwerg_test::Desk;
use wayland_protocols::xdg::{
    dialog::v1::client::xdg_wm_dialog_v1::XdgWmDialogV1, shell::client::xdg_toplevel::ResizeEdge,
};

use super::{BLUE, GREEN, LEFT, answer, app, asked, button, carry, drag, ms, place, pointer, pull};
use crate::windows::{
    click,
    client::{App, Window},
    window_at,
};

/// A blue window of 600 by 400 at 200, 100, and a green dialog of 200 by 100 of it.
fn dialog(desk: &Desk, app: &mut App) -> [Window; 2] {
    let window = window_at(desk, app, "app", (200., 100.), (600, 400), BLUE);
    let dialog = app.bare_window();
    dialog.toplevel.set_parent(Some(&window.toplevel));
    app.bind::<XdgWmDialogV1>().get_xdg_dialog(&dialog.toplevel, &app.handle, ()).set_modal();
    app.paint(&dialog.surface, (200, 100), GREEN);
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
