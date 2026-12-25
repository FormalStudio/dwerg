//! When an app's picture was seen.

use dwerg_comp::control::Command;
use dwerg_test::Desk;
use wayland_protocols::wp::presentation_time::client::wp_presentation::WpPresentation;

use crate::windows::{BLUE, GREEN, app, ms, rgba, window_at};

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

/// The display shows it already.
#[test]
fn an_app_hears_of_a_picture_without_a_difference_within_a_refresh_and_nothing_is_drawn() {
    let desk = Desk::start(&["640x480@100"]);
    let mut app = app(&desk);
    let times: WpPresentation = app.bind();
    let window = window_at(&desk, &mut app, "app", (0., 0.), (100, 100), BLUE);
    let sequence =
        |event: &str| event.split("seq_lo: ").nth(1).unwrap().split([',', ' ']).next().unwrap().parse::<u32>();
    let first = times.feedback(&window.surface, &app.handle, ());
    window.surface.commit();
    app.sync();
    desk.advance(ms(500));
    app.sync();
    let mut last = sequence(app.last(&first, "Presented").unwrap()).unwrap();
    for with_buffer in [false, true] {
        let same = times.feedback(&window.surface, &app.handle, ());
        let cost = desk.cost(|| {
            if with_buffer {
                window.surface.attach(Some(&app.buffer((100, 100), |_, _| BLUE)), 0, 0);
            }
            window.surface.commit();
            app.sync();
            desk.advance(ms(21));
        });
        app.sync();
        let presented = app.last(&same, "Presented").unwrap_or_else(|| panic!("with a buffer: {with_buffer}"));
        let now = sequence(presented).unwrap();
        assert!(now > last, "{now} after {last}");
        last = now;
        assert_eq!((cost.damaged(), cost.frames.iter().map(|frame| frame.passes).sum::<u64>()), (0, 0));
    }
}

/// A display can go on with an older frame for a while.
#[test]
fn a_picture_that_is_held_back_is_not_said_to_be_seen() {
    let desk = Desk::start(&["640x480@100+holds=40x1"]);
    let mut app = app(&desk);
    let times: WpPresentation = app.bind();
    let window = window_at(&desk, &mut app, "app", (0., 0.), (100, 100), BLUE);
    desk.advance(ms(500));
    let (mut held, mut seen) = (0, 0);
    for step in 0..60 {
        let color = if step % 2 == 0 { GREEN } else { BLUE };
        let picture = times.feedback(&window.surface, &app.handle, ());
        app.paint(&window.surface, (100, 100), color);
        window.surface.commit();
        app.sync();
        desk.advance(ms(21));
        app.sync();
        let shown = desk.capture(1).at(50, 50) == rgba(color);
        assert_eq!(app.last(&picture, "Presented").is_some(), shown, "step {step}");
        *(if shown { &mut seen } else { &mut held }) += 1;
    }
    assert_eq!((held, seen), (1, 59));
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
