//! `fifo-v1`, `commit-timing-v1` and the tearing hint, and how often a client draws that nobody sees.

use std::time::Duration;

use dwerg_comp::control::Command;
use dwerg_test::Desk;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_protocols::wp::{
    commit_timing::v1::client::{
        wp_commit_timer_v1::WpCommitTimerV1, wp_commit_timing_manager_v1::WpCommitTimingManagerV1,
    },
    content_type::v1::client::{wp_content_type_manager_v1::WpContentTypeManagerV1, wp_content_type_v1::Type},
    fifo::v1::client::{wp_fifo_manager_v1::WpFifoManagerV1, wp_fifo_v1::WpFifoV1},
    tearing_control::v1::client::{
        wp_tearing_control_manager_v1::WpTearingControlManagerV1, wp_tearing_control_v1::PresentationHint,
    },
};

use super::{BLUE, GREEN, RED, window_at};
use crate::windows::{app, client::App, ms, rgba};

const SIZE: (i32, i32) = (100, 100);

fn fifo(app: &App, surface: &WlSurface) -> WpFifoV1 {
    app.bind::<WpFifoManagerV1>().get_fifo(surface, &app.handle, ())
}

fn timer(app: &App, surface: &WlSurface) -> WpCommitTimerV1 {
    app.bind::<WpCommitTimingManagerV1>().get_timer(surface, &app.handle, ())
}

fn set_time(timer: &WpCommitTimerV1, at: Duration) {
    timer.set_timestamp((at.as_secs() >> 32) as u32, at.as_secs() as u32, at.subsec_nanos());
}

fn now(desk: &Desk) -> Duration {
    Duration::from_nanos(desk.report().now)
}

/// Commits these pictures, each to have a refresh of its own.
fn queue(app: &mut App, surface: &WlSurface, fifo: &WpFifoV1, colors: &[u32]) {
    for color in colors {
        app.paint(surface, SIZE, *color);
        fifo.set_barrier();
        fifo.wait_barrier();
        surface.commit();
    }
    app.sync();
}

/// How many of a queue of commits were applied, by the frame callback that each of them asks for.
fn turns(desk: &Desk, app: &mut App, surface: &WlSurface, during: Duration) -> usize {
    let fifo = fifo(app, surface);
    let mut callbacks = Vec::new();
    let mut done = 0;
    let steps = during.as_millis() / 5;
    for _ in 0..steps {
        while callbacks.len() < done + 3 {
            callbacks.push(surface.frame(&app.handle, ()));
            queue(app, surface, &fifo, &[GREEN]);
        }
        desk.advance(ms(5));
        app.sync();
        done = callbacks.iter().filter(|callback| !app.told(*callback).is_empty()).count();
    }
    fifo.destroy();
    // The rest of the queue, so that a count after this one begins with nothing.
    desk.advance(ms(100));
    app.sync();
    done
}

#[test]
fn each_commit_of_a_fifo_is_seen_for_one_refresh() {
    let desk = Desk::start(&["640x480@60"]);
    let (mut app, mut other) = (app(&desk), app(&desk));
    let window = window_at(&desk, &mut app, (100., 100.), SIZE, BLUE);
    let beside = window_at(&desk, &mut other, (300., 100.), SIZE, BLUE);
    desk.frame();
    let fifo = fifo(&app, &window.surface);
    queue(&mut app, &window.surface, &fifo, &[RED, GREEN, BLUE, RED]);
    other.paint(&beside.surface, SIZE, GREEN);
    beside.surface.commit();
    other.sync();

    let mut seen = Vec::new();
    for _ in 0..6 {
        desk.advance(Duration::from_nanos(16_666_666));
        let picture = desk.capture(1);
        seen.push(picture.at(150, 150));
        assert_eq!(picture.at(350, 150), rgba(GREEN), "another app does not wait");
    }
    seen.dedup();
    let end = seen.split_off(seen.len() - 4);
    assert_eq!(end, [RED, GREEN, BLUE, RED].map(rgba));
}

#[test]
fn a_hidden_client_with_a_fifo_barrier_keeps_going() {
    let desk = Desk::start(&["640x480@60"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, (100., 100.), SIZE, BLUE);
    desk.frame();
    let seen = turns(&desk, &mut app, &window.surface, ms(500));
    assert!((28..=31).contains(&seen), "{seen} at 60 a second");
    window.toplevel.set_minimized();
    app.sync();
    desk.frame();
    let hidden = turns(&desk, &mut app, &window.surface, ms(3500));
    assert!((3..=5).contains(&hidden), "{hidden} at one a second");
}

#[test]
fn a_fifo_goes_on_when_its_display_goes_off() {
    let desk = Desk::start(&["640x480@60"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, (100., 100.), SIZE, BLUE);
    desk.advance(ms(100));
    assert!(turns(&desk, &mut app, &window.surface, ms(500)) > 20);
    desk.control(&Command::Power { output: 1, on: false });
    assert!(turns(&desk, &mut app, &window.surface, ms(3000)) >= 2, "it waits for a refresh that does not come");
}

#[test]
fn a_hidden_game_goes_on_for_thirty_seconds_and_then_ten_times_a_second() {
    let desk = Desk::start(&["640x480@60"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, (100., 100.), SIZE, BLUE);
    let kind = app.bind::<WpContentTypeManagerV1>().get_surface_content_type(&window.surface, &app.handle, ());
    kind.set_content_type(Type::Game);
    window.surface.commit();
    app.sync();
    assert_eq!(desk.report().games.len(), 1);
    window.toplevel.set_minimized();
    app.sync();
    desk.frame();
    let first = turns(&desk, &mut app, &window.surface, ms(500));
    assert!((27..=32).contains(&first), "{first} at 60 a second");
    desk.advance(ms(30_000));
    app.sync();
    let later = turns(&desk, &mut app, &window.surface, ms(1000));
    assert!((9..=12).contains(&later), "{later} at ten a second");
}

#[test]
fn a_surface_without_a_window_is_not_held_for_ever() {
    let desk = Desk::start(&["640x480@60"]);
    let mut app = app(&desk);
    let surface = app.surface();
    let done = turns(&desk, &mut app, &surface, ms(3500));
    assert!((3..=5).contains(&done), "{done}");
}

#[test]
fn a_commit_with_a_time_is_seen_at_the_first_refresh_that_is_not_before_it() {
    for rate in ["640x480@60", "640x480@60+vrr"] {
        let desk = Desk::start(&[rate]);
        let mut app = app(&desk);
        let window = window_at(&desk, &mut app, (100., 100.), SIZE, BLUE);
        let timer = timer(&app, &window.surface);
        for (wait, color) in [(ms(90), RED), (ms(41), GREEN), (ms(3000), BLUE)] {
            desk.frame();
            desk.control(&Command::Reset);
            let at = now(&desk) + wait;
            set_time(&timer, at);
            app.paint(&window.surface, SIZE, color);
            window.surface.commit();
            app.sync();
            desk.advance(wait + ms(40));
            let frames = desk.report().frames;
            let shown: Vec<_> = frames.iter().filter(|frame| frame.changed).collect();
            assert_eq!(shown.len(), 1, "{rate}: {frames:?}");
            let late = Duration::from_nanos(shown[0].shown_at).checked_sub(at).expect("before its time");
            assert!(late < Duration::from_nanos(16_700_000), "{rate}: {late:?}");
            assert!(frames.len() <= 5, "{rate}: it is not looked at in every refresh meanwhile: {}", frames.len());
            assert_eq!(desk.capture(1).at(150, 150), rgba(color));
        }
    }
}

#[test]
fn a_time_far_away_costs_its_client_only() {
    let mut desk = Desk::start(&["640x480@60"]);
    let (mut far, mut other) = (app(&desk), app(&desk));
    let window = window_at(&desk, &mut far, (100., 100.), SIZE, BLUE);
    let beside = window_at(&desk, &mut other, (300., 100.), SIZE, BLUE);
    let timer = timer(&far, &window.surface);
    timer.set_timestamp(u32::MAX, u32::MAX, 999_999_999);
    window.surface.commit();
    timer.set_timestamp(i32::MAX as u32, u32::MAX, 999_999_999);
    far.paint(&window.surface, SIZE, RED);
    window.surface.commit();
    far.sync();
    other.paint(&beside.surface, SIZE, GREEN);
    beside.surface.commit();
    other.sync();
    desk.frame();
    let picture = desk.capture(1);
    assert_eq!([picture.at(150, 150), picture.at(350, 150)], [BLUE, GREEN].map(rgba));
    window.toplevel.destroy();
    window.xdg.destroy();
    window.surface.destroy();
    far.sync();
    desk.frame();
    assert_eq!(desk.capture(1).at(350, 150), rgba(GREEN));
    assert!(desk.is_alive());
}

#[test]
fn a_hidden_client_is_let_go_when_its_time_has_come() {
    let desk = Desk::start(&["640x480@60"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, (100., 100.), SIZE, BLUE);
    let timer = timer(&app, &window.surface);
    window.toplevel.set_minimized();
    app.sync();
    desk.frame();
    set_time(&timer, now(&desk) + ms(200));
    let buffer = app.buffer(SIZE, |_, _| RED);
    window.surface.attach(Some(&buffer), 0, 0);
    window.toplevel.set_title("in the commit".into());
    let applied = window.surface.frame(&app.handle, ());
    window.surface.commit();
    desk.advance(ms(150));
    app.sync();
    assert!(app.told(&applied).is_empty());
    desk.advance(ms(1100));
    app.sync();
    assert_eq!(app.told(&applied).len(), 1, "its callback comes a second after it counts");
}

#[test]
fn the_tearing_hint_is_kept_and_goes_with_its_object() {
    let desk = Desk::start(&["640x480@60"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, (100., 100.), SIZE, BLUE);
    let manager = app.bind::<WpTearingControlManagerV1>();
    let control = manager.get_tearing_control(&window.surface, &app.handle, ());
    let mut step = |act: &dyn Fn()| {
        act();
        app.sync();
        desk.report().tearing.len()
    };
    assert_eq!(step(&|| control.set_presentation_hint(PresentationHint::Async)), 0, "not before a commit");
    assert_eq!(step(&|| window.surface.commit()), 1);
    assert_eq!(step(&|| control.destroy()), 1);
    assert_eq!(step(&|| window.surface.commit()), 0);
    manager.get_tearing_control(&window.surface, &app.handle, ());
    app.sync();
    manager.get_tearing_control(&window.surface, &app.handle, ());
    assert_eq!(app.error(), ("wp_tearing_control_manager_v1".into(), 0));
}

/// They are part of no commit that waits before their parent has one.
#[test]
fn a_subsurface_that_never_stops_asking_for_a_time_ends_its_client() {
    let mut desk = Desk::start(&["640x480"]);
    let (mut bad, mut good) = (app(&desk), app(&desk));
    let window = window_at(&desk, &mut bad, (100., 100.), SIZE, BLUE);
    let child = bad.surface();
    bad.subcompositor.get_subsurface(&child, &window.surface, &bad.handle, ());
    let timer = timer(&bad, &child);
    let later = now(&desk) + Duration::from_secs(1000);
    let ask = |times: u32| {
        for _ in 0..times {
            set_time(&timer, later);
            child.commit();
        }
    };
    ask(900);
    bad.sync();
    ask(200);
    assert!(bad.is_dead());
    good.sync();
    assert!(desk.is_alive());
}
