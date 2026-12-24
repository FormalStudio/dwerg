//! The bench itself: input that arrives, and planted mistakes that are caught.

use std::time::Duration;

use dwerg_comp::control::Command;
use dwerg_test::{Client, Desk, Image, Role, Swipe, Touch, golden};
use wayland_client::{
    WEnum,
    protocol::{wl_pointer, wl_touch},
};
use wayland_protocols::wp::pointer_gestures::zv1::client::zwp_pointer_gesture_swipe_v1 as swipe;

const BLUE: u32 = 0xff35_84e4;

fn ms(milliseconds: u64) -> Duration {
    Duration::from_millis(milliseconds)
}

#[test]
fn the_wheel_scrolls_what_is_under_the_pointer() {
    use wl_pointer::{Axis, AxisSource, Event};

    let desk = Desk::start(&["640x480"]);
    let mut app = desk.connect();
    app.window("org.example.App", (400, 300), BLUE);
    desk.frame();
    desk.wheel(0., 1.);
    app.sync();
    assert!(app.heard.pointer.is_empty(), "the pointer is not over the window");

    desk.control(&Command::Pointer { x: 320., y: 256. });
    desk.wheel(-0.5, 2.);
    app.sync();
    let [
        Event::Enter { .. },
        Event::Frame,
        Event::AxisSource { axis_source: WEnum::Value(AxisSource::Wheel) },
        Event::AxisValue120 { axis: WEnum::Value(Axis::HorizontalScroll), value120: -60 },
        Event::AxisValue120 { axis: WEnum::Value(Axis::VerticalScroll), value120: 240 },
        Event::Axis { axis: WEnum::Value(Axis::HorizontalScroll), value: x, .. },
        Event::Axis { axis: WEnum::Value(Axis::VerticalScroll), value: y, .. },
        Event::Frame,
    ] = &app.heard.pointer[..]
    else {
        panic!("{:#?}", app.heard.pointer)
    };
    assert_eq!((*x, *y), (-5., 20.));
}

#[test]
fn a_finger_belongs_to_the_surface_it_was_put_on() {
    use wl_touch::Event;

    let desk = Desk::start(&["640x480", "640x480"]);
    let mut shell = desk.connect_as(Client::Shell);
    let panel = shell.surface(Role::Panel, "", Some(1), (0, 32));
    shell.fill(&panel, BLUE);
    desk.frame();
    desk.touch(Touch::Down { finger: 3, x: 740., y: 10. });
    desk.touch(Touch::Move { finger: 3, x: 750., y: 200. });
    desk.touch(Touch::Up { finger: 3 });
    desk.touch(Touch::Down { finger: 0, x: 740., y: 200. });
    desk.touch(Touch::Up { finger: 0 });
    shell.sync();
    let [
        Event::Down { surface, id: 3, x, y, .. },
        Event::Frame,
        Event::Motion { id: 3, x: to_x, y: to_y, .. },
        Event::Frame,
        Event::Up { id: 3, .. },
        Event::Frame,
    ] = &shell.heard.touch[..]
    else {
        panic!("{:#?}", shell.heard.touch)
    };
    assert_eq!(*surface, panel.surface);
    assert_eq!([(*x, *y), (*to_x, *to_y)], [(100., 10.), (110., 200.)]);
}

#[test]
fn a_swipe_moves_with_the_clock_until_the_fingers_are_lifted() {
    use swipe::Event;

    let desk = Desk::start(&["640x480"]);
    let mut app = desk.connect();
    let window = app.window("org.example.App", (400, 300), BLUE);
    desk.frame();
    desk.control(&Command::Pointer { x: 320., y: 256. });
    desk.swipe(Swipe::Begin { fingers: 3 });
    desk.swipe_by((-100., 0.), ms(80));
    app.sync();
    desk.swipe(Swipe::End { cancelled: false });
    app.sync();
    let [Event::Begin { surface, fingers: 3, time: begun, .. }, moves @ .., Event::End { cancelled: 0, .. }] =
        &app.heard.swipes[..]
    else {
        panic!("{:#?}", app.heard.swipes)
    };
    assert_eq!(*surface, window.surface);
    let moves = moves.iter().map(|event| match event {
        Event::Update { time, dx, dy } => (time - begun, *dx, *dy),
        other => panic!("{other:?}"),
    });
    assert_eq!(moves.collect::<Vec<_>>(), (1..=10).map(|n| (n * 8, -10., 0.)).collect::<Vec<_>>());
}

#[test]
fn a_strip_has_the_moments_of_one_run_in_their_order() {
    let desk = Desk::start(&["640x480@60"]);
    let mut shell = desk.connect_as(Client::Shell);
    let panel = shell.surface(Role::Panel, "", Some(0), (0, 32));
    shell.fill(&panel, 0xff00_0000);
    desk.frame();
    let part = Some((0, 0, 100, 48));
    let before = desk.strip(1, part, &[0]);
    // Seen at the refresh after the commit, 14 ms from here.
    shell.fill(&panel, BLUE);
    let strip = desk.strip(1, part, &[0, 1, 34]);
    assert_eq!((strip.width, strip.height), (3 * 100 + 2 * 8, 48));
    let picture = |n: u32| strip.part((n * 108, 0, 100, 48));
    assert_eq!([picture(0), picture(1)], [before.clone(), before]);
    assert_eq!(picture(2).at(50, 10), [0x35, 0x84, 0xe4, 255]);
    assert_eq!(strip, Image::row(&[picture(0), picture(1), picture(2)]));
    golden!("bench", "strip", strip);
}
