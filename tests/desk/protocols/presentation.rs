//! When an app's picture was seen.

use dwerg_comp::control::Command;
use dwerg_test::Desk;
use wayland_protocols::wp::presentation_time::client::wp_presentation::WpPresentation;

use crate::windows::{BLUE, GREEN, app, ms, window_at};

#[test]
fn an_app_hears_when_each_of_its_pictures_was_seen_or_that_it_never_was() {
    let desk = Desk::start(&["640x480@100"]);
    let mut app = app(&desk);
    let times: WpPresentation = app.bind();
    app.sync();
    assert_eq!(app.last(&times, "ClockId"), Some("ClockId { clk_id: 1 }"), "CLOCK_MONOTONIC");
    let window = window_at(&desk, &mut app, "app", (0., 0.), (100, 100), BLUE);
    desk.advance(ms(30));
    let late = times.feedback(&window.surface, &app.handle, ());
    app.paint(&window.surface, (100, 100), GREEN);
    window.surface.commit();
    let seen = times.feedback(&window.surface, &app.handle, ());
    app.paint(&window.surface, (100, 100), BLUE);
    window.surface.commit();
    app.sync();
    assert_eq!(app.told(&late), ["Discarded"], "another one came before the frame");
    assert!(app.told(&seen).is_empty());
    desk.advance(ms(30));
    app.sync();
    let presented = app.last(&seen, "Presented").unwrap();
    assert!(app.told(&seen)[0].starts_with("SyncOutput"));
    assert!(presented.contains("refresh: 10000000"), "{presented}");
    assert!(presented.contains("Vsync"), "{presented}");
    let nanoseconds = presented.split("tv_nsec: ").nth(1).unwrap().split(',').next().unwrap();
    assert_eq!(nanoseconds.parse::<u64>().unwrap() % 10_000_000, 0, "a refresh of the output");

    // The picture is the same, so there is no frame to be seen in.
    let hidden = times.feedback(&window.surface, &app.handle, ());
    window.toplevel.set_minimized();
    window.surface.commit();
    app.sync();
    desk.advance(ms(30));
    app.sync();
    assert!(app.told(&hidden).is_empty(), "it waits until it is seen");
}

#[test]
fn a_picture_whose_display_goes_off_before_it_was_seen_is_said_to_be_lost() {
    let desk = Desk::start(&["640x480@10"]);
    let mut app = app(&desk);
    let times: WpPresentation = app.bind();
    let window = window_at(&desk, &mut app, "app", (0., 0.), (100, 100), BLUE);
    desk.advance(ms(300));
    desk.control(&Command::Reset);
    let picture = times.feedback(&window.surface, &app.handle, ());
    app.paint(&window.surface, (100, 100), GREEN);
    window.surface.commit();
    app.sync();
    while desk.report().frames.is_empty() {
        desk.advance(ms(1));
    }
    desk.control(&Command::Power { output: 1, on: false });
    app.sync();
    assert_eq!(app.told(&picture), ["Discarded"]);
}
