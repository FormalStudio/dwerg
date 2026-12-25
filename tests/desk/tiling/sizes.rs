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
