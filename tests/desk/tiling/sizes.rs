//! Tiles that get another size, before and after their apps have drawn it.

use super::*;
use crate::wm::{button, drag, pointer};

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

#[test]
fn a_tile_whose_place_changed_while_it_was_minimized_comes_straight_from_the_corner() {
    let mut tiles = Tiles::new(&["1280x800@60"], "dwindle", 3);
    assert_eq!(place(&tiles.desk, 3), [640., 400., 640., 400.]);
    tiles.windows[2].toplevel.set_minimized();
    tiles.answer();
    tiles.rest();
    let gone = tiles.windows.remove(1);
    tiles.drawn.remove(1);
    gone.toplevel.destroy();
    gone.xdg.destroy();
    gone.surface.destroy();
    tiles.answer();
    tiles.rest();
    tiles.use_window(3);
    let mut tops = Vec::new();
    for _ in 0..30 {
        tiles.desk.advance(ms(16));
        if let Some([_, top, ..]) = tiles.desk.capture(1).bounds(rgba(RED)) {
            tops.push(top);
        }
    }
    assert_eq!(place(&tiles.desk, 3)[..2], [640., 0.]);
    assert!(tops.len() > 15 && tops.iter().all(|top| *top <= 2.), "{tops:?}");
}

/// The bounds of a colour, also where two pictures of it are over one another.
fn nearly(tiles: &Tiles, output: u32, color: [u8; 4]) -> [f64; 4] {
    let image = tiles.desk.capture(output);
    let is = |pixel: &[u8]| pixel.iter().zip(color).all(|(is, of)| is.abs_diff(of) < 12);
    let pixels = image.pixels.chunks(4).enumerate().filter(|(_, pixel)| is(pixel));
    let at = pixels.map(|(i, _)| (i as u32 % image.width, i as u32 / image.width));
    let (left, top, right, bottom) = at.fold((u32::MAX, u32::MAX, 0, 0), |all, (x, y)| {
        (all.0.min(x), all.1.min(y), all.2.max(x + 1), all.3.max(y + 1))
    });
    assert!(right > 0, "it is not in the picture");
    [left, top, right - left, bottom - top].map(f64::from)
}

#[test]
fn a_tile_that_floats_goes_to_its_own_place_and_turns_on_the_way() {
    let mut tiles = Tiles::new(&["1280x800@60"], "dwindle", 2);
    tiles.answer();
    tiles.rest();
    let number = tiles.desk.report().windows.last().unwrap().0;
    let color = rgba(COLORS[number as usize - 1]);
    let tile = nearly(&tiles, 1, color);
    let mut toggled = |frames: usize| {
        press(&tiles.desk, &keys(&"Super+Shift+t".parse().unwrap()));
        let mut ways = Vec::new();
        for _ in 0..frames {
            ways.push(nearly(&tiles, 1, color));
            tiles.desk.advance(ms(16));
        }
        tiles.app.sync();
        (ways, place(&tiles.desk, number))
    };
    let (floats, own) = toggled(5);
    let (returns, there) = toggled(60);
    let (again, _) = toggled(40);
    assert!(own != tile && there == tile, "{tile:?} {own:?} {there:?}");
    assert_eq!((returns.last(), again.last()), (Some(&tile), Some(&own)));
    let ways = [vec![tile], floats, returns, again].concat();
    let step = |two: &[[f64; 4]]| (0..4).map(|i| (two[0][i] - two[1][i]).abs()).fold(0., f64::max);
    assert!(ways.windows(2).all(|two| step(two) < 130.), "it jumped: {ways:?}");
}

/// Its layout has tiles, and the one it goes to has none.
#[test]
fn a_tile_that_goes_to_a_display_without_tiles_is_at_its_place_there_at_once() {
    let mut tiles = Tiles::new(&["1280x800@60", "1280x800@60"], "dwindle", 1);
    let toml = "windows.round-corners = false\n[tiling]\nlayout = \"dwindle\"\n[[display]]\nconnector = \"HEADLESS-2\"\nlayout = \"free\"";
    tiles.desk.control(&Command::Settings { toml: toml.into() });
    tiles.open();
    tiles.rest();
    let number = tiles.desk.report().windows.last().unwrap().0;
    press(&tiles.desk, &keys(&"Super+Ctrl+Shift+Right".parse().unwrap()));
    let [x, y, width, height] = place(&tiles.desk, number);
    assert_eq!(x, 1600., "in the middle, and not in a tile");
    for _ in 0..4 {
        tiles.desk.advance(ms(16));
        assert_eq!(nearly(&tiles, 2, rgba(COLORS[number as usize - 1])), [x - 1280., y, width, height]);
    }
}

#[test]
fn a_tile_that_never_answers_stays_stretched_for_as_long_as_its_border_is_held() {
    let toml = "tiling.layout = \"dwindle\"\nwindows.round-corners = false";
    let mut tiles = Tiles::with(&["1280x800@60"], toml, 2);
    tiles.answer();
    tiles.rest();
    pointer(&tiles.desk, 638., 400.);
    button(&tiles.desk, true);
    tiles.app.sync();
    tiles.windows[0].toplevel.resize(&tiles.app.seat, tiles.app.serial(&tiles.app.pointer), ResizeEdge::Right);
    tiles.app.sync();
    drag(&tiles.desk, 688., 400.);
    drag(&tiles.desk, 738., 400.);
    for wait in [150, 1_000, 1_000] {
        tiles.desk.advance(ms(wait));
        let [first, second] = [BLUE, GREEN].map(|color| nearly(&tiles, 1, rgba(color)));
        assert_eq!((first[2], second[0]), (740., 740.), "after {wait} ms more");
    }
}

#[test]
fn what_a_tile_draws_while_its_border_is_held_is_there_at_once() {
    let mut tiles = Tiles::new(&["1280x800@60"], "dwindle", 2);
    tiles.answer();
    tiles.rest();
    pointer(&tiles.desk, 638., 400.);
    button(&tiles.desk, true);
    tiles.app.sync();
    tiles.windows[0].toplevel.resize(&tiles.app.seat, tiles.app.serial(&tiles.app.pointer), ResizeEdge::Right);
    tiles.app.sync();
    drag(&tiles.desk, 688., 400.);
    drag(&tiles.desk, 738., 400.);
    for (color, x) in [(RED, 788.), (BLUE, 838.), (RED, 888.)] {
        tiles.drawn[0].1 = color;
        tiles.answer();
        tiles.desk.advance(ms(16));
        assert_eq!(tiles.desk.capture(1).at(100, 400), rgba(color));
        drag(&tiles.desk, x, 400.);
    }
}

#[test]
fn a_tile_fades_for_as_long_as_it_is_on_its_way() {
    let mut tiles = Tiles::new(&["1280x800@60"], "dwindle", 2);
    tiles.answer();
    tiles.rest();
    let gone = tiles.windows.remove(1);
    tiles.drawn.remove(1);
    gone.toplevel.destroy();
    gone.xdg.destroy();
    gone.surface.destroy();
    tiles.app.sync();
    tiles.drawn[0].1 = RED;
    tiles.answer();
    let color = |tiles: &Tiles| tiles.desk.capture(1).at(100, 400);
    // Longer than one that rests already.
    tiles.desk.advance(ms(130));
    let [is, old, new] = [color(&tiles), rgba(BLUE), rgba(RED)].map(|color| color[2]);
    assert!(is > new.min(old) + 5 && is + 5 < new.max(old), "{is}");
    tiles.rest();
    assert_eq!(color(&tiles), rgba(RED));
}
