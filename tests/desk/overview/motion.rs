//! That nothing jumps, read from where each frame has each window at the time that it shows.

use std::collections::BTreeMap;

use dwerg_comp::control::Frame;
use wayland_client::Proxy;

use super::*;
use crate::windows::{app, client::Window, rgba};

/// As much as the springs do to a window, in pixels per second each second: on the way to its preview, and on the way across
/// the whole output when a switch turns round.
const HASTE: f64 = 200_000.;
const ACROSS: f64 = 600_000.;

/// Where a window is: the time in seconds, then x, y, width and height.
type Path = Vec<(f64, [f64; 4])>;

fn paths(frames: &[Frame]) -> BTreeMap<u32, Path> {
    let mut paths = BTreeMap::<_, Path>::new();
    for frame in frames {
        for (window, place) in &frame.places {
            paths.entry(*window).or_default().push((frame.shown_at as f64 / 1e9, *place));
        }
    }
    paths
}

/// Ends the test when a corner of a window is not where it was heading, but for the first step from rest, which is at full
/// speed by its curve, and for a pixel: both edges go to whole ones at rest, and a new place
/// of rest is rounded another way.
fn is_smooth(rate: u32, haste: f64, frames: &[Frame], but: Option<u32>) {
    let mut paths = paths(frames);
    paths.retain(|window, _| Some(*window) != but);
    assert!(!paths.is_empty());
    for (window, path) in paths {
        let corners = |at: [f64; 4]| [at[0], at[1], at[0] + at[2], at[1] + at[3]];
        for side in 0..4 {
            let mut before = None;
            for two in path.windows(2) {
                let ((from, a), (to, b)) = (two[0], two[1]);
                // It was out of the picture between them, or nothing was drawn since nothing moved.
                if to - from > 1.5 / f64::from(rate) {
                    before = None;
                    continue;
                }
                let speed = (corners(b)[side] - corners(a)[side]) / (to - from);
                if let Some(before) = before.filter(|before: &f64| before.abs() > 1.) {
                    let most = haste * (to - from) + 1. / (to - from);
                    assert!(
                        (speed - before).abs() < most,
                        "side {side} of window {window} at {rate} Hz and {to:.4} s: from {before:.0} to {speed:.0} pixels a second"
                    );
                }
                before = Some(speed);
            }
        }
    }
}

/// Three windows on an output with this rate.
fn three(rate: u32) -> (Desk, App, [Window; 3]) {
    let desk = Desk::start(&[&format!("480x300@{rate}")]);
    let mut app = app(&desk);
    let windows =
        [((200, 150), RED), ((150, 110), GREEN), ((100, 130), BLUE)].map(|(size, color)| app.window(size, color));
    rest(&desk);
    (desk, app, windows)
}

/// A test at 60 and at 144 Hz, and at 1000, which no display has: a jump of two pixels is two thousand pixels a second in it,
/// and nothing here gets as much faster than that from one frame to the next.
macro_rules! smooth {
    ($(#[$about:meta])* $name:ident, $haste:expr, $but:expr, $run:expr) => {
        $(#[$about])*
        mod $name {
            use super::*;

            fn at(rate: u32) {
                let (desk, mut app, windows) = three(rate);
                let run: fn(&Desk, &mut App, [Window; 3]) = $run;
                let cost = desk.cost(|| run(&desk, &mut app, windows));
                is_smooth(rate, $haste, &cost.frames, $but);
            }

            #[test]
            fn at_60_hz() {
                at(60);
            }

            #[test]
            fn at_144_hz() {
                at(144);
            }

            #[test]
            fn at_1000_hz() {
                at(1000);
            }
        }
    };
}

smooth!(no_key_makes_a_window_jump_whenever_it_comes, HASTE, None, |desk, _, _| {
    tap(desk);
    desk.advance(ms(120));
    // On to the apps before the windows are there, and back.
    tap(desk);
    desk.advance(ms(90));
    view(desk, 0);
    desk.advance(ms(70));
    tap(desk);
    desk.advance(ms(30));
    view(desk, 0);
    desk.advance(ms(50));
    view(desk, 2);
    desk.advance(ms(140));
    view(desk, 1);
    rest(desk);
    view(desk, 0);
    rest(desk);
});

/// The fingers stand still first, and so do the windows, which is what catching them is. After that they move by the
/// fingers' events, of which there are 125 in a second.
#[test]
fn no_finger_makes_a_window_jump_when_it_catches_it_or_lets_go() {
    let (desk, _app, _) = three(1000);
    let catch = |after: u64| {
        view(&desk, 1);
        rest(&desk);
        view(&desk, 0);
        desk.advance(ms(after));
        let caught = desk.cost(|| {
            fingers(&desk);
            // They have to go this far before it is known which way.
            desk.swipe_by((0., -16.), ms(8));
            desk.advance(ms(30));
        });
        let still: Vec<_> = caught.frames.iter().filter(|frame| frame.changed).collect();
        assert!(still.len() < 12, "they do not stand still: {}", still.len());
        let let_go = desk.cost(|| {
            lift(&desk);
            rest(&desk);
        });
        is_smooth(1000, HASTE, &let_go.frames, None);
        let (last, first) = (still.last().unwrap(), let_go.frames.first().unwrap());
        for ((window, a), (_, b)) in last.places.iter().zip(&first.places) {
            assert!(a.iter().zip(b).all(|(a, b)| (a - b).abs() < 5.), "window {window} from {a:?} to {b:?}");
        }
    };
    [20, 60, 110, 180].into_iter().for_each(catch);
}

// The second one has another shape from one frame to the next, which is its own doing.
smooth!(a_window_that_comes_goes_or_grows_lets_the_others_glide, HASTE, Some(2), |desk, app, [first, second, _]| {
    view(desk, 1);
    desk.advance(ms(150));
    first.toplevel.destroy();
    first.xdg.destroy();
    first.surface.destroy();
    app.sync();
    desk.advance(ms(60));
    app.window((250, 100), RED);
    desk.advance(ms(70));
    app.paint(&second.surface, (100, 200), GREEN);
    second.surface.commit();
    app.sync();
    rest(desk);
    view(desk, 0);
    desk.advance(ms(60));
    app.paint(&second.surface, (150, 110), GREEN);
    second.surface.commit();
    app.sync();
    desk.advance(ms(20));
    view(desk, 1);
    rest(desk);
});

smooth!(a_switch_that_comes_during_another_one_is_smooth, ACROSS, None, |desk, _, _| {
    for (code, wait) in [(TWO, 90), (TWO - 1, 60), (TWO, 40), (TWO - 1, 400)] {
        key(desk, SUPER, true);
        key(desk, code, true);
        key(desk, code, false);
        key(desk, SUPER, false);
        desk.advance(ms(wait));
    }
    // And while the overview opens.
    tap(desk);
    desk.advance(ms(70));
    key(desk, SUPER, true);
    key(desk, TWO, true);
    key(desk, TWO, false);
    key(desk, SUPER, false);
    desk.advance(ms(90));
    view(desk, 0);
    rest(desk);
});

/// At the rates that displays have, since the windows move by the fingers' events, of which there are 125 in a second.
#[test]
fn fingers_that_turn_round_during_the_opening_are_followed_without_a_jump() {
    for rate in [60, 144] {
        let (desk, _app, _) = three(rate);
        let cost = desk.cost(|| {
            tap(&desk);
            desk.advance(ms(70));
            fingers(&desk);
            desk.swipe_by((-160., 0.), ms(80));
            desk.swipe_by((60., 0.), ms(48));
            lift(&desk);
            rest(&desk);
            tap(&desk);
            rest(&desk);
        });
        is_smooth(rate, ACROSS, &cost.frames, None);
    }
}

/// A preview is the same picture, drawn smaller.
#[test]
fn a_window_in_the_overview_is_not_configured() {
    let (desk, mut app, windows) = three(60);
    app.sync();
    app.forget();
    for to in [1, 2, 0] {
        view(&desk, to);
        rest(&desk);
    }
    app.sync();
    for window in windows {
        let told = [app.told(&window.xdg), app.told(&window.toplevel)].concat();
        assert!(told.is_empty(), "{:?}: {told:?}", window.surface.id());
    }
}

/// The windows of an output that goes come to one where none of them was.
#[test]
fn windows_of_an_output_that_goes_grow_on_another_one() {
    let desk = Desk::start(&["1280x800", "1280x800"]);
    let mut app = app(&desk);
    point(&desk, 1900., 300.);
    app.window((600, 400), GREEN);
    view(&desk, 1);
    rest(&desk);
    desk.control(&Command::Disconnect { output: 2 });
    let mut widths = Vec::new();
    for _ in 0..40 {
        desk.advance(ms(16));
        widths.push(desk.capture(1).bounds(rgba(GREEN)).map_or(0., |place| place[2]));
    }
    let end = *widths.last().unwrap();
    assert!(end > 200. && widths[0] < end / 3., "{widths:?}");
    assert!(widths.windows(2).all(|two| two[1] - two[0] < end / 3.), "{widths:?}");
}
