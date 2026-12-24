//! Popups that come back, move with what they hang from, and close for each other.

use dwerg_test::Desk;
use wayland_protocols::xdg::shell::client::xdg_positioner::ConstraintAdjustment;

use super::{
    BLUE, GREEN, RED, app, click,
    client::{App, Popup, Window},
    rgba, window_at,
};

fn configured<'a>(app: &'a App, popup: &Popup) -> Option<&'a str> {
    app.last(&popup.popup, "Configure")
}

fn hide(app: &mut App, popup: &Popup) {
    popup.surface.attach(None, 0, 0);
    popup.surface.commit();
    app.sync();
}

/// Opens a menu of a window that the user is at.
fn menu(app: &mut App, window: &Window, under: (i32, i32, i32, i32)) -> Popup {
    let menu = app.bare_popup(Some(&window.xdg), &app.below((50, 50), under));
    menu.popup.grab(&app.seat, app.serial(&app.pointer));
    app.show_popup(&menu, (50, 50), BLUE);
    menu
}

#[test]
fn a_popup_that_was_hidden_opens_in_the_same_place_with_what_hangs_from_it() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (100., 100.), (200, 200), GREEN);
    let popup = app.bare_popup(Some(&window.xdg), &app.below((60, 40), (10, 20, 50, 10)));
    app.show_popup(&popup, (60, 40), BLUE);
    let place = "Configure { x: 10, y: 30, width: 60, height: 40 }";
    assert_eq!(configured(&app, &popup), Some(place));
    hide(&mut app, &popup);
    app.forget();
    app.show_popup(&popup, (60, 40), BLUE);
    assert_eq!(configured(&app, &popup), Some(place));
    desk.frame();
    assert_eq!(desk.capture(1).at(112, 132), rgba(BLUE));

    let child = app.bare_popup(Some(&popup.xdg), &app.below((20, 20), (0, 0, 10, 10)));
    app.show_popup(&child, (20, 20), RED);
    assert_eq!(configured(&app, &child), Some("Configure { x: 0, y: 10, width: 20, height: 20 }"));
    desk.frame();
    assert_eq!(desk.capture(1).at(112, 142), rgba(RED));
}

#[test]
fn a_popup_that_asks_for_it_finds_another_place_when_its_window_moves() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (100., 380.), (200, 100), GREEN);
    let mut popups = Vec::new();
    for reactive in [true, false] {
        let place = app.below((60, 40), (10, 70, 50, 10));
        place.set_constraint_adjustment(ConstraintAdjustment::FlipY);
        if reactive {
            place.set_reactive();
        }
        let popup = app.bare_popup(Some(&window.xdg), &place);
        app.show_popup(&popup, (60, 40), BLUE);
        assert_eq!(configured(&app, &popup), Some("Configure { x: 10, y: 30, width: 60, height: 40 }"));
        popups.push(popup);
    }
    app.forget();
    window.toplevel.set_maximized();
    app.sync();
    assert_eq!(configured(&app, &popups[0]), Some("Configure { x: 10, y: 80, width: 60, height: 40 }"));
    assert_eq!(configured(&app, &popups[1]), None);
}

#[test]
fn a_menu_closes_for_another_one_and_with_its_window() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (100., 100.), (200, 100), GREEN);
    let tooltip = app.bare_popup(Some(&window.xdg), &app.below((20, 20), (150, 0, 10, 10)));
    app.show_popup(&tooltip, (20, 20), RED);
    click(&desk, 110., 190.);
    app.sync();
    let first = menu(&mut app, &window, (0, 0, 10, 10));
    let second = menu(&mut app, &window, (60, 0, 10, 10));
    assert_eq!(app.told(&first.popup).last(), Some(&"PopupDone"));
    assert_eq!(app.last(&second.popup, "PopupDone"), None);
    assert_eq!(app.last(&tooltip.popup, "PopupDone"), None);
    window.surface.attach(None, 0, 0);
    window.surface.commit();
    app.sync();
    for popup in [&second, &tooltip] {
        assert_eq!(app.told(&popup.popup).last(), Some(&"PopupDone"));
    }
}

#[test]
fn a_menu_closes_when_the_keyboard_goes_to_another_window() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (100., 100.), (200, 100), GREEN);
    click(&desk, 110., 190.);
    app.sync();
    let menu = menu(&mut app, &window, (0, 0, 10, 10));
    assert_eq!(app.last(&menu.popup, "PopupDone"), None);
    window_at(&desk, &mut app, "next", (400., 100.), (100, 100), GREEN);
    assert_eq!(app.last(&menu.popup, "PopupDone"), Some("PopupDone"));
}

/// The popup is 80 by 60, and its window is in the lower right corner of the output.
#[test]
fn a_popup_stays_on_an_output_of_a_broken_scale_to_the_last_pixel() {
    for (output, scale) in [("800x600*1.25", 1.25), ("960x720*1.5", 1.5)] {
        let desk = Desk::start(&[output]);
        let mut app = app(&desk);
        let window = window_at(&desk, &mut app, "app", (540., 380.), (100, 100), GREEN);
        let place = app.below((80, 60), (90, 80, 10, 10));
        place.set_constraint_adjustment(ConstraintAdjustment::SlideX | ConstraintAdjustment::SlideY);
        let popup = app.bare_popup(Some(&window.xdg), &place);
        app.show_popup(&popup, (80, 60), BLUE);
        assert_eq!(configured(&app, &popup), Some("Configure { x: 20, y: 40, width: 80, height: 60 }"));
        desk.frame();
        let place = [560., 420., 80., 60.].map(|side: f64| side * scale);
        assert_eq!(desk.capture(1).bounds(rgba(BLUE)), Some(place), "at {scale}");
    }
}
