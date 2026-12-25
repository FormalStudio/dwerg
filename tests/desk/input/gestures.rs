//! Three and four fingers, and what the settings give them to do.

use dwerg_comp::control::{Pinch, Swipe};
use wayland_protocols::wp::pointer_gestures::zv1::client::zwp_pointer_gestures_v1::ZwpPointerGesturesV1;

use super::*;
use crate::windows::{GREEN, app, window_at};

fn swipe(desk: &Desk, fingers: u32, by: (f64, f64)) {
    desk.swipe(Swipe::Begin { fingers });
    desk.swipe_by(by, ms(160));
    // Without speed it goes to the nearest.
    desk.advance(ms(300));
    desk.swipe(Swipe::End { cancelled: false });
    desk.advance(ms(1000));
}

fn pinch(desk: &Desk, fingers: u32, scales: &[f64], cancelled: bool) {
    desk.control(&Command::Pinch(Pinch::Begin { fingers }));
    for scale in scales {
        desk.control(&Command::Pinch(Pinch::Move { scale: *scale }));
        desk.advance(ms(100));
    }
    desk.advance(ms(300));
    desk.control(&Command::Pinch(Pinch::End { cancelled }));
    desk.advance(ms(1000));
}

fn hold(desk: &Desk, fingers: u32) {
    desk.control(&Command::Rest { fingers });
    desk.advance(ms(300));
    desk.control(&Command::Rest { fingers: 0 });
}

/// Which view is there: Super+Alt+Up goes on from the windows to the apps, and Super+Alt+Down back. Closed afterwards.
fn is_open(desk: &Desk) -> bool {
    let before = desk.capture(1);
    close_overview(desk);
    before != desk.capture(1)
}

#[test]
fn each_gesture_does_what_the_settings_say() {
    let desk = Desk::start(&["640x480"]);
    let toml = "[gestures]\nthree-vertical = \"quick-settings\"\nthree-horizontal = \"close\"\nthree-pinch = \"apps\"\n\
                three-hold = \"calendar\"\nfour-horizontal = \"overview\"\nfour-pinch = \"overview\"\nfour-hold = \"lock\"";
    settings(&desk, toml);
    swipe(&desk, 3, (0., -200.));
    swipe(&desk, 3, (0., 200.));
    swipe(&desk, 3, (250., 0.));
    swipe(&desk, 3, (0., -100.));
    assert_eq!(done(&desk), ["quick-settings", "quick-settings", "close"], "the last one was not far enough");
    pinch(&desk, 3, &[0.9], false);
    pinch(&desk, 3, &[0.6], true);
    assert!(done(&desk).is_empty());
    pinch(&desk, 3, &[0.6], false);
    close_overview(&desk);
    hold(&desk, 3);
    hold(&desk, 4);
    assert_eq!(done(&desk), ["apps", "calendar", "lock"]);
    swipe(&desk, 4, (-200., 0.));
    assert!(is_open(&desk));
    pinch(&desk, 4, &[0.8, 0.65], false);
    assert!(is_open(&desk));
    pinch(&desk, 4, &[0.9], false);
    assert!(!is_open(&desk));
}

#[test]
fn the_distance_of_a_step_is_the_settings() {
    let desk = Desk::start(&["640x480"]);
    let opens = |distance: f64| {
        settings(&desk, &format!("[gestures]\ndistance = {distance}"));
        // 16 of them only say which way.
        swipe(&desk, 3, (0., -216.));
        is_open(&desk)
    };
    assert_eq!([0.5, 1., 1.25, 1.5, 2.].map(opens), [true, true, true, false, false]);
}

#[test]
fn what_has_no_action_is_the_apps_under_the_pointer() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (100., 100.), (100, 100), GREEN);
    let gestures: ZwpPointerGesturesV1 = app.bind();
    let swipes = gestures.get_swipe_gesture(&app.pointer, &app.handle, ());
    let pinches = gestures.get_pinch_gesture(&app.pointer, &app.handle, ());
    let holds = gestures.get_hold_gesture(&app.pointer, &app.handle, ());
    desk.control(&Command::Pointer { x: 150., y: 150. });
    app.sync();
    // Three fingers that swipe are the desktop's, and pinches and holds nobody's but the app's.
    swipe(&desk, 3, (0., -40.));
    pinch(&desk, 2, &[1.5], false);
    pinch(&desk, 3, &[0.5], false);
    hold(&desk, 3);
    app.sync();
    let names = |events: Vec<&str>| {
        events.iter().filter_map(|event| event.split(' ').next().map(ToString::to_string)).collect::<Vec<_>>()
    };
    assert!(app.told(&swipes).is_empty());
    assert_eq!(names(app.told(&pinches)), ["Begin", "Update", "End", "Begin", "Update", "End"]);
    assert_eq!(names(app.told(&holds)), ["Begin", "End"]);
    assert!(app.told(&pinches)[1].contains("scale: 1.5"), "{:?}", app.told(&pinches));
    app.forget();
    settings(&desk, "[gestures]\nthree-vertical = \"none\"\nthree-horizontal = \"none\"\nthree-pinch = \"close\"");
    swipe(&desk, 3, (0., -200.));
    pinch(&desk, 3, &[0.5], false);
    app.sync();
    assert_eq!(names(app.told(&swipes)).first().map(String::as_str), Some("Begin"));
    assert!(app.told(&pinches).is_empty());
}
