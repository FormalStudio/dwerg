//! What happens to a strip while fingers have it, when they let go, and at a press.

use dwerg_comp::control::Touch;
use dwerg_protocol::client::dwerg_desktop_v1::WindowState;
use dwerg_test::Swipe;
use std::time::Duration;
use wayland_protocols::wp::pointer_gestures::zv1::client::zwp_pointer_gestures_v1::ZwpPointerGesturesV1;
use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1::Layer;

use super::{
    swipes::{WIDTH, fingers, horizontal, is_in_front, left, lift, strip, swipe},
    *,
};
use crate::guests::layers::overlay;

/// At 60 Hz.
const FRAME: Duration = Duration::from_nanos(16_666_667);

fn seen(tiles: &Tiles, number: u32) -> (f64, f64) {
    let report = tiles.desk.report();
    let frame = report.frames.iter().rfind(|frame| frame.output == 1).unwrap();
    across(frame, number).unwrap_or_else(|| panic!("{number} is not in the picture: {:?}", frame.places))
}

/// Fingers that go on by so much for each frame, and where a window is in each.
fn on_by(tiles: &Tiles, by: f64, frames: usize, number: u32) -> Vec<f64> {
    let step = |_| {
        tiles.desk.swipe(Swipe::Move { x: -by, y: 0. });
        tiles.desk.advance(FRAME);
        seen(tiles, number).0
    };
    (0..frames).map(step).collect()
}

/// Where a window is in the frames that follow.
fn after(tiles: &Tiles, frames: usize, number: u32) -> Vec<f64> {
    let step = |_| {
        tiles.desk.advance(FRAME);
        seen(tiles, number).0
    };
    (0..frames).map(step).collect()
}

fn steps(ways: &[f64]) -> Vec<f64> {
    ways.windows(2).map(|two| two[1] - two[0]).collect()
}

/// Everything that is seen is where the layout has it.
fn assert_at_rest(tiles: &Tiles) {
    tiles.rest();
    let report = tiles.desk.report();
    let frame = report.frames.iter().rfind(|frame| frame.output == 1).unwrap();
    assert!(!frame.places.is_empty());
    for (number, [x, ..]) in &frame.places {
        assert_eq!(*x, place(&tiles.desk, *number)[0], "{number} is somewhere else");
    }
}

fn in_use(tiles: &Tiles) -> u32 {
    tiles.desk.report().windows.last().unwrap().0
}

fn settings(tiles: &Tiles, more: &str) {
    tiles.desk.control(&Command::Settings { toml: format!("tiling.layout = \"scrolling\"\n{more}") });
}

const REDUCED: &str = "motion.reduced = true";

#[test]
fn motion_that_is_reduced_under_the_fingers_lets_go_of_the_strip() {
    // Also where the end gave way with the whole workspace.
    for (count, focus, by) in [(8, 1, 200.), (6, 4, 600.)] {
        let mut tiles = strip(&["1280x800@60"], count, focus);
        fingers(&tiles.desk);
        tiles.desk.swipe_by((-by, 0.), ms(160));
        settings(&tiles, REDUCED);
        assert_at_rest(&tiles);
        lift(&tiles.desk);
        assert_at_rest(&tiles);
        assert!(is_in_front(&mut tiles));
        for number in [1, count as u32] {
            tiles.use_window(number);
            assert_at_rest(&tiles);
            assert!((0. ..1280.).contains(&seen(&tiles, number).0));
        }
        settings(&tiles, "");
        tiles.use_window(3);
        assert_at_rest(&tiles);
    }
}

#[test]
fn with_reduced_motion_a_strip_is_there_when_the_fingers_are_up() {
    let mut tiles = strip(&["1280x800@60"], 8, 1);
    settings(&tiles, REDUCED);
    tiles.rest();
    fingers(&tiles.desk);
    let under = on_by(&tiles, 15., 27, 1);
    assert!(under.iter().all(|x| *x == 0.), "{under:?}");
    lift(&tiles.desk);
    let to = left(&tiles, 4);
    assert!((0. ..=640.).contains(&to));
    let (_, frames) = tiles.frames(1, 640);
    for x in frames.iter().filter_map(|frame| across(frame, 4)) {
        assert_eq!(x.0, to);
    }
    assert_at_rest(&tiles);
    assert!(is_in_front(&mut tiles));
}

/// Nothing is slower, faster or behind in the frame after the lift.
#[test]
fn a_strip_goes_on_as_fast_as_the_fingers_were() {
    let tiles = strip(&["1280x800@60"], 12, 1);
    fingers(&tiles.desk);
    on_by(&tiles, 20., 9, 2);
    let mut ways = on_by(&tiles, 20., 3, 3);
    lift(&tiles.desk);
    ways.extend(after(&tiles, 6, 3));
    let steps = steps(&ways);
    assert!(steps[..2].iter().all(|step| *step == -64.), "{steps:?}");
    assert!(steps[2..5].iter().all(|step| (-70. ..=-45.).contains(step)), "{steps:?}");
    // The spring of the release is as long as its way. A shorter one would be faster than the fingers.
    assert!(steps.iter().all(|step| *step >= -70.), "{steps:?}");
    assert_at_rest(&tiles);
}

#[test]
fn a_workspace_takes_its_tiles_along_as_fast_as_the_fingers_were() {
    let mut tiles = horizontal(4, 1);
    let _other = super::swipes::destination(&mut tiles, 1);
    tiles.desk.swipe(Swipe::Begin { fingers: 4 });
    on_by(&tiles, 20., 4, 2);
    let mut ways = on_by(&tiles, 20., 3, 2);
    lift(&tiles.desk);
    ways.extend(after(&tiles, 3, 2));
    let steps = steps(&ways);
    assert!(steps[2..].iter().all(|step| (steps[0] * 1.6..=steps[0] * 0.9).contains(step)), "{steps:?}");
    assert!(!is_in_front(&mut tiles));
}

#[test]
fn the_end_comes_back_from_a_flick_without_going_past() {
    // Lifted right behind the end, where the fingers still have their whole speed, and further out.
    for frames in [7, 12] {
        let mut tiles = strip(&["1280x800@60"], 6, 4);
        fingers(&tiles.desk);
        let mut ways = on_by(&tiles, 40., frames, 5);
        lift(&tiles.desk);
        let lifted = ways.len();
        ways.extend(after(&tiles, 40, 5));
        // It is pulled to the left, and never lies further to the right than where it rests.
        assert!(ways[lifted - 1] < -70., "{ways:?}");
        assert!(ways[lifted..].iter().all(|x| *x <= 0.5), "{ways:?}");
        // With the speed in the strip as well as in its workspace it would hardly turn round in the first frame.
        assert!((10. ..40.).contains(&(ways[lifted] - ways[lifted - 1])), "{ways:?}");
        assert_eq!(ways.last(), Some(&0.));
        assert!(is_in_front(&mut tiles));
    }
}

#[test]
fn what_changes_while_the_end_is_pulled_moves_nothing_at_once() {
    let pulled = || {
        let tiles = strip(&["1280x800@60"], 6, 6);
        fingers(&tiles.desk);
        tiles.desk.swipe_by((60., 0.), ms(40));
        tiles.desk.swipe_by((-WIDTH * 2., 0.), ms(400));
        tiles.desk.advance(ms(200));
        let was = seen(&tiles, 5).0;
        assert!((-200. ..-120.).contains(&was), "{was}");
        (tiles, was)
    };
    let (tiles, was) = pulled();
    settings(&tiles, "tiling.gap = 6");
    let gaps = after(&tiles, 20, 5);
    assert!(gaps.iter().all(|x| (x - was).abs() < 12.), "{was} {gaps:?}");

    let (mut tiles, was) = pulled();
    let gone = tiles.windows.remove(0);
    tiles.drawn.remove(0);
    gone.toplevel.destroy();
    gone.xdg.destroy();
    gone.surface.destroy();
    tiles.app.sync();
    let closed = after(&tiles, 20, 5);
    assert!(closed.iter().all(|x| (x - was).abs() < 1.), "{was} {closed:?}");

    let (mut tiles, was) = pulled();
    tiles.open();
    let opened = after(&tiles, 20, 5);
    assert!(opened.iter().all(|x| (x - was).abs() < 1.), "{was} {opened:?}");
    // It is the strip that moved so far now, and the next step is a whole one.
    let next = on_by(&tiles, -5., 2, 5);
    assert_eq!(next[1] - next[0], 16.);
    lift(&tiles.desk);
    assert_at_rest(&tiles);
}

#[test]
fn a_switch_from_a_pulled_end_slides() {
    let mut tiles = horizontal(6, 4);
    fingers(&tiles.desk);
    tiles.desk.swipe_by((-WIDTH * 2., 0.), ms(400));
    tiles.desk.advance(ms(200));
    let mut ways = vec![seen(&tiles, 6).0];
    tiles.model.activate_workspace(tiles.next_workspace());
    tiles.shell.sync();
    // Fingers that go on change nothing about it.
    for _ in 0..4 {
        tiles.desk.swipe(Swipe::Move { x: -15., y: 0. });
        tiles.desk.advance(FRAME);
        ways.push(seen(&tiles, 6).0);
    }
    let steps = steps(&ways);
    assert!(steps.iter().all(|step| (-450. ..0.).contains(step)), "{ways:?}");
    lift(&tiles.desk);
    assert!(!is_in_front(&mut tiles));
}

#[test]
fn a_strip_under_fingers_leaves_with_its_workspace_step_by_step() {
    let mut tiles = horizontal(8, 3);
    fingers(&tiles.desk);
    on_by(&tiles, 10., 4, 4);
    tiles.model.activate_workspace(tiles.next_workspace());
    tiles.shell.sync();
    let was = seen(&tiles, 4).0;
    let mut ways = vec![was];
    for _ in 0..4 {
        tiles.desk.swipe(Swipe::Move { x: 15., y: 0. });
        tiles.desk.advance(FRAME);
        ways.push(seen(&tiles, 4).0);
    }
    assert!(steps(&ways).iter().all(|step| (-450. ..0.).contains(step)), "it went back with the fingers: {ways:?}");
    lift(&tiles.desk);
    assert!(!is_in_front(&mut tiles));
}

#[test]
fn the_end_that_is_pulled_during_a_switch_gives_way_from_where_it_is_seen() {
    let mut tiles = horizontal(5, 3);
    tiles.model.activate_workspace(tiles.next_workspace());
    tiles.shell.sync();
    tiles.rest();
    tiles.use_window(3);
    tiles.desk.advance(FRAME);
    fingers(&tiles.desk);
    // At the end of the strip, while the workspace has some way to go.
    for _ in 0..2 {
        tiles.desk.swipe(Swipe::Move { x: -230., y: 0. });
        tiles.desk.advance(FRAME);
    }
    let ways = on_by(&tiles, 5., 6, 5);
    assert!(steps(&ways).iter().all(|step| step.abs() < 17.), "{ways:?}");
    assert!(ways[0] < 340., "it is there at once: {ways:?}");
    lift(&tiles.desk);
    assert_at_rest(&tiles);
    assert!(is_in_front(&mut tiles));
}

#[test]
fn a_press_at_the_edge_moves_the_strip_when_the_button_is_up() {
    let mut tiles = Tiles::new(&["1280x800@60"], "scrolling", 0);
    settings(&tiles, "tiling.column-width = 0.8");
    (0..3).for_each(|_| tiles.open());
    tiles.use_window(1);
    tiles.rest();
    assert_eq!(place(&tiles.desk, 2)[0], 1024.);
    tiles.desk.control(&Command::Pointer { x: 1200., y: 400. });
    tiles.app.sync();
    tiles.app.forget();
    tiles.desk.control(&Command::Button { code: LEFT, pressed: true });
    let (_, frames) = tiles.frames(1, 480);
    assert!(frames.iter().filter_map(|frame| across(frame, 2)).all(|x| x.0 == 1024.));
    tiles.app.sync();
    assert_eq!((in_use(&tiles), place(&tiles.desk, 2)[0]), (2, 1024.));
    let heard = |tiles: &Tiles, event| tiles.app.last(&tiles.app.pointer, event).is_some();
    assert!(heard(&tiles, "Button") && !heard(&tiles, "Motion"));
    tiles.desk.control(&Command::Button { code: LEFT, pressed: false });
    assert_eq!(place(&tiles.desk, 2)[0], 256.);
    assert_at_rest(&tiles);

    tiles.use_window(1);
    tiles.rest();
    tiles.desk.control(&Command::Touch(Touch::Down { finger: 1, x: 1200., y: 400. }));
    assert_eq!((in_use(&tiles), place(&tiles.desk, 2)[0]), (2, 1024.));
    tiles.desk.control(&Command::Touch(Touch::Up { finger: 1 }));
    assert_eq!(place(&tiles.desk, 2)[0], 256.);
}

#[test]
fn a_swipe_that_is_taken_away_leaves_the_focus() {
    let mut tiles = strip(&["1280x800@60"], 10, 1);
    tiles.use_window(6);
    let to = left(&tiles, 6);
    tiles.desk.advance(ms(40));
    fingers(&tiles.desk);
    tiles.desk.swipe_by((-17., 0.), ms(16));
    tiles.desk.swipe(Swipe::End { cancelled: true });
    assert_eq!((in_use(&tiles), left(&tiles, 6)), (6, to));
    assert_at_rest(&tiles);
    // Also from past the end.
    let mut tiles = strip(&["1280x800@60"], 6, 4);
    fingers(&tiles.desk);
    tiles.desk.swipe_by((-2. * WIDTH, 0.), ms(160));
    tiles.desk.swipe(Swipe::End { cancelled: true });
    assert_eq!(in_use(&tiles), 4);
    assert_at_rest(&tiles);
    assert!(is_in_front(&mut tiles));
}

#[test]
fn a_key_wakes_only_what_the_strip_goes_over() {
    let mut tiles = strip(&["1280x800@60"], 10, 1);
    let far = tiles.windows[9].surface.clone();
    let draw = |app: &mut App| {
        let callback = far.frame(&app.handle, ());
        app.paint(&far, (640, 800), BLUE);
        far.commit();
        app.sync();
        callback
    };
    let mut callback = draw(&mut tiles.app);
    let mut answers = 0;
    for turn in 0..60 {
        // Between the first column and the fourth, without a rest.
        tiles.use_window(if turn % 2 == 0 { 4 } else { 1 });
        tiles.desk.advance(ms(50));
        tiles.app.sync();
        if !tiles.app.told(&callback).is_empty() {
            answers += 1;
            callback = draw(&mut tiles.app);
        }
    }
    budget!("2S", "callbacks-out-of-view", (f64::from(answers) / 3.).round() as u32);
    // And it draws before the strip is there when it goes to it.
    tiles.use_window(10);
    tiles.desk.advance(ms(17));
    tiles.app.sync();
    assert!(!tiles.app.told(&callback).is_empty(), "it was not woken");
}

#[test]
fn a_column_is_woken_before_the_fingers_bring_it() {
    let mut tiles = strip(&["1280x800@60"], 8, 1);
    let next = tiles.windows[3].surface.clone();
    let draw = |app: &mut App| {
        let callback = next.frame(&app.handle, ());
        app.paint(&next, (640, 800), COLORS[0]);
        next.commit();
        app.sync();
        callback
    };
    let callback = draw(&mut tiles.app);
    fingers(&tiles.desk);
    on_by(&tiles, 10., 3, 1);
    tiles.app.sync();
    assert!(!tiles.app.told(&callback).is_empty(), "it was not woken");
    lift(&tiles.desk);
}

/// What lies over a fullscreen window and under it changes places when the strip rests, and not on the way.
#[test]
fn a_bar_is_over_a_fullscreen_column_only_at_rest() {
    let mut tiles = Tiles::new(&["1280x800@60"], "scrolling", 3);
    tiles.windows[1].toplevel.set_fullscreen(None);
    tiles.answer();
    let mut other = app(&tiles.desk);
    let _bar = overlay(&mut other, Layer::Top, (1280, 40), 0xffff_ffff);
    let bar = |tiles: &Tiles, x: usize| tiles.desk.capture(1).at(x as _, 400) == [255; 4];
    tiles.use_window(2);
    tiles.rest();
    assert!(!bar(&tiles, 20) && !bar(&tiles, 1260));
    tiles.use_window(3);
    for _ in 0..5 {
        tiles.desk.advance(ms(16));
        assert!(!bar(&tiles, 20), "it is over a column that moves");
    }
    tiles.rest();
    assert!(bar(&tiles, 20), "it is under a window that is not in use");
    tiles.use_window(2);
    for _ in 0..5 {
        tiles.desk.advance(ms(16));
        assert!(bar(&tiles, 20), "it is gone before the column is there");
    }
    tiles.rest();
    assert!(!bar(&tiles, 20));
}

#[test]
fn a_dialog_that_is_kept_in_sight_stays_there() {
    let mut tiles = Tiles::new(&["1280x800@60"], "scrolling", 5);
    let dialog = tiles.app.bare_window();
    dialog.toplevel.set_parent(Some(&tiles.windows[4].toplevel));
    tiles.app.paint(&dialog.surface, (200, 100), GREEN);
    dialog.surface.commit();
    tiles.app.sync();
    for state in [WindowState::Sticky, WindowState::Above] {
        tiles.use_window(5);
        tiles.model.set_window_state(6, state, 1);
        tiles.shell.sync();
        tiles.rest();
        let was = seen(&tiles, 6);
        tiles.use_window(1);
        let (_, frames) = tiles.frames(1, 480);
        let moved = frames.iter().filter(|frame| across(frame, 5).is_some_and(|x| x.0 != 640.)).count();
        assert!(moved > 0, "it did not go");
        assert!(
            frames.iter().all(|frame| across(frame, 6) == Some(was)),
            "{state:?} {was:?} {:?} {:?}",
            place(&tiles.desk, 6),
            frames.iter().map(|frame| across(frame, 6)).collect::<Vec<_>>()
        );
        fingers(&tiles.desk);
        let held = on_by(&tiles, 20., 9, 6);
        assert!(held.iter().all(|x| *x == was.0), "{state:?} goes with the fingers: {was:?} {held:?}");
        lift(&tiles.desk);
        tiles.rest();
        tiles.model.set_window_state(6, state, 0);
        tiles.shell.sync();
    }
}

#[test]
fn without_natural_scrolling_the_fingers_go_the_other_way() {
    let mut tiles = strip(&["1280x800@60"], 4, 1);
    settings(&tiles, "touchpad.natural-scroll = false");
    let slowly = |tiles: &Tiles, by: f64| {
        fingers(&tiles.desk);
        tiles.desk.swipe_by((-by * WIDTH, 0.), ms(160));
        tiles.desk.advance(ms(200));
        lift(&tiles.desk);
        tiles.rest();
    };
    slowly(&tiles, -0.5);
    assert_eq!(left(&tiles, 2), 0.);
    slowly(&tiles, 0.5);
    assert_eq!(left(&tiles, 1), 0.);
    assert!(is_in_front(&mut tiles));
    // An app hears what they did.
    settings(&tiles, "touchpad.natural-scroll = false\ngestures.three-horizontal = \"none\"");
    tiles.desk.control(&Command::Pointer { x: 600., y: 400. });
    let swipes = tiles.app.bind::<ZwpPointerGesturesV1>().get_swipe_gesture(&tiles.app.pointer, &tiles.app.handle, ());
    tiles.app.sync();
    swipe(&tiles, 0.5, 160);
    tiles.app.sync();
    let told = tiles.app.told(&swipes);
    let far = told.iter().filter_map(|event| event.split(" dx: ").nth(1)?.split(',').next()?.parse::<f64>().ok());
    assert_eq!(far.sum::<f64>().round(), -200.);
}
