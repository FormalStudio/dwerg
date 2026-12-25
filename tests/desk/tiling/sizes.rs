//! Tiles that get another size, before and after their apps have drawn it.

use super::*;

/// The edges of the first two columns in each frame, and whether they were ever apart.
fn assert_together(frames: &[Frame]) -> Vec<f64> {
    let mut widths = Vec::new();
    for frame in frames {
        let Some((left, right)) = across(frame, 1) else { continue };
        assert_eq!((left.fract(), right.fract()), (0., 0.));
        if let Some((next, _)) = across(frame, 2) {
            assert_eq!(right, next, "a hole or an overlap");
        }
        widths.push(right - left);
    }
    widths
}

#[test]
fn a_column_that_grows_pushes_the_next_one_with_its_edge() {
    let mut tiles = Tiles::new(&["1280x800@60"], "scrolling", 3);
    tiles.use_window(1);
    tiles.rest();
    tiles.windows[0].toplevel.set_fullscreen(None);
    tiles.app.sync();
    let (_, frames) = tiles.frames(1, 96);
    let first = assert_together(&frames);
    tiles.answer();
    let (_, frames) = tiles.frames(1, 600);
    let widths = [first, assert_together(&frames)].concat();
    assert!(widths.windows(2).all(|two| two[0] <= two[1]) && widths[0] < 900., "{widths:?}");
    assert!(widths.windows(2).filter(|two| two[0] < two[1]).count() > 10, "it jumped: {widths:?}");
    assert_eq!(widths.last(), Some(&1280.));
}

/// Its app has not answered. It is not stretched again when it changes places with another one.
#[test]
fn a_tile_that_is_late_stays_as_it_is_when_it_only_moves() {
    let mut tiles = Tiles::new(&["1280x800@60"], "scrolling", 2);
    tiles.answer();
    tiles.use_window(1);
    tiles.rest();
    let seen = |tiles: &Tiles| tiles.desk.capture(1).bounds(rgba(BLUE)).map(|bounds| bounds[2]);
    let [_, _, before, _] = place(&tiles.desk, 1);
    press(&tiles.desk, &keys(&"Super+r".parse().unwrap()));
    tiles.desk.advance(ms(600));
    let [left, _, width, _] = place(&tiles.desk, 1);
    assert!(width > before && seen(&tiles) == Some(width.round()), "{before} {width} {:?}", seen(&tiles));
    tiles.desk.advance(ms(600));
    assert_eq!(seen(&tiles), Some(before));
    press(&tiles.desk, &keys(&"Super+Shift+Right".parse().unwrap()));
    tiles.desk.advance(ms(600));
    let [right, _, still, _] = place(&tiles.desk, 1);
    assert!(right > left && still == width);
    assert_eq!(seen(&tiles), Some(before));
}

#[test]
fn a_split_that_is_left_by_one_is_filled_by_the_others_on_the_way() {
    let mut tiles = Tiles::new(&["1280x800@60"], "dwindle", 2);
    let gone = tiles.windows.remove(0);
    tiles.drawn.remove(0);
    gone.toplevel.destroy();
    gone.xdg.destroy();
    gone.surface.destroy();
    tiles.app.sync();
    let (_, frames) = tiles.frames(1, 600);
    let ways: Vec<_> = frames.iter().filter_map(|frame| across(frame, 2)).collect();
    assert!(ways.iter().all(|(_, right)| *right == 1280.), "its edge at the display stays: {ways:?}");
    assert!(ways.windows(2).filter(|two| two[0] != two[1]).count() > 10, "it jumped: {ways:?}");
    assert_eq!(ways.last(), Some(&(0., 1280.)));
}

/// Every two columns beside each other in each frame, and where the third one is.
fn assert_all_together(frames: &[Frame]) -> Vec<(f64, f64)> {
    let mut ways = Vec::new();
    for frame in frames {
        for number in 1..5 {
            if let Some((left, right)) = across(frame, number).zip(across(frame, number + 1)) {
                assert_eq!(left.1, right.0, "a hole or an overlap after {number}: {:?}", frame.places);
            }
        }
        ways.extend(across(frame, 3));
    }
    ways
}

#[test]
fn a_column_with_the_next_size_moves_the_strip_and_its_neighbours_with_its_edges() {
    let mut tiles = Tiles::new(&["1280x800@60"], "scrolling", 5);
    tiles.use_window(1);
    tiles.use_window(3);
    tiles.rest();
    // The second one is at its left, and the strip has to move for the third one to be whole.
    let begun = across(&tiles.desk.report().frames.last().unwrap().clone(), 3).unwrap();
    assert_eq!(begun, (640., 1280.));
    press(&tiles.desk, &keys(&"Super+r".parse().unwrap()));
    let (_, frames) = tiles.frames(1, 96);
    let mut ways = assert_all_together(&frames);
    tiles.answer();
    let (_, frames) = tiles.frames(1, 96);
    ways.extend(assert_all_together(&frames));
    // Once more on the way, and nobody has answered.
    press(&tiles.desk, &keys(&"Super+Shift+r".parse().unwrap()));
    let (_, frames) = tiles.frames(1, 96);
    ways.extend(assert_all_together(&frames));
    tiles.answer();
    let (_, frames) = tiles.frames(1, 800);
    ways.extend(assert_all_together(&frames));
    assert!(ways.iter().any(|(left, _)| *left < 600.), "the strip moved: {ways:?}");
    assert!(ways.windows(2).all(|two| (two[0].0 - two[1].0).abs() < 90.), "it jumped: {ways:?}");
    let [x, _, width, _] = place(&tiles.desk, 3);
    assert_eq!(ways.last(), Some(&(x, x + width)));
}

/// It leaves the arrangement with that, which gives it no other size than the one it goes away with.
#[test]
fn a_tile_that_is_minimized_goes_to_the_corner_and_comes_back_from_there() {
    let mut tiles = Tiles::new(&["1280x800@60"], "dwindle", 2);
    tiles.answer();
    let number = tiles.desk.report().windows.last().unwrap().0;
    let window = &tiles.windows[number as usize - 1];
    let color = rgba(COLORS[number as usize - 1]);
    let [left, ..] = place(&tiles.desk, number);
    assert_eq!(left, 640.);
    let wide = |tiles: &Tiles| tiles.desk.capture(1).bounds(color).map_or(0., |[_, _, width, _]| width);
    let mut ways = vec![wide(&tiles)];
    window.toplevel.set_minimized();
    tiles.app.sync();
    for _ in 0..28 {
        tiles.desk.advance(ms(16));
        ways.push(wide(&tiles));
    }
    assert!(ways.windows(2).all(|two| two[1] <= two[0]), "it grows again: {ways:?}");
    assert!(ways.iter().filter(|wide| (1. ..600.).contains(*wide)).count() > 4, "it jumped: {ways:?}");
    assert_eq!(ways.last(), Some(&0.));

    tiles.use_window(number);
    let mut ways = Vec::new();
    for _ in 0..40 {
        tiles.desk.advance(ms(16));
        ways.push(wide(&tiles));
    }
    assert!(ways.windows(2).all(|two| two[1] >= two[0]), "it shrinks again: {ways:?}");
    assert!(ways.iter().filter(|wide| (1. ..600.).contains(*wide)).count() > 4, "it jumped: {ways:?}");
    assert_eq!(ways.last(), Some(&640.));
}
