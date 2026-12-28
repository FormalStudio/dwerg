//! The hot corner.

use super::*;
use crate::windows::{GREEN, app, client::App};

/// So many pixels to the left, ten in each event, as a mouse sends them.
fn push(desk: &Desk, pixels: u32) {
    for _ in 0..pixels / 10 {
        desk.control(&Command::PointerBy { x: -10., y: -2. });
        desk.advance(ms(8));
    }
}

fn go(desk: &Desk, x: f64, y: f64) {
    desk.control(&Command::Pointer { x, y });
}

/// Away from the corner for as long as it takes, and back.
fn again(desk: &Desk) {
    desk.control(&Command::PointerBy { x: 60., y: 60. });
    desk.advance(ms(600));
    desk.control(&Command::PointerBy { x: 1., y: 0. });
    go(desk, 0., 0.);
}

#[test]
fn a_push_of_100_px_opens_and_closes_the_overview_and_90_do_not() {
    let desk = Desk::start(&["640x480"]);
    go(&desk, 0., 0.);
    push(&desk, 90);
    assert!(done(&desk).is_empty());
    // What was pushed is forgotten after a second, and when the pointer goes elsewhere.
    desk.advance(ms(1000));
    push(&desk, 90);
    again(&desk);
    push(&desk, 90);
    assert!(done(&desk).is_empty());
    push(&desk, 10);
    assert_eq!(done(&desk), ["corner"]);
    push(&desk, 300);
    assert!(done(&desk).is_empty(), "once until the pointer has left");
    again(&desk);
    push(&desk, 100);
    desk.advance(ms(1000));
    assert_eq!(done(&desk), ["corner"]);
    let picture = desk.capture(1);
    press(&desk, &[SUPER]);
    desk.advance(ms(1000));
    assert!(picture != desk.capture(1), "it was closed again before");
}

#[test]
fn a_pointer_that_flies_into_the_corner_opens_nothing() {
    let desk = Desk::start(&["640x480"]);
    go(&desk, 300., 200.);
    desk.control(&Command::PointerBy { x: -390., y: -260. });
    assert!(done(&desk).is_empty(), "90 of it were beyond the edge");
}

#[test]
fn nothing_opens_over_a_fullscreen_window_with_a_button_down_or_when_it_is_off() {
    let desk = Desk::start(&["640x480"]);
    go(&desk, 0., 0.);
    desk.control(&Command::Button { code: LEFT, pressed: true });
    push(&desk, 200);
    desk.control(&Command::Button { code: LEFT, pressed: false });
    assert!(done(&desk).is_empty());
    settings(&desk, "[overview]\nhot-corner = \"off\"");
    push(&desk, 200);
    assert!(done(&desk).is_empty());
    settings(&desk, "");
    let mut app: App = app(&desk);
    let window = app.window((640, 480), GREEN);
    window.toplevel.set_fullscreen(None);
    app.sync();
    app.ack(&window.xdg);
    app.paint(&window.surface, (640, 480), GREEN);
    window.surface.commit();
    app.sync();
    push(&desk, 200);
    assert!(done(&desk).is_empty());
    window.toplevel.unset_fullscreen();
    app.sync();
    push(&desk, 100);
    assert_eq!(done(&desk), ["corner"]);
}

#[test]
fn the_other_corners_and_displays_have_it_where_no_display_is_beside() {
    let desk = Desk::start(&["640x480", "640x480"]);
    // The pointer stops at the border of the two on the second one's side, since that is another display.
    let shove = |x: f64, y: f64, by: f64| {
        go(&desk, 320., 240.);
        desk.advance(ms(600));
        desk.control(&Command::PointerBy { x: 1., y: 0. });
        go(&desk, x, y);
        for _ in 0..12 {
            desk.control(&Command::PointerBy { x: 0., y: by });
        }
        done(&desk)
    };
    assert!(shove(640., 0., -10.).is_empty(), "the first display is beside it");
    settings(&desk, "[overview]\nhot-corner = \"bottom-right\"");
    assert_eq!(shove(1279., 479., 10.), ["corner"]);
    assert_eq!(shove(639., 479., 10.), ["corner"], "the primary one has it always");
}

#[test]
fn it_shows_ripples_that_are_gone_after_a_moment() {
    let desk = Desk::start(&["640x480"]);
    go(&desk, 0., 0.);
    desk.control(&Command::Overview { view: 1 });
    desk.advance(ms(1000));
    push(&desk, 100);
    let strip = desk.strip(1, Some((0, 0, 120, 120)), &[20, 150, 400, 700, 1500]);
    let of = |i: u32| strip.part((i * 128, 0, 120, 120));
    // At 400 ms the first one reaches 60 px from the corner, and is round.
    let (ripples, none) = (of(2), of(4));
    assert_ne!(ripples.at(0, 50), none.at(0, 50));
    assert_eq!(ripples.at(50, 50), none.at(50, 50));
    assert!(of(3) != none);
    desk.advance(ms(1000));
    let rest = desk.capture(1).part((0, 0, 120, 120));
    assert!(none == rest);
}

#[test]
fn separate_hot_corners_do_not_share_pressure_or_default_actions() {
    let desk = Desk::start(&["640x480"]);
    settings(&desk, "[overview]\ntop-left = 'off'\ntop-right = 'apps'\nbottom-left = 'quick-settings'");
    go(&desk, 0., 0.);
    push(&desk, 110);
    assert!(done(&desk).is_empty());
    go(&desk, 639., 0.);
    for _ in 0..9 {
        desk.control(&Command::PointerBy { x: 10., y: -2. });
    }
    go(&desk, 0., 479.);
    desk.control(&Command::PointerBy { x: -10., y: 2. });
    assert!(done(&desk).is_empty());
    for _ in 0..9 {
        desk.control(&Command::PointerBy { x: -10., y: 2. });
    }
    assert_eq!(done(&desk), ["corner", "quick-settings"]);
    go(&desk, 639., 0.);
    desk.control(&Command::PointerBy { x: 120., y: -2. });
    assert_eq!(done(&desk), ["corner", "apps"]);
}
