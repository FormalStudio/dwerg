//! A window that the arrow keys move or pull at an edge: it keeps a rectangle of its own, and the pointer only shows where
//! that is.

use dwerg_comp::control::{Command, Pinch, Swipe};
use dwerg_test::Desk;

use super::{ESCAPE, acts::*, button, pair, place, pointer, seen};
use crate::windows::{
    BLUE, LEFT as BUTTON, app, click,
    client::{App, Window},
    ms, window_at,
};

const SUPER: u32 = 125;
const VOLUME_UP: u32 = 115;

fn times(desk: &Desk, count: usize, code: u32) {
    (0..count).for_each(|_| keys(desk, &[code]));
}

fn moves_by(desk: &Desk, x: f64, y: f64) {
    desk.control(&Command::PointerBy { x, y });
}

/// Answers each size that a window is asked for, until there is no other one.
fn settles(desk: &Desk, app: &mut App, window: &Window) {
    for _ in 0..5 {
        desk.frame();
        app.sync();
        if app.last(&window.toplevel, "Configure ").is_none() {
            return;
        }
        answer(desk, app, window, BLUE);
        app.forget();
    }
    panic!("it is asked for sizes without an end");
}

fn is_plain(desk: &Desk) -> bool {
    place(desk, 1)[2..] == [400., 200.]
}

#[test]
fn an_edge_at_or_past_that_of_the_display_goes_on_from_where_it_is() {
    let cases = [
        ((880., 100.), RIGHT, [880., 100., 410., 200.]),
        ((1100., 100.), RIGHT, [1100., 100., 410., 200.]),
        ((100., 700.), DOWN, [100., 700., 400., 210.]),
    ];
    for (at, side, larger) in cases {
        let desk = Desk::start(&["1280x800"]);
        let mut app = app(&desk);
        let window = window_at(&desk, &mut app, "app", at, (400, 200), BLUE);
        app.forget();
        keys(&desk, &[ALT, F8]);
        keys(&desk, &[side]);
        desk.frame();
        assert_eq!(place(&desk, 1), [at.0, at.1, 400., 200.], "the first one says which edge");
        keys(&desk, &[side]);
        settles(&desk, &mut app, &window);
        assert_eq!(place(&desk, 1), larger);
        // The pointer of the user goes on from there as well.
        let (x, y) = if side == RIGHT { (-30., 0.) } else { (0., -30.) };
        moves_by(&desk, x, y);
        settles(&desk, &mut app, &window);
        let [left, top, width, height] = larger;
        assert_eq!(place(&desk, 1), [left, top, width + x, height + y]);
        keys(&desk, &[ESCAPE]);
        settles(&desk, &mut app, &window);
        assert_eq!(place(&desk, 1), [at.0, at.1, 400., 200.]);
    }
}

#[test]
fn the_steps_before_a_second_direction_count_however_slow_the_app_is() {
    for slow in [false, true] {
        let desk = Desk::start(&["1280x800"]);
        let mut app = app(&desk);
        let window = window_at(&desk, &mut app, "app", (100., 100.), (400, 200), BLUE);
        app.forget();
        keys(&desk, &[ALT, F8]);
        keys(&desk, &[RIGHT]);
        for _ in 0..5 {
            keys(&desk, &[RIGHT]);
            if slow { desk.frame() } else { settles(&desk, &mut app, &window) }
        }
        times(&desk, 3, DOWN);
        keys(&desk, &[ENTER]);
        settles(&desk, &mut app, &window);
        assert_eq!(place(&desk, 1), [100., 100., 450., 220.], "slow: {slow}");
    }
}

#[test]
fn escape_takes_back_both_directions_of_a_slow_app() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (100., 100.), (400, 200), BLUE);
    app.forget();
    keys(&desk, &[ALT, F8]);
    times(&desk, 4, LEFT);
    times(&desk, 4, UP);
    keys(&desk, &[ESCAPE]);
    settles(&desk, &mut app, &window);
    assert_eq!(place(&desk, 1), [100., 100., 400., 200.]);
}

#[test]
fn a_step_past_a_limit_is_not_counted() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (100., 25.), (400, 200), BLUE);
    app.forget();
    window.toplevel.set_min_size(375, 100);
    window.surface.commit();
    app.sync();
    keys(&desk, &[ALT, F8]);
    keys(&desk, &[RIGHT]);
    times(&desk, 6, LEFT);
    keys(&desk, &[RIGHT]);
    settles(&desk, &mut app, &window);
    assert_eq!(place(&desk, 1), [100., 25., 385., 200.], "back from the least width with the first step");
    keys(&desk, &[ESCAPE]);
    settles(&desk, &mut app, &window);

    keys(&desk, &[ALT, F7]);
    times(&desk, 6, UP);
    assert_eq!(place(&desk, 1), [100., 0., 400., 200.]);
    keys(&desk, &[DOWN]);
    assert_eq!(place(&desk, 1), [100., 10., 400., 200.]);
    keys(&desk, &[ENTER]);
}

#[test]
fn the_border_between_two_windows_stops_where_the_other_has_its_least_size() {
    let desk = Desk::start(&["1280x800"]);
    let [(mut one, left), (mut two, right)] = pair(&desk);
    click(&desk, 100., 400.);
    right.toplevel.set_min_size(615, 0);
    right.surface.commit();
    two.sync();
    one.sync();
    one.forget();
    two.forget();
    keys(&desk, &[ALT, F8]);
    keys(&desk, &[RIGHT]);
    times(&desk, 5, RIGHT);
    keys(&desk, &[LEFT]);
    keys(&desk, &[ENTER]);
    for _ in 0..3 {
        settles(&desk, &mut one, &left);
        settles(&desk, &mut two, &right);
    }
    assert_eq!((place(&desk, 1)[2], place(&desk, 2)[0]), (655., 655.));
}

#[test]
fn no_edge_takes_a_window_from_the_keys() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (400., 100.), (400, 200), BLUE);
    keys(&desk, &[ALT, F7]);
    times(&desk, 20, UP);
    keys(&desk, &[ENTER]);
    assert_eq!(place(&desk, 1), [400., 0., 400., 200.], "it is not maximized");
    keys(&desk, &[ALT, F7]);
    times(&desk, 70, LEFT);
    assert_eq!(place(&desk, 1), [-200., 0., 400., 200.], "its middle stays on the display");
    keys(&desk, &[ENTER]);
    assert!(is_plain(&desk));
    keys(&desk, &[ALT, F7]);
    pointer(&desk, 1279., 400.);
    keys(&desk, &[ENTER]);
    assert!(is_plain(&desk), "nor when the pointer has gone there with it");
}

#[test]
fn a_window_whose_middle_is_off_the_displays_moves_from_there() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (1100., 100.), (400, 200), BLUE);
    keys(&desk, &[ALT, F7]);
    keys(&desk, &[RIGHT]);
    assert_eq!(place(&desk, 1)[0], 1100.);
    keys(&desk, &[LEFT]);
    keys(&desk, &[DOWN]);
    assert_eq!(place(&desk, 1), [1090., 110., 400., 200.]);
    keys(&desk, &[SPACE]);
    keys(&desk, &[LEFT]);
    assert_eq!(place(&desk, 1), [1090., 110., 400., 200.], "space lets go of it, there");
}

#[test]
fn steps_are_the_same_on_a_display_with_a_scale() {
    // 1024 by 640.
    let desk = Desk::start(&["1280x800*1.25"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (624., 100.), (400, 200), BLUE);
    app.forget();
    keys(&desk, &[ALT, F8]);
    times(&desk, 2, RIGHT);
    times(&desk, 2, DOWN);
    keys(&desk, &[ENTER]);
    settles(&desk, &mut app, &window);
    assert_eq!(place(&desk, 1), [624., 100., 410., 210.]);
    keys(&desk, &[ALT, F7]);
    times(&desk, 3, LEFT);
    keys(&desk, &[CTRL, LEFT]);
    keys(&desk, &[ENTER]);
    assert_eq!(place(&desk, 1), [593., 100., 410., 210.]);
    let [left, _, _, _] = seen(&desk, 0xe4);
    assert!((741..=742).contains(&left), "{left}");
}

#[test]
fn a_display_that_goes_leaves_the_window_with_the_keys() {
    for (resizes, escape) in [(false, false), (false, true), (true, false), (true, true)] {
        let desk = Desk::start(&["1280x800", "1280x800"]);
        let mut app = app(&desk);
        // Its right edge is that of the display.
        let window = window_at(&desk, &mut app, "app", (2160., 300.), (400, 200), BLUE);
        app.forget();
        keys(&desk, &[ALT, if resizes { F8 } else { F7 }]);
        keys(&desk, &[RIGHT]);
        keys(&desk, &[LEFT]);
        desk.frame();
        desk.control(&Command::Disconnect { output: 2 });
        let home = place(&desk, 1);
        keys(&desk, &[LEFT]);
        settles(&desk, &mut app, &window);
        let [left, top, width, height] = place(&desk, 1);
        let went = [left - home[0], top - home[1], width - home[2], height - home[3]];
        assert_eq!(went, if resizes { [0., 0., -10., 0.] } else { [-10., 0., 0., 0.] });
        keys(&desk, &[if escape { ESCAPE } else { ENTER }]);
        settles(&desk, &mut app, &window);
        let [left, _, width, height] = place(&desk, 1);
        assert!(left < 1280. && height == 200., "{resizes} {escape}: {left}");
        assert_eq!(width, if resizes && !escape { 380. } else { 400. }, "{resizes} {escape}");
    }
}

#[test]
fn only_what_works_over_everything_is_done_meanwhile() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (400., 300.), (400, 200), BLUE);
    keys(&desk, &[ALT, F7]);
    app.sync();
    app.forget();
    desk.control(&Command::Reset);
    keys(&desk, &[SUPER]);
    keys(&desk, &[SUPER, 17]);
    desk.control(&Command::Pinch(Pinch::Begin { fingers: 4 }));
    desk.control(&Command::Pinch(Pinch::Move { scale: 0.4 }));
    desk.control(&Command::Pinch(Pinch::End { cancelled: false }));
    desk.swipe(Swipe::Begin { fingers: 3 });
    desk.swipe_by((0., -300.), ms(160));
    desk.swipe(Swipe::End { cancelled: false });
    desk.advance(ms(1000));
    let at = place(&desk, 1);
    assert_eq!(at, [400., 300., 400., 200.]);
    assert_eq!(seen(&desk, 0xe4), [400, 300, 400, 200], "the overview has not opened");
    pointer(&desk, 0., 0.);
    for _ in 0..30 {
        moves_by(&desk, -10., -2.);
        desk.advance(ms(8));
    }
    assert!(desk.report().actions.is_empty(), "{:?}", desk.report().actions);
    keys(&desk, &[VOLUME_UP]);
    assert_eq!(desk.report().actions, ["volume-up"]);
    app.sync();
    assert!(!app.told(&app.keyboard).iter().any(|event| event.starts_with("Key ")), "the app hears of none");
    let before = place(&desk, 1);
    keys(&desk, &[RIGHT]);
    assert_eq!(place(&desk, 1)[0], before[0] + 10., "the keys still have it");
    keys(&desk, &[ENTER]);
    desk.control(&Command::Reset);
    keys(&desk, &[SUPER]);
    assert_eq!(desk.report().actions, ["overview"]);
}

#[test]
fn a_button_that_an_app_holds_is_taken_from_it() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (100., 100.), (400, 200), BLUE);
    pointer(&desk, 150., 150.);
    button(&desk, true);
    app.sync();
    app.forget();
    keys(&desk, &[ALT, F7]);
    app.sync();
    assert!(app.told(&app.pointer).iter().any(|event| event.starts_with("Leave")), "{:?}", app.told(&app.pointer));
    app.forget();
    pointer(&desk, 350., 250.);
    desk.control(&Command::Button { code: BUTTON, pressed: false });
    app.sync();
    assert!(app.told(&app.pointer).is_empty(), "{:?}", app.told(&app.pointer));
    keys(&desk, &[RIGHT]);
    assert_eq!(place(&desk, 1), [160., 150., 400., 200.], "the keys still have it");
}
