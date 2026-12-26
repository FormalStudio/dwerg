//! The border around a window that draws nothing outside of itself.

use dwerg_comp::control::{Command, Touch};
use dwerg_test::Desk;
use wayland_client::Proxy;

use crate::{
    protocols::cursor::{self, WHITE},
    windows::{
        BLUE, GREEN, LEFT, RED, app, click,
        client::{App, Window},
        ms, rgba, window_at,
    },
};

/// `KEY_ESC`, `KEY_LEFTMETA`, `KEY_LEFT` and `KEY_RIGHT` of `linux/input-event-codes.h`.
const ESCAPE: u32 = 1;
const SUPER: u32 = 125;
const LEFT_KEY: u32 = 105;
const RIGHT_KEY: u32 = 106;

fn point(desk: &Desk, x: f64, y: f64) {
    desk.control(&Command::Pointer { x, y });
}

fn button(desk: &Desk, pressed: bool) {
    desk.control(&Command::Button { code: LEFT, pressed });
}

fn place(desk: &Desk, number: u32) -> [f64; 4] {
    desk.report().places.iter().find(|(id, _)| *id == number).unwrap().1
}

/// Draws a window in the size it was asked for last.
fn answer(app: &mut App, window: &Window, size: (i32, i32), color: u32) {
    app.sync();
    app.ack(&window.xdg);
    app.paint(&window.surface, size, color);
    window.surface.commit();
    app.sync();
}

/// Presses at a point, goes 40 by 30 from there, and gives how a window has changed then. It is let go where it was.
fn pull(desk: &Desk, number: u32, (x, y): (f64, f64)) -> [f64; 4] {
    let before = place(desk, number);
    point(desk, x, y);
    button(desk, true);
    point(desk, x + 40., y + 30.);
    desk.frame();
    let after = place(desk, number);
    desk.control(&Command::Key { code: ESCAPE, pressed: true });
    desk.control(&Command::Key { code: ESCAPE, pressed: false });
    button(desk, false);
    desk.advance(ms(300));
    assert_eq!(place(desk, number), before);
    [0, 1, 2, 3].map(|i| after[i] - before[i])
}

const STAYS: [f64; 4] = [0.; 4];

/// A window of 300 by 200 at 200, 100, and one behind it that is as large as the display.
fn two(desk: &Desk) -> (App, Window, Window) {
    let mut app = app(desk);
    let behind = window_at(desk, &mut app, "behind", (-100., -100.), (1480, 1000), GREEN);
    let window = window_at(desk, &mut app, "app", (200., 100.), (300, 200), BLUE);
    desk.advance(ms(500));
    (app, behind, window)
}

/// Whether a window hears of the pointer when that comes to a point from another one.
fn is_heard(desk: &Desk, app: &mut App, by: &Window, from: (f64, f64), (x, y): (f64, f64)) -> bool {
    point(desk, from.0, from.1);
    app.sync();
    app.forget();
    point(desk, x, y);
    desk.frame();
    app.sync();
    let id = by.surface.id().to_string();
    app.told(&app.pointer).iter().any(|told| told.starts_with("Enter") && told.contains(&id))
}

/// Whether a press at a point is for the window behind the one at 200, 100.
fn goes_behind(desk: &Desk, app: &mut App, behind: &Window, at: (f64, f64)) -> bool {
    is_heard(desk, app, behind, (350., 200.), at)
}

#[test]
fn a_press_nine_pixels_beside_a_window_pulls_it_and_one_at_eleven_goes_to_what_is_below() {
    let desk = Desk::start(&["1280x800"]);
    let (mut app, behind, _window) = two(&desk);
    for (at, pulls) in [
        ((191.5, 200.), [40., 0., -40., 0.]),
        ((508.5, 200.), [0., 0., 40., 0.]),
        ((350., 91.5), [0., 30., 0., -30.]),
        ((350., 308.5), [0., 0., 0., 30.]),
        ((191.5, 91.5), [40., 30., -40., -30.]),
        ((508.5, 91.5), [0., 30., 40., -30.]),
        ((508.5, 308.5), [0., 0., 40., 30.]),
        ((191.5, 308.5), [40., 0., -40., 30.]),
        // Beside a corner both go.
        ((508.5, 295.), [0., 0., 40., 30.]),
    ] {
        assert_eq!(pull(&desk, 2, at), pulls, "at {at:?}");
        assert!(!goes_behind(&desk, &mut app, &behind, at), "at {at:?}");
    }
    for at in [(189., 200.), (511., 200.), (350., 89.), (350., 311.)] {
        assert!(goes_behind(&desk, &mut app, &behind, at), "at {at:?}");
    }
    assert_eq!(pull(&desk, 2, (511., 200.)), STAYS);
}

#[test]
fn a_side_that_can_not_move_has_no_border() {
    let desk = Desk::start(&["1280x800"]);
    let (mut app, behind, window) = two(&desk);
    window.toplevel.set_min_size(300, 100);
    window.toplevel.set_max_size(300, 400);
    window.surface.commit();
    app.sync();
    assert!(goes_behind(&desk, &mut app, &behind, (508.5, 200.)), "it has one width");
    assert_eq!(pull(&desk, 2, (508.5, 308.5)), [0., 0., 0., 30.], "only the height at its corner");
    window.toplevel.set_min_size(300, 200);
    window.toplevel.set_max_size(300, 200);
    window.surface.commit();
    app.sync();
    for at in [(508.5, 200.), (350., 308.5), (508.5, 308.5)] {
        assert!(goes_behind(&desk, &mut app, &behind, at), "it has one size, at {at:?}");
    }
}

/// Its free edge moves, and what is under the pointer beside the others is not the window's.
#[test]
fn a_tiled_window_has_a_border_at_its_free_edge() {
    let desk = Desk::start(&["1280x800", "1280x800"]);
    let mut app = app(&desk);
    point(&desk, 1600., 200.);
    let window = window_at(&desk, &mut app, "app", (220., 100.), (300, 200), BLUE);
    for (code, pressed) in [(SUPER, true), (RIGHT_KEY, true), (RIGHT_KEY, false), (SUPER, false)] {
        desk.control(&Command::Key { code, pressed });
    }
    answer(&mut app, &window, (640, 800), BLUE);
    desk.advance(ms(500));
    assert_eq!(place(&desk, 1), [1920., 0., 640., 800.]);
    assert_eq!(pull(&desk, 1, (1911.5, 400.)), [40., 0., -40., 0.]);
}

/// The edge between two displays is one of the work area, where nothing can be pulled.
#[test]
fn a_tiled_edge_at_the_end_of_the_display_has_no_border() {
    let desk = Desk::start(&["1280x800", "1280x800"]);
    let mut app = app(&desk);
    let behind = window_at(&desk, &mut app, "behind", (1000., 100.), (270, 600), GREEN);
    point(&desk, 1600., 200.);
    let window = window_at(&desk, &mut app, "app", (220., 100.), (300, 200), BLUE);
    for (code, pressed) in [(SUPER, true), (LEFT_KEY, true), (LEFT_KEY, false), (SUPER, false)] {
        desk.control(&Command::Key { code, pressed });
    }
    answer(&mut app, &window, (640, 800), BLUE);
    desk.advance(ms(500));
    assert_eq!(place(&desk, 2), [1280., 0., 640., 800.]);
    assert_eq!(pull(&desk, 2, (1271.5, 400.)), STAYS);
    assert_eq!(pull(&desk, 1, (1271.5, 400.)), [0., 0., 40., 0.], "what is there is another one's");
    drop(behind);
}

/// The one in front has the border, on the other one's side, where that can have a scrollbar.
#[test]
fn between_two_tiles_the_border_is_narrow() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let [left, right] = [("left", LEFT_KEY, BLUE), ("right", RIGHT_KEY, GREEN)].map(|(name, side, color)| {
        let window = window_at(&desk, &mut app, name, (100., 100.), (300, 200), color);
        for (code, pressed) in [(SUPER, true), (side, true), (side, false), (SUPER, false)] {
            desk.control(&Command::Key { code, pressed });
        }
        answer(&mut app, &window, (640, 800), color);
        desk.advance(ms(500));
        window
    });
    assert_eq!([1, 2].map(|number| place(&desk, number)), [[0., 0., 640., 800.], [640., 0., 640., 800.]]);
    // The right one was used last.
    assert!(is_heard(&desk, &mut app, &left, (1000., 400.), (634., 400.)));
    assert_eq!(pull(&desk, 1, (638., 400.)), [0., 0., 40., 0.]);
    click(&desk, 300., 400.);
    assert!(is_heard(&desk, &mut app, &right, (300., 400.), (646., 400.)));
    assert_eq!(pull(&desk, 2, (642., 400.)), [40., 0., -40., 0.]);
}

#[test]
fn a_window_in_front_keeps_its_own_pixels() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (200., 100.), (300, 200), BLUE);
    let front = window_at(&desk, &mut app, "front", (505., 150.), (300, 100), GREEN);
    desk.advance(ms(500));
    assert!(goes_behind(&desk, &mut app, &front, (508.5, 200.)));
    assert_eq!(pull(&desk, 1, (508.5, 280.)), [0., 0., 40., 0.], "beside the one in front");
}

#[test]
fn a_finger_pulls_it_as_well_and_the_window_is_in_use_then() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (200., 100.), (300, 200), BLUE);
    window_at(&desk, &mut app, "other", (700., 100.), (300, 200), GREEN);
    desk.touch(Touch::Down { finger: 1, x: 508.5, y: 200. });
    assert_eq!(desk.report().windows.last().map(|(number, ..)| *number), Some(1), "it is in front");
    desk.touch(Touch::Move { finger: 1, x: 548.5, y: 200. });
    desk.frame();
    assert_eq!(place(&desk, 1), [200., 100., 340., 200.]);
    desk.touch(Touch::Up { finger: 1 });
}

#[test]
fn the_pointer_shows_which_sides_it_would_pull() {
    let desk = cursor::with_pointer(&["1280x800"]);
    cursor::write_shape(&desk.dir().join("theme"), "e-resize", &[WHITE], 0);
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (200., 100.), (300, 200), BLUE);
    let is_shown = |color: u32| cursor::once(&desk, 1, |image| image.bounds(rgba(color)).is_some());
    point(&desk, 508.5, 200.);
    is_shown(WHITE);
    point(&desk, 520., 200.);
    is_shown(RED);
    point(&desk, 508.5, 200.);
    button(&desk, true);
    point(&desk, 600., 200.);
    is_shown(WHITE);
    button(&desk, false);
    point(&desk, 700., 200.);
    is_shown(RED);
}
