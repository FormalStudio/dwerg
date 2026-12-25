//! What comes between a hand and the window in it, or its border.

use dwerg_comp::control::{Command, Touch};
use dwerg_test::Desk;
use wayland_protocols::xdg::shell::client::xdg_toplevel::{ResizeEdge, XdgToplevel};

use super::{BLUE, ESCAPE, GREEN, LEFT, answer, app, asked, button, drag, grab, ms, pair, place, pointer, pull, seen};
use crate::windows::{
    client::{App, Window},
    window_at,
};

/// Escape, or the button comes up.
fn ends(desk: &Desk, escape: bool) {
    if escape {
        desk.control(&Command::Key { code: ESCAPE, pressed: true });
        desk.control(&Command::Key { code: ESCAPE, pressed: false });
    }
    button(desk, false);
}

#[test]
fn a_window_whose_display_goes_comes_home_in_the_hand() {
    for (carries, escape) in [(true, false), (true, true), (false, false), (false, true)] {
        let desk = Desk::start(&["1280x800", "1280x800"]);
        let mut app = app(&desk);
        let window = window_at(&desk, &mut app, "app", (1600., 300.), (300, 200), BLUE);
        if carries {
            grab(&desk, &mut app, &window, 1650., 320.);
            drag(&desk, 1750., 420.);
        } else {
            pull(&desk, &mut app, &window, (1898., 400.), ResizeEdge::Right);
            drag(&desk, 1998., 400.);
        }
        desk.control(&Command::Disconnect { output: 2 });
        let home = place(&desk, 1);
        desk.control(&Command::PointerBy { x: 20., y: 10. });
        desk.frame();
        let [left, top, width, height] = place(&desk, 1);
        let went = [left - home[0], top - home[1], width - home[2], height - home[3]];
        assert_eq!(went, if carries { [20., 10., 0., 0.] } else { [0., 0., 20., 0.] }, "the hand goes on with it");
        ends(&desk, escape);
        app.sync();
        answer(&mut app, &window, BLUE);
        let [left, top, width, height] = place(&desk, 1);
        // As far off the edge as the hand took it, and no further.
        assert!(
            left >= 0. && top >= 0. && left + width <= 1300. && top + height <= 800. && width >= 300.,
            "{carries} {escape}: {left} {top} {width} {height}"
        );
    }
}

#[test]
fn a_window_that_opened_maximized_has_the_hand_at_the_same_share_of_its_width() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let window = app.bare_window();
    window.toplevel.set_maximized();
    window.surface.commit();
    app.sync();
    answer(&mut app, &window, BLUE);
    grab(&desk, &mut app, &window, 1200., 10.);
    pointer(&desk, 1200., 100.);
    app.sync();
    assert_eq!(asked(&app, &window), (0, 0));
    app.ack(&window.xdg);
    app.paint(&window.surface, (400, 300), BLUE);
    window.surface.commit();
    app.sync();
    assert_eq!(place(&desk, 1), [825., 90., 400., 300.]);
    pointer(&desk, 1100., 200.);
    assert_eq!(place(&desk, 1), [725., 190., 400., 300.]);
    button(&desk, false);
    assert_eq!(place(&desk, 1), [725., 190., 400., 300.]);
}

#[test]
fn an_app_that_makes_its_window_large_takes_it_out_of_the_hand() {
    let states: [fn(&XdgToplevel); 2] = [XdgToplevel::set_maximized, |toplevel| toplevel.set_fullscreen(None)];
    for (state, carries) in states.into_iter().flat_map(|state| [(state, true), (state, false)]) {
        let desk = Desk::start(&["1280x800"]);
        let mut app = app(&desk);
        let window = window_at(&desk, &mut app, "app", (400., 300.), (300, 200), BLUE);
        if carries {
            grab(&desk, &mut app, &window, 450., 320.);
        } else {
            pull(&desk, &mut app, &window, (698., 400.), ResizeEdge::Right);
        }
        drag(&desk, 750., 420.);
        state(&window.toplevel);
        app.sync();
        assert_eq!((asked(&app, &window), place(&desk, 1)), ((1280, 800), [0., 0., 1280., 800.]));
        answer(&mut app, &window, BLUE);
        drag(&desk, 600., 500.);
        button(&desk, false);
        app.sync();
        assert_eq!((asked(&app, &window), place(&desk, 1)), ((1280, 800), [0., 0., 1280., 800.]));
    }
}

#[test]
fn the_edge_across_from_the_hand_stays_on_its_pixel_at_any_scale() {
    for scale in ["1.25", "1.5"] {
        let desk = Desk::start(&[&format!("1280x800*{scale}")]);
        let mut app = app(&desk);
        let window = window_at(&desk, &mut app, "app", (400., 200.), (300, 200), BLUE);
        let edge = |desk: &Desk| {
            let [left, _, width, _] = seen(desk, 0xe4);
            left + width
        };
        let still = edge(&desk);
        pull(&desk, &mut app, &window, (402., 300.), ResizeEdge::Left);
        for step in 1..8 {
            drag(&desk, 402. - f64::from(step), 300.);
            app.sync();
            assert_eq!(edge(&desk), still, "{scale}, not answered yet");
            answer(&mut app, &window, BLUE);
            assert_eq!(edge(&desk), still, "{scale}");
        }
    }
}

#[test]
fn a_border_moves_once_for_each_frame_to_where_the_hand_is_then() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (400., 300.), (300, 200), BLUE);
    pull(&desk, &mut app, &window, (698., 400.), ResizeEdge::Right);
    drag(&desk, 699., 400.);
    app.sync();
    answer(&mut app, &window, BLUE);
    app.forget();
    for step in 1..8 {
        pointer(&desk, 698. + 10. * f64::from(step), 400.);
    }
    app.sync();
    assert!(app.told(&window.toplevel).is_empty() && place(&desk, 1) == [400., 300., 301., 200.]);
    desk.frame();
    app.sync();
    let sizes = app.told(&window.toplevel).iter().filter(|told| told.starts_with("Configure {")).count();
    assert_eq!((sizes, asked(&app, &window)), (1, (370, 200)));
    // Letting go does not wait for one.
    answer(&mut app, &window, BLUE);
    pointer(&desk, 798., 400.);
    button(&desk, false);
    app.sync();
    assert_eq!(asked(&app, &window), (400, 200));
}

#[test]
fn a_hand_that_is_lost_leaves_the_window_where_it_was() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (100., 100.), (300, 200), BLUE);
    grab(&desk, &mut app, &window, 150., 120.);
    pointer(&desk, 250., 320.);
    assert_eq!(place(&desk, 1)[0], 200.);
    desk.control(&Command::ButtonLost { code: LEFT });
    assert_eq!(place(&desk, 1), [100., 100., 300., 200.]);
    pointer(&desk, 350., 320.);
    assert_eq!(place(&desk, 1)[0], 100.);

    // Another session gets the seat.
    grab(&desk, &mut app, &window, 150., 120.);
    pointer(&desk, 250., 320.);
    assert_eq!(place(&desk, 1)[0], 200.);
    desk.control(&Command::CloseDevices);
    assert_eq!(place(&desk, 1), [100., 100., 300., 200.]);
    button(&desk, false);

    let finger = |x: f64, y: f64| desk.touch(Touch::Down { finger: 1, x, y });
    finger(150., 120.);
    app.sync();
    window.toplevel._move(&app.seat, app.serial(&app.touch));
    app.sync();
    desk.touch(Touch::Move { finger: 1, x: 250., y: 320. });
    assert_eq!(place(&desk, 1)[0], 200.);
    desk.touch(Touch::Cancel);
    assert_eq!(place(&desk, 1), [100., 100., 300., 200.]);
    finger(150., 120.);
    desk.touch(Touch::Move { finger: 1, x: 250., y: 320. });
    assert_eq!(place(&desk, 1)[0], 100.);
}

#[test]
fn a_border_stops_at_the_sizes_that_the_app_can_have() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (400., 300.), (300, 200), BLUE);
    window.toplevel.set_min_size(200, 150);
    window.toplevel.set_max_size(500, 260);
    window.surface.commit();
    app.sync();
    pull(&desk, &mut app, &window, (402., 302.), ResizeEdge::TopLeft);
    drag(&desk, 102., 102.);
    app.sync();
    assert_eq!(asked(&app, &window), (500, 260));
    answer(&mut app, &window, BLUE);
    drag(&desk, 690., 490.);
    app.sync();
    assert_eq!(asked(&app, &window), (200, 150));
    button(&desk, false);
    answer(&mut app, &window, BLUE);
    assert_eq!(place(&desk, 1), [500., 350., 200., 150.]);
}

#[test]
fn a_size_that_comes_after_the_hand_has_let_go_keeps_the_other_sides() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (400., 300.), (300, 200), BLUE);
    pull(&desk, &mut app, &window, (402., 302.), ResizeEdge::TopLeft);
    pointer(&desk, 302., 202.);
    button(&desk, false);
    app.sync();
    assert_eq!(asked(&app, &window), (400, 300));
    desk.advance(ms(500));
    app.ack(&window.xdg);
    app.paint(&window.surface, (380, 280), BLUE);
    window.surface.commit();
    app.sync();
    assert_eq!(place(&desk, 1), [320., 220., 380., 280.]);
}

/// Where the left one of a pair ends and where the right one begins.
fn border(desk: &Desk) -> (u32, u32) {
    let ([left, _, width, _], [right, ..]) = (seen(desk, 0xe4), seen(desk, 0x7e));
    (left + width, right)
}

/// Two windows whose border was pulled by 100, and that have heard of it.
fn pulled(desk: &Desk) -> [(App, Window); 2] {
    let [(mut one, left), (mut two, right)] = pair(desk);
    pull(desk, &mut one, &left, (638., 400.), ResizeEdge::Right);
    drag(desk, 738., 400.);
    one.sync();
    two.sync();
    [(one, left), (two, right)]
}

#[test]
fn an_answer_counts_when_its_buffer_is_ready() {
    let desk = Desk::start(&["1280x800"]);
    let [(mut one, left), (mut two, right)] = pulled(&desk);
    desk.control(&Command::Ready { size: (740, 800), ready: false });
    answer(&mut one, &left, BLUE);
    answer(&mut two, &right, GREEN);
    assert_eq!(border(&desk), (640, 640));
    desk.control(&Command::Ready { size: (740, 800), ready: true });
    assert_eq!(border(&desk), (740, 740));
}

#[test]
fn a_picture_in_the_old_size_is_no_answer() {
    let desk = Desk::start(&["1280x800"]);
    let [(mut one, left), (mut two, right)] = pulled(&desk);
    one.paint(&left.surface, (640, 800), BLUE);
    left.surface.commit();
    one.sync();
    answer(&mut two, &right, GREEN);
    assert_eq!(border(&desk), (640, 640));
    answer(&mut one, &left, BLUE);
    assert_eq!(border(&desk), (740, 740));
}

#[test]
fn a_window_dropped_at_the_top_of_another_display_is_maximized_there() {
    let desk = Desk::start(&["1280x800", "1280x800"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (400., 300.), (300, 200), BLUE);
    super::carry(&desk, &mut app, &window, (450., 320.), (1900., 0.));
    assert_eq!((place(&desk, 1), asked(&app, &window)), ([1280., 0., 1280., 800.], (1280, 800)));
}

#[test]
fn a_window_dropped_before_it_has_a_size_comes_to_lie_where_the_hand_let_go() {
    for drops in [true, false] {
        let desk = Desk::start(&["1280x800"]);
        let mut app = app(&desk);
        let window = app.bare_window();
        window.toplevel.set_maximized();
        window.surface.commit();
        app.sync();
        answer(&mut app, &window, BLUE);
        desk.advance(ms(500));
        grab(&desk, &mut app, &window, 960., 400.);
        pointer(&desk, 960., 500.);
        if drops {
            button(&desk, false);
            pointer(&desk, 100., 100.);
        }
        app.sync();
        app.ack(&window.xdg);
        app.paint(&window.surface, (400, 300), BLUE);
        window.surface.commit();
        app.sync();
        // The hand was at three quarters of its width, and is on it, however low that was.
        assert_eq!(place(&desk, 1), [660., 201., 400., 300.]);
    }
}

#[test]
fn a_window_stays_in_the_hand_when_another_display_goes() {
    for (goes, from, to) in [(2, 1600., 400.), (1, 400., 1600.)] {
        let desk = Desk::start(&["1280x800", "1280x800"]);
        let mut app = app(&desk);
        let window = window_at(&desk, &mut app, "app", (from, 300.), (300, 200), BLUE);
        grab(&desk, &mut app, &window, from + 50., 320.);
        pointer(&desk, to, 320.);
        desk.control(&Command::Disconnect { output: goes });
        assert_eq!(place(&desk, 1), [to - 50., 300., 300., 200.]);
        desk.control(&Command::PointerBy { x: 20., y: 0. });
        assert_eq!(place(&desk, 1)[0], to - 30.);
        button(&desk, false);
        // The one that is left begins at 0 once nothing is held.
        assert_eq!(place(&desk, 1)[0], if goes == 1 { to - 30. - 1280. } else { to - 30. });
    }
}

#[test]
fn a_window_that_gets_a_state_by_a_key_is_out_of_the_hand() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (100., 100.), (300, 200), BLUE);
    grab(&desk, &mut app, &window, 150., 120.);
    pointer(&desk, 250., 220.);
    for (code, pressed) in [(125, true), (103, true), (103, false), (125, false)] {
        desk.control(&Command::Key { code, pressed });
    }
    assert_eq!(place(&desk, 1), [0., 0., 1280., 800.]);
    pointer(&desk, 350., 420.);
    button(&desk, false);
    assert_eq!(place(&desk, 1), [0., 0., 1280., 800.]);
}
