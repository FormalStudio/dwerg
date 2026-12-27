//! How far a wheel and two fingers scroll, and the wheel that goes through the workspaces.

use wayland_client::protocol::wl_seat::WlSeat;

use super::*;
use crate::windows::{BLUE, GREEN, app, client::App, window_at};

fn wheel(desk: &Desk, x: i32, y: i32) {
    desk.control(&Command::Wheel { x, y });
}

/// An app that knows the newest pointer, which hears of parts of a click.
fn new_app(desk: &Desk) -> App {
    let mut app = app(desk);
    app.pointer = app.bind::<WlSeat>().get_pointer(&app.handle, ());
    app
}

/// What the app heard of scrolling since the last time, without the time.
fn heard(app: &mut App) -> Vec<String> {
    app.sync();
    let events = app.told(&app.pointer).into_iter().filter(|event| event.starts_with("Axis"));
    let of = |event: &str, name: &str| {
        let after = event.split(&format!(" {name}: ")).nth(1)?;
        Some(after.split([',', ' ', '}']).next()?.trim_start_matches("Value(").trim_end_matches(')').to_owned())
    };
    let short = |event: &str| {
        let name = event.split(' ').next().unwrap().to_owned();
        let values =
            ["axis", "axis_source", "value120", "value", "direction"].iter().filter_map(|name| of(event, name));
        [name].into_iter().chain(values).collect::<Vec<_>>().join(" ")
    };
    let heard = events.map(short).collect();
    app.forget();
    heard
}

#[test]
fn a_wheel_and_fingers_scroll_at_their_own_speed_and_that_of_the_app() {
    let desk = Desk::start(&["640x480"]);
    let mut app = new_app(&desk);
    window_at(&desk, &mut app, "slow", (0., 0.), (200, 200), GREEN);
    window_at(&desk, &mut app, "other", (300., 0.), (200, 200), BLUE);
    desk.control(&Command::Pointer { x: 400., y: 100. });
    heard(&mut app);
    let wheel_of = |value: &str, turned: &str| {
        [
            "AxisSource Wheel".to_owned(),
            format!("AxisValue120 VerticalScroll {turned}"),
            "AxisRelativeDirection VerticalScroll Identical".to_owned(),
            format!("Axis VerticalScroll {value}"),
        ]
    };
    wheel(&desk, 0, 120);
    assert_eq!(heard(&mut app), wheel_of("10.0", "120"));
    settings(&desk, "mouse.scroll-speed = 0.5\ntouchpad.scroll-speed = 2\napps.slow.scroll-speed = 0.25");
    wheel(&desk, 0, -120);
    assert_eq!(heard(&mut app), wheel_of("-5.0", "-60"));
    desk.control(&Command::Fingers { x: 0., y: 3. });
    let fingers = heard(&mut app);
    assert!(fingers.contains(&"Axis VerticalScroll 6.0".to_owned()), "{fingers:?}");
    assert!(fingers.contains(&"AxisRelativeDirection VerticalScroll Inverted".to_owned()), "{fingers:?}");
    desk.control(&Command::Fingers { x: 0., y: 0. });
    assert!(heard(&mut app).contains(&"AxisStop VerticalScroll".to_owned()));
    // The app's own speed comes on top. An eighth of 15 is less than an app can be told, and adds up.
    desk.control(&Command::Pointer { x: 100., y: 100. });
    let turned: i32 = (0..16)
        .flat_map(|_| {
            wheel(&desk, 0, 15);
            heard(&mut app)
        })
        .filter_map(|event| {
            event.strip_prefix("AxisValue120 VerticalScroll ").map(|turned| turned.parse::<i32>().unwrap())
        })
        .sum();
    assert_eq!(turned, 30);
    // What is left of one way is nothing to begin the other with.
    for _ in 0..7 {
        wheel(&desk, 0, 7);
    }
    heard(&mut app);
    wheel(&desk, 0, -8);
    assert!(heard(&mut app).contains(&"AxisValue120 VerticalScroll -1".to_owned()));
}

#[test]
fn half_a_click_with_super_is_forgotten_when_that_is_let_go() {
    let desk = Desk::start(&["640x480"]);
    key(&desk, SUPER, true);
    wheel(&desk, 0, 60);
    key(&desk, SUPER, false);
    wheel(&desk, 0, 15);
    done(&desk);
    key(&desk, SUPER, true);
    wheel(&desk, 0, 60);
    assert!(done(&desk).is_empty());
    wheel(&desk, 0, 60);
    assert_eq!(done(&desk), ["workspace-next"]);
}

#[test]
fn super_and_the_wheel_go_through_the_workspaces_one_at_a_time() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (0., 0.), (200, 200), GREEN);
    desk.control(&Command::Pointer { x: 100., y: 100. });
    heard(&mut app);
    done(&desk);
    key(&desk, SUPER, true);
    wheel(&desk, 0, 60);
    assert!(done(&desk).is_empty());
    wheel(&desk, 0, 60);
    assert_eq!(done(&desk), ["workspace-next"]);
    desk.advance(ms(100));
    wheel(&desk, 0, 120);
    assert!(done(&desk).is_empty());
    desk.advance(ms(60));
    wheel(&desk, 0, -120);
    assert_eq!(done(&desk), ["workspace-previous"]);
    key(&desk, SUPER, false);
    assert!(done(&desk).is_empty(), "it was no tap");
    assert!(heard(&mut app).is_empty());
    desk.advance(ms(1000));
    wheel(&desk, 0, 120);
    assert!(!heard(&mut app).is_empty());
}

#[test]
fn an_app_can_correct_finger_motion_without_changing_the_wheel() {
    let desk = Desk::start(&["640x480"]);
    let mut app = new_app(&desk);
    window_at(&desk, &mut app, "browser", (0., 0.), (200, 200), GREEN);
    window_at(&desk, &mut app, "editor", (300., 0.), (200, 200), BLUE);
    settings(
        &desk,
        "touchpad.scroll-speed = 2\nmouse.scroll-speed = 0.5\napps.browser.touchpad-scroll-speed = 0.21\napps.editor.scroll-speed = 1.35\napps.editor.mouse-scroll-speed = 2",
    );
    for (x, delta, wheel_step) in [(100., "42.0", "60"), (400., "270.0", "120")] {
        desk.control(&Command::Pointer { x, y: 100. });
        heard(&mut app);
        desk.control(&Command::Fingers { x: 0., y: 100. });
        let fingers = heard(&mut app);
        assert!(fingers.contains(&format!("Axis VerticalScroll {delta}")), "{fingers:?}");
        assert!(fingers.contains(&"AxisRelativeDirection VerticalScroll Inverted".to_owned()));
        desk.control(&Command::Fingers { x: 0., y: 0. });
        assert!(heard(&mut app).contains(&"AxisStop VerticalScroll".to_owned()));
        wheel(&desk, 0, 120);
        let mouse = heard(&mut app);
        assert!(mouse.contains(&format!("AxisValue120 VerticalScroll {wheel_step}")), "{mouse:?}");
        assert!(mouse.contains(&"AxisRelativeDirection VerticalScroll Identical".to_owned()));
    }
}
