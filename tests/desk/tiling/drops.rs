//! Windows that a hand takes out of their places and puts somewhere else among the others.

use std::time::Duration;

use super::{bar::is_there, direction::key, *};
use crate::wm::{ESCAPE, button, grab, pointer};

const CTRL: u32 = 29;
const ENTER: u32 = 28;
const UP: u32 = 103;
const KEY_LEFT: u32 = 105;

/// A hand takes a window by its upper edge at this point and has it at another one.
fn carry(tiles: &mut Tiles, number: u32, from: (f64, f64), to: (f64, f64)) {
    grab(&tiles.desk, &mut tiles.app, &tiles.windows[number as usize - 1], from.0, from.1);
    pointer(&tiles.desk, to.0, to.1);
    tiles.answer();
}

fn lets_go(tiles: &mut Tiles) {
    button(&tiles.desk, false);
    tiles.answer();
    tiles.rest();
}

fn hold(tiles: &Tiles, code: u32, pressed: bool) {
    tiles.desk.control(&Command::Key { code, pressed });
}

fn tap(tiles: &Tiles, code: u32) {
    [true, false].into_iter().for_each(|pressed| hold(tiles, code, pressed));
}

fn places(tiles: &Tiles) -> Vec<[f64; 4]> {
    (1..=tiles.windows.len() as u32).map(|number| place(&tiles.desk, number)).collect()
}

/// Has the first window another colour than the mark, which is as blue.
fn redden(tiles: &mut Tiles) {
    let [_, _, width, height] = place(&tiles.desk, 1);
    tiles.app.paint(&tiles.windows[0].surface, (width as i32, height as i32), RED);
    tiles.windows[0].surface.commit();
    tiles.drawn[0].1 = RED;
    tiles.app.sync();
}

/// The colour at a place.
fn pixel(tiles: &Tiles, x: u32, y: u32) -> [u8; 3] {
    tiles.desk.frame();
    tiles.desk.capture(1).at(x, y)[..3].try_into().unwrap()
}

/// A left half, and two that share the right one.
const THREE: [[f64; 4]; 3] = [[0., 0., 640., 800.], [640., 0., 640., 400.], [640., 400., 640., 400.]];

#[test]
fn a_tile_comes_loose_and_its_room_stays_open_until_it_lands_beside_another() {
    let mut tiles = Tiles::plain(&["1280x800@60"], "dwindle", 3);
    redden(&mut tiles);
    assert_eq!(places(&tiles), THREE);
    carry(&mut tiles, 3, (900., 410.), (853., 400.));
    assert_eq!(places(&tiles), THREE, "it only tugs");
    pointer(&tiles.desk, 100., 400.);
    tiles.answer();
    assert_eq!(place(&tiles.desk, 3)[2..], [300., 200.], "it has its own size in the hand");
    assert_eq!(places(&tiles)[..2], THREE[..2]);

    // Not far below the window, which is where the mark begins.
    let bare = pixel(&tiles, 250, 700);
    tiles.desk.advance(ms(150));
    assert_eq!(pixel(&tiles, 250, 700), bare, "there is no mark yet");
    tiles.desk.advance(ms(500));
    let marked = pixel(&tiles, 250, 700);
    assert_ne!(marked, bare);
    assert_eq!(pixel(&tiles, 340, 780), bare, "only where it goes");
    lets_go(&mut tiles);
    assert_eq!(places(&tiles), [[320., 0., 320., 800.], [640., 0., 640., 800.], [0., 0., 320., 800.]]);
}

#[test]
fn in_the_middle_of_a_tile_the_two_change_places() {
    let mut tiles = Tiles::new(&["1280x800@60"], "dwindle", 3);
    carry(&mut tiles, 3, (900., 410.), (320., 400.));
    lets_go(&mut tiles);
    assert_eq!(places(&tiles), [THREE[2], THREE[1], THREE[0]]);
}

#[test]
fn over_its_own_room_and_with_escape_everything_is_as_it_was() {
    let mut tiles = Tiles::plain(&["1280x800@60"], "dwindle", 3);
    carry(&mut tiles, 3, (900., 410.), (1000., 600.));
    lets_go(&mut tiles);
    assert_eq!(places(&tiles), THREE);
    redden(&mut tiles);
    let bare = pixel(&tiles, 250, 700);
    carry(&mut tiles, 3, (900., 410.), (100., 400.));
    assert_eq!(place(&tiles.desk, 3)[2..], [300., 200.], "it is in the hand");
    tiles.desk.advance(ms(500));
    assert_ne!(pixel(&tiles, 250, 700), bare);
    pointer(&tiles.desk, 1000., 600.);
    tiles.desk.advance(ms(500));
    assert_eq!(pixel(&tiles, 250, 700), bare, "it would go nowhere");
    pointer(&tiles.desk, 100., 400.);
    tiles.desk.advance(ms(500));
    tap(&tiles, ESCAPE);
    lets_go(&mut tiles);
    assert_eq!(places(&tiles), THREE);
}

#[test]
fn ctrl_has_a_tile_float_and_a_floating_window_become_a_tile() {
    let mut tiles = Tiles::plain(&["1280x800@60"], "dwindle", 3);
    redden(&mut tiles);
    carry(&mut tiles, 3, (900., 410.), (100., 400.));
    let bare = pixel(&tiles, 300, 780);
    tiles.desk.advance(ms(500));
    assert_ne!(pixel(&tiles, 300, 780), bare);
    hold(&tiles, CTRL, true);
    tiles.desk.advance(ms(500));
    assert_eq!(pixel(&tiles, 300, 780), bare, "the mark goes with the key, without the hand");
    let there = place(&tiles.desk, 3);
    lets_go(&mut tiles);
    hold(&tiles, CTRL, false);
    assert_eq!(places(&tiles), [THREE[0], [640., 0., 640., 800.], there]);

    // Now it floats, and without the key it goes on with that.
    let from = (there[0] + 150., there[1] + 5.);
    carry(&mut tiles, 3, from, (from.0 + 500., from.1));
    lets_go(&mut tiles);
    let there = place(&tiles.desk, 3);
    assert_eq!(there[2..], [300., 200.]);
    hold(&tiles, CTRL, true);
    carry(&mut tiles, 3, (there[0] + 150., there[1] + 5.), (320., 400.));
    lets_go(&mut tiles);
    hold(&tiles, CTRL, false);
    let [own, ..] = place(&tiles.desk, 3)[..] else { unreachable!() };
    assert_eq!((own, place(&tiles.desk, 3)[2]), (0., 640.));
}

#[test]
fn a_window_goes_among_the_tiles_of_another_display() {
    let mut tiles = Tiles::new(&["1280x800@60", "1280x800@60"], "dwindle", 2);
    carry(&mut tiles, 2, (900., 10.), (2500., 400.));
    lets_go(&mut tiles);
    assert_eq!(places(&tiles), [[0., 0., 1280., 800.], [1280., 0., 1280., 800.]]);
    // With somebody there it goes beside them.
    carry(&mut tiles, 1, (600., 10.), (2500., 400.));
    lets_go(&mut tiles);
    assert_eq!(places(&tiles), [[1920., 0., 640., 800.], [1280., 0., 640., 800.]]);
}

#[test]
fn the_keys_put_a_window_among_the_others_too() {
    let mut tiles = Tiles::new(&["1280x800@60"], "dwindle", 3);
    key(&mut tiles, "Alt+F7");
    // From the middle of its room to that of the one above.
    (0..40).for_each(|_| tap(&tiles, UP));
    tap(&tiles, ENTER);
    tiles.answer();
    tiles.rest();
    assert_eq!(places(&tiles), [THREE[0], THREE[2], THREE[1]]);
}

#[test]
fn the_keys_pull_the_border_of_a_tile() {
    let mut tiles = Tiles::new(&["1280x800@60"], "dwindle", 3);
    key(&mut tiles, "Alt+F8");
    // The first one only says which border.
    for _ in 0..3 {
        tap(&tiles, KEY_LEFT);
        tiles.answer();
    }
    tap(&tiles, ENTER);
    tiles.answer();
    tiles.rest();
    assert_eq!(places(&tiles), [[0., 0., 620., 800.], [620., 0., 660., 400.], [620., 400., 660., 400.]]);
}

#[test]
fn a_strip_goes_on_under_a_window_at_its_edge() {
    let mut tiles = Tiles::new(&["1280x800@60"], "scrolling", 6);
    let left = |tiles: &Tiles, number| place(&tiles.desk, number)[0];
    assert_eq!((left(&tiles, 5), left(&tiles, 6)), (0., 640.));
    let was = places(&tiles);
    // Near the edge it goes slowly, and at the edge by the width of the display in a second.
    for (x, speed) in [(24., 640.), (0., 1280.)] {
        carry(&mut tiles, 6, (900., 10.), (x, 400.));
        let from = left(&tiles, 1);
        let ways: Vec<_> = (0..30)
            .map(|_| {
                tiles.desk.advance(Duration::from_secs(1) / 60);
                left(&tiles, 1)
            })
            .collect();
        // The first frame only knows since when.
        let steps: Vec<_> = ways.windows(2).skip(1).map(|two| two[1] - two[0]).collect();
        let step = speed / 60.;
        assert!(steps.iter().all(|way| (way - step).abs() < step / 5.), "{x}: {steps:?}");
        assert!((ways[29] - from - 29. * step).abs() < 2. * step, "{x}: {} from {from}", ways[29]);
        assert_eq!(tiles.desk.report().windows.last().unwrap().0, 6, "it is still in use");
        assert!(is_there(&tiles), "the bar shows where");
        tap(&tiles, ESCAPE);
        tiles.answer();
        tiles.rest();
        assert_eq!(places(&tiles), was, "also while the button is down");
        lets_go(&mut tiles);
        assert_eq!(places(&tiles), was);
    }

    carry(&mut tiles, 6, (900., 10.), (0., 400.));
    tiles.desk.advance(ms(16));
    // The bar goes a second after it.
    (0..300).for_each(|_| tiles.desk.advance(ms(16)));
    assert_eq!((left(&tiles, 1), left(&tiles, 2)), (0., 640.), "to the first one and no farther");
    let (cost, _) = tiles.frames(1, 480);
    assert_eq!(cost.frames.iter().filter(|frame| frame.output == 1).count(), 0, "and there it rests");
    lets_go(&mut tiles);
    assert_eq!((left(&tiles, 6), left(&tiles, 1), left(&tiles, 2)), (0., 640., 1280.));
}

#[test]
fn what_is_seen_stays_where_it_is_when_a_column_lands_between() {
    let mut tiles = Tiles::new(&["1280x800@60"], "scrolling", 3);
    tiles.use_window(1);
    tiles.rest();
    let lefts = |tiles: &Tiles| [1, 2, 3].map(|number| place(&tiles.desk, number)[0]);
    assert_eq!(lefts(&tiles), [0., 640., 1280.]);
    // To the right of the second one.
    carry(&mut tiles, 1, (300., 10.), (1200., 400.));
    lets_go(&mut tiles);
    assert_eq!(lefts(&tiles), [640., 0., 1280.]);
}

#[test]
fn a_strip_stays_under_a_window_that_goes_beside_it() {
    let mut tiles = Tiles::new(&["1280x800@60"], "scrolling", 6);
    let was = place(&tiles.desk, 1);
    carry(&mut tiles, 6, (900., 10.), (100., 400.));
    hold(&tiles, CTRL, true);
    pointer(&tiles.desk, 0., 400.);
    (0..30).for_each(|_| tiles.desk.advance(ms(16)));
    assert_eq!(place(&tiles.desk, 1), was);
    // The hand does not have to move for the key.
    hold(&tiles, CTRL, false);
    (0..30).for_each(|_| tiles.desk.advance(ms(16)));
    assert!(place(&tiles.desk, 1)[0] > was[0] + 300., "{:?} {was:?}", place(&tiles.desk, 1));
}

#[test]
fn there_is_no_mark_while_the_strip_goes_on_and_it_stays_with_a_hand_that_trembles_at_the_end() {
    let mut tiles = Tiles::plain(&["1280x800@60"], "scrolling", 6);
    redden(&mut tiles);
    carry(&mut tiles, 6, (900., 10.), (24., 400.));
    // The room it left is out of the picture after a second.
    (0..70).for_each(|_| tiles.desk.advance(ms(16)));
    for _ in 0..100 {
        tiles.desk.advance(ms(16));
        let picture = tiles.desk.capture(1);
        let other = (0..1280).find(|x| !COLORS.map(rgba).contains(&picture.at(*x, 700)));
        assert_eq!(other, None);
    }
    (0..200).for_each(|_| tiles.desk.advance(ms(16)));
    let marked = pixel(&tiles, 300, 700);
    assert_ne!(marked, rgba(RED)[..3]);
    for y in [401., 400., 401.] {
        pointer(&tiles.desk, 24., y);
        tiles.desk.advance(ms(100));
        assert_eq!(pixel(&tiles, 300, 700), marked);
    }
}

#[test]
fn a_window_goes_where_the_user_sees_the_others_while_the_strip_is_on_its_way() {
    for drifts in [false, true] {
        let mut tiles = Tiles::new(&["1280x800@60"], "scrolling", 8);
        carry(&mut tiles, 8, (900., 10.), (300., 400.));
        tiles.use_window(1);
        if drifts {
            // It goes on from where it is, and not from where it would have come to rest.
            pointer(&tiles.desk, 0., 400.);
            (0..3).for_each(|_| tiles.desk.advance(ms(16)));
            let first = place(&tiles.desk, 1)[0];
            assert!(first < -2000., "{first}");
        } else {
            pointer(&tiles.desk, 100., 400.);
            lets_go(&mut tiles);
            let mut order: Vec<_> = (1..=8).map(|number| (place(&tiles.desk, number)[0] as i32, number)).collect();
            order.sort_unstable();
            let order: Vec<_> = order.into_iter().map(|(_, number)| number).collect();
            assert_eq!(order, [1, 2, 3, 4, 5, 6, 8, 7]);
        }
    }
}

#[test]
fn from_one_display_to_the_next_each_strip_goes_on_from_its_own_place() {
    let mut tiles = Tiles::new(&["1280x800@60", "1280x800@60"], "scrolling", 8);
    for number in [8, 7, 6, 5] {
        let [left, top, ..] = place(&tiles.desk, number);
        carry(&mut tiles, number, (left + 260., top + 10.), (2500., 400.));
        lets_go(&mut tiles);
    }
    let there = |tiles: &Tiles| (5..=8).filter(|number| place(&tiles.desk, *number)[0] >= 1280. - 2560.).count();
    assert_eq!(there(&tiles), 4, "{:?}", places(&tiles));
    tiles.use_window(1);
    tiles.rest();
    carry(&mut tiles, 1, (300., 10.), (1279., 400.));
    (0..20).for_each(|_| tiles.desk.advance(ms(16)));
    let was = place(&tiles.desk, 6)[0];
    pointer(&tiles.desk, 1280., 400.);
    (0..3).for_each(|_| tiles.desk.advance(ms(16)));
    let way = place(&tiles.desk, 6)[0] - was;
    assert!((0. ..=70.).contains(&way), "{way}");
}

#[test]
fn ctrl_gives_the_keys_small_steps_and_the_window_stays_a_tile() {
    let mut tiles = Tiles::new(&["1280x800@60"], "dwindle", 3);
    key(&mut tiles, "Alt+F7");
    hold(&tiles, CTRL, true);
    tap(&tiles, UP);
    tap(&tiles, ENTER);
    hold(&tiles, CTRL, false);
    tiles.answer();
    tiles.rest();
    assert_eq!(places(&tiles), THREE);
}

#[test]
fn over_a_tile_without_room_for_it_a_window_has_no_mark() {
    let mut tiles = Tiles::new(&["1280x800@60"], "dwindle", 3);
    redden(&mut tiles);
    // Those at the right can not be smaller, so that one as wide as this has no half and only goes to the left one.
    for tile in &tiles.windows[1..] {
        tile.toplevel.set_min_size(600, 390);
        tile.surface.commit();
    }
    let window = tiles.app.bare_window();
    window.toplevel.set_min_size(650, 350);
    tiles.app.paint(&window.surface, (650, 350), GREEN);
    window.surface.commit();
    tiles.app.sync();
    tiles.answer();
    tiles.rest();
    assert_eq!(places(&tiles), THREE, "it lies over them");
    let [left, top, ..] = place(&tiles.desk, 4);
    let bare = pixel(&tiles, 20, 200);
    grab(&tiles.desk, &mut tiles.app, &window, left + 250., top + 10.);
    pointer(&tiles.desk, 320., 60.);
    tiles.desk.advance(ms(500));
    assert_ne!(pixel(&tiles, 20, 200), bare, "there is room when the others give way");
    pointer(&tiles.desk, 960., 30.);
    tiles.desk.advance(ms(500));
    assert_eq!(pixel(&tiles, 20, 200), bare);
    lets_go(&mut tiles);
    assert_eq!((places(&tiles), place(&tiles.desk, 4)), (THREE.to_vec(), [710., 20., 650., 350.]));
}

#[test]
fn a_tile_that_goes_to_the_upper_edge_is_maximized() {
    let mut tiles = Tiles::new(&["1280x800@60"], "dwindle", 3);
    carry(&mut tiles, 3, (900., 410.), (640., 0.));
    lets_go(&mut tiles);
    assert_eq!(place(&tiles.desk, 3), [0., 0., 1280., 800.]);
}

#[test]
fn a_strip_that_goes_on_is_where_the_hand_has_it_with_each_frame() {
    let mut tiles = Tiles::new(&["1280x800@60"], "scrolling", 6);
    carry(&mut tiles, 6, (900., 10.), (0., 400.));
    (0..10).for_each(|_| tiles.desk.advance(ms(16)));
    let (_, frames) = tiles.frames(1, 320);
    let drawn: Vec<_> = frames.iter().filter_map(|frame| across(frame, 5)).map(|(left, _)| left).collect();
    let steps: Vec<_> = drawn.windows(2).map(|two| two[1] - two[0]).collect();
    assert!(steps.len() > 10 && steps.iter().all(|step| (16. ..=27.).contains(step)), "{steps:?}");
    let ahead = place(&tiles.desk, 5)[0] - drawn.last().unwrap();
    assert!(ahead.abs() <= 1., "it follows from {ahead} away");
}
