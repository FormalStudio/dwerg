//! Three fingers sideways over a strip.

use dwerg_test::Swipe;

use super::*;
use std::time::Duration;

/// One width of the output, in units of the touchpad.
pub(super) const WIDTH: f64 = 400.;

/// Light, so that what is behind the workspaces cannot be taken for it.
const WALLPAPER: (&str, u32) = ("appearance.wallpaper = \"#e8dcc4\"", 0xffe8_dcc4);
/// Between two workspaces.
const GAP: u32 = 0xff2e_2e33;

/// The left and the right end of the middle row while the strip under the pointer is pulled by a width, forward when
/// that is more than 0.
fn pulled(tiles: &Tiles, output: u32, by: f64) -> [[u8; 4]; 2] {
    fingers(&tiles.desk);
    tiles.desk.swipe_by((-by * WIDTH, 0.), ms(200));
    tiles.desk.advance(ms(16));
    let picture = tiles.desk.capture(output);
    lift(&tiles.desk);
    tiles.rest();
    [picture.at(1, 400), picture.at(1278, 400)]
}

pub(super) fn fingers(desk: &Desk) {
    desk.swipe(Swipe::Begin { fingers: 3 });
}

pub(super) fn lift(desk: &Desk) {
    desk.swipe(Swipe::End { cancelled: false });
}

/// A swipe by some widths, forward when that is more than 0. It is lifted at that speed.
pub(super) fn swipe(tiles: &Tiles, by: f64, during: u64) {
    fingers(&tiles.desk);
    tiles.desk.swipe_by((-by * WIDTH, 0.), ms(during));
    lift(&tiles.desk);
}

pub(super) fn left(tiles: &Tiles, number: u32) -> f64 {
    place(&tiles.desk, number)[0]
}

/// Whether the workspace of the windows is in front on the first output.
pub(super) fn is_in_front(tiles: &mut Tiles) -> bool {
    tiles.rest();
    let picture = tiles.desk.capture(1);
    COLORS.map(rgba).contains(&picture.at(300, 400))
}

pub(super) fn strip(outputs: &[&str], count: usize, focus: u32) -> Tiles {
    let mut tiles = Tiles::plain(outputs, "scrolling", count);
    tiles.use_window(focus);
    tiles.desk.control(&Command::Pointer { x: 640., y: 400. });
    tiles.rest();
    tiles
}

// Give a relative swipe somewhere to go without changing the strip being tested.
pub(super) fn destination(tiles: &mut Tiles, focus: u32) -> App {
    tiles.model.activate_workspace(tiles.next_workspace());
    tiles.shell.sync();
    tiles.rest();
    let mut other = app(&tiles.desk);
    other.window((300, 200), 0xffab_cdef);
    tiles.rest();
    tiles.use_window(focus);
    tiles.rest();
    other
}

/// The horizontal alternative lets a second swipe leave the strip at its end.
pub(super) fn horizontal(count: usize, focus: u32) -> Tiles {
    let toml = r#"
        tiling.layout = "scrolling"
        windows.round-corners = false
        workspaces.scrolling-direction = "horizontal"
    "#;
    let mut tiles = Tiles::with(&["1280x800@60"], toml, count);
    tiles.use_window(focus);
    tiles.desk.control(&Command::Pointer { x: 640., y: 400. });
    tiles.rest();
    tiles
}

#[test]
fn a_sideways_swipe_stays_on_the_strip_and_an_upright_one_changes_workspace() {
    let mut tiles = strip(&["1280x800@60"], 4, 1);
    let _other = destination(&mut tiles, 1);
    swipe(&tiles, 2., 200);
    tiles.rest();
    assert_eq!(left(&tiles, 4), 640.);
    // The next pull is still the strip's, without vertical movement even while held.
    fingers(&tiles.desk);
    tiles.desk.swipe_by((-0.4 * WIDTH, 0.), ms(80));
    tiles.desk.advance(ms(32));
    let report = tiles.desk.report();
    let at = report.frames.last().unwrap().places.iter().find(|(id, _)| *id == 4).unwrap().1;
    assert!(at[0] < 640. && at[1] == 0., "{at:?}");
    lift(&tiles.desk);
    assert!(is_in_front(&mut tiles));
    assert_eq!(left(&tiles, 4), 640.);

    fingers(&tiles.desk);
    tiles.desk.swipe_by((0., -0.4 * WIDTH), ms(80));
    tiles.desk.advance(ms(16));
    let report = tiles.desk.report();
    let at = report.frames.last().unwrap().places.iter().find(|(id, _)| *id == 4).unwrap().1;
    assert!(at[0] == 640. && at[1] < 0., "{at:?}");
    lift(&tiles.desk);
    assert!(!is_in_front(&mut tiles));
    // The second workspace has no overflow, but still must not switch sideways.
    swipe(&tiles, -0.4, 80);
    assert!(!is_in_front(&mut tiles));
    tiles.desk.swipe(Swipe::Begin { fingers: 4 });
    tiles.desk.swipe_by((0., 0.4 * WIDTH), ms(80));
    lift(&tiles.desk);
    assert!(is_in_front(&mut tiles));
    assert_eq!(left(&tiles, 4), 640.);
}

#[test]
fn a_diagonal_start_can_still_scroll_the_strip_instead_of_opening_overview() {
    for (fingers, vertical) in [(3, -14.), (4, -16.)] {
        let settings = r#"
            tiling.layout = "scrolling"
            gestures.three-vertical = "overview"
            gestures.four-horizontal = "sideways"
            gestures.four-vertical = "overview"
        "#;
        let mut tiles = Tiles::with(&["1280x800@60"], settings, 4);
        tiles.use_window(1);
        tiles.rest();
        tiles.desk.swipe(Swipe::Begin { fingers });
        tiles.desk.swipe_by((-12., vertical), ms(8));
        tiles.desk.swipe_by((-360., -12.), ms(200));
        lift(&tiles.desk);
        tiles.rest();
        assert_eq!(left(&tiles, 4), 640., "{fingers} fingers");
    }
}

#[test]
fn a_strip_that_fits_does_not_turn_sideways_swipes_into_vertical_switches() {
    let mut tiles = strip(&["1280x800@60"], 2, 1);
    let _other = destination(&mut tiles, 1);
    swipe(&tiles, 0.4, 80);
    assert!(is_in_front(&mut tiles));
    tiles.desk.control(&Command::Settings {
        toml: "tiling.layout = \"scrolling\"\ngestures.three-horizontal = \"workspaces\"".into(),
    });
    swipe(&tiles, 0.4, 80);
    assert!(!is_in_front(&mut tiles), "an explicit binding overrides the default");
}

#[test]
fn a_strip_is_where_the_fingers_are_and_stops_at_a_column() {
    let mut tiles = strip(&["1280x800@60", "1280x800@60"], 8, 1);
    let (other, heard) = (tiles.desk.capture(2), tiles.heard());
    fingers(&tiles.desk);
    // The first ones say which way they go.
    tiles.desk.swipe_by((-16., 0.), ms(8));
    tiles.desk.advance(ms(32));
    let cost = tiles.desk.cost(|| {
        for step in 1..=40 {
            tiles.desk.swipe(Swipe::Move { x: -15., y: 0. });
            tiles.desk.advance(Duration::from_nanos(16_666_667));
            let is = tiles.desk.report().frames.iter().rfind(|frame| frame.output == 1).unwrap().clone();
            let number = 1 + step * 48 / 640;
            let at = across(&is, number).unwrap().0;
            assert_eq!(at + f64::from(number - 1) * -640., -f64::from(step) * 48., "the frame after it, {step}");
            assert_eq!(tiles.desk.capture(2).pixels, other.pixels, "something of it is on the next output");
        }
    });
    budget!("2S", "shell-commits-under-the-finger", cost.commits());
    budget!("2S", "passes-under-the-finger", cost.frames.iter().map(|frame| frame.passes).max().unwrap() as u32);
    assert_eq!(left(&tiles, 1), 0., "the layout hears of it when they are lifted");
    tiles.desk.advance(ms(200));
    lift(&tiles.desk);
    // 1920 pixels are three columns.
    assert_eq!(left(&tiles, 4), 0.);
    tiles.rest();
    tiles.app.sync();
    let sizes = tiles.windows.iter().zip(&heard).map(|(window, begun)| {
        let sizes = tiles.sizes(window);
        sizes[*begun..].iter().filter(|size| **size != sizes[begun - 1]).count()
    });
    budget!("2S", "sizes-under-the-finger", sizes.sum::<usize>() as u32);
    // Whole in the view again, and so it stays with the first of them that is.
    assert_eq!(tiles.desk.report().windows.last().unwrap().0, 4);
}

#[test]
fn the_end_gives_way_and_the_next_swipe_goes_to_the_workspace() {
    let mut tiles = horizontal(4, 2);
    let _other = destination(&mut tiles, 2);
    // Three widths over one that is left.
    fingers(&tiles.desk);
    tiles.desk.swipe_by((-3. * WIDTH, 0.), ms(400));
    tiles.desk.advance(ms(16));
    let at = tiles.desk.report().frames.last().and_then(|frame| across(frame, 4)).unwrap();
    assert!((1050. ..1270.).contains(&at.1), "it gives way: {at:?}");
    let picture = tiles.desk.capture(1);
    lift(&tiles.desk);
    assert_ne!(picture.at(1278, 400), rgba(COLORS[0]), "what is beside it can be seen");
    assert!(is_in_front(&mut tiles));
    assert_eq!(tiles.desk.capture(1).at(1278, 400), rgba(COLORS[0]));
    assert_eq!((left(&tiles, 3), left(&tiles, 4)), (0., 640.));
    swipe(&tiles, 0.4, 80);
    assert!(!is_in_front(&mut tiles), "it began at the end");
    swipe(&tiles, -0.4, 80);
    assert!(is_in_front(&mut tiles));
    // Back is the strip's, which is not at that end.
    swipe(&tiles, -0.2, 120);
    tiles.rest();
    assert_eq!(left(&tiles, 2), 0.);
}

#[test]
fn a_second_flick_is_caught_or_goes_to_the_workspace() {
    let mut tiles = horizontal(5, 3);
    let _other = destination(&mut tiles, 3);
    swipe(&tiles, 1., 60);
    assert_eq!(left(&tiles, 5), 640., "it goes to the end");
    tiles.desk.advance(ms(50));
    swipe(&tiles, 0.4, 60);
    assert!(!is_in_front(&mut tiles), "that is where it is going to rest");
    swipe(&tiles, -0.4, 60);
    assert!(is_in_front(&mut tiles));

    let tiles = horizontal(8, 3);
    swipe(&tiles, 0.3, 120);
    assert_eq!(left(&tiles, 5), 0.);
    tiles.desk.advance(ms(50));
    let seen = |tiles: &Tiles| across(tiles.desk.report().frames.last().unwrap(), 5).unwrap().0;
    let before = seen(&tiles);
    fingers(&tiles.desk);
    tiles.desk.swipe_by((16., 0.), ms(8));
    tiles.desk.advance(ms(16));
    let caught = seen(&tiles);
    assert!(before > 0. && caught > 0., "it was on its way: {before} {caught}");
    assert!(caught <= before && before - caught < 200., "{before} {caught}");
    tiles.desk.advance(ms(160));
    assert_eq!(seen(&tiles), caught, "it stays under the fingers");
    tiles.desk.swipe_by((WIDTH, 0.), ms(200));
    lift(&tiles.desk);
    tiles.rest();
    assert!(left(&tiles, 3) >= 0., "it went back");
}

#[test]
fn a_strip_that_fits_leaves_the_swipe_to_the_workspaces() {
    let mut tiles = horizontal(2, 1);
    let _other = destination(&mut tiles, 1);
    swipe(&tiles, 0.4, 80);
    assert!(!is_in_front(&mut tiles));
    swipe(&tiles, -0.4, 80);
    assert!(is_in_front(&mut tiles));
    // Four fingers do that from anywhere.
    (0..3).for_each(|_| tiles.open());
    tiles.use_window(1);
    tiles.rest();
    tiles.desk.swipe(Swipe::Begin { fingers: 4 });
    tiles.desk.swipe_by((-0.4 * WIDTH, 0.), ms(80));
    lift(&tiles.desk);
    assert!(!is_in_front(&mut tiles));
}

#[test]
fn the_strip_under_the_pointer_moves_and_nothing_follows_it_on_a_second_display() {
    let toml = format!("tiling.layout = \"scrolling\"\n{}", WALLPAPER.0);
    let mut tiles = Tiles::with(&["1280x800@60", "1280x800@60"], &toml, 3);
    tiles.desk.control(&Command::Pointer { x: 1900., y: 400. });
    tiles.model.activate_workspace(tiles.next_workspace());
    tiles.shell.sync();
    (0..4).for_each(|_| tiles.open());
    tiles.rest();
    let on_second: Vec<_> = (4..=7).map(|number| left(&tiles, number)).collect();
    if on_second.iter().all(|x| *x < 1280.) {
        // The new ones opened on the first output: take them to the other one.
        for number in 4..=7 {
            tiles.use_window(number);
            press(&tiles.desk, &keys(&"Super+Ctrl+Shift+Right".parse().unwrap()));
        }
        tiles.answer();
        tiles.rest();
    }
    tiles.use_window(1);
    tiles.rest();
    let first = tiles.desk.capture(1);
    let ends = |tiles: &Tiles| (4..=7).map(|number| left(tiles, number)).fold(f64::NEG_INFINITY, f64::max);
    for _ in 0..3 {
        swipe(&tiles, 2., 200);
        tiles.rest();
    }
    assert_eq!(ends(&tiles), 1920., "the last one is at the right");
    assert!(tiles.desk.capture(1).pixels == first.pixels, "the first display does not move");
    assert_eq!(pulled(&tiles, 2, 1.)[1], rgba(WALLPAPER.1), "the wallpaper beyond it");
    assert!(COLORS.map(rgba).contains(&tiles.desk.capture(2).at(1278, 400)));
    for _ in 0..3 {
        swipe(&tiles, -2., 200);
        tiles.rest();
    }
    assert!(COLORS.map(rgba).contains(&tiles.desk.capture(2).at(1, 400)));
    assert_eq!(pulled(&tiles, 2, -1.)[0], rgba(WALLPAPER.1), "and before it");
}

#[test]
fn only_the_wallpaper_shows_before_the_first_workspace_and_after_the_last() {
    let toml = format!(
        "tiling.layout = \"scrolling\"\nworkspaces.scrolling-direction = \"horizontal\"\nwindows.round-corners = false\n{}",
        WALLPAPER.0
    );
    let mut tiles = Tiles::with(&["1280x800@60"], &toml, 2);
    tiles.desk.control(&Command::Pointer { x: 640., y: 400. });
    tiles.rest();
    let [first, second] = [COLORS[0], COLORS[1]].map(rgba);
    let rest = tiles.desk.capture(1);
    assert_eq!([rest.at(1, 400), rest.at(1278, 400)], [first, second]);
    assert_eq!(pulled(&tiles, 1, -1.), [rgba(WALLPAPER.1), second]);
    // Here another one follows.
    let _other = destination(&mut tiles, 1);
    fingers(&tiles.desk);
    tiles.desk.swipe_by((-0.03 * WIDTH - 16., 0.), ms(200));
    tiles.desk.advance(ms(16));
    let between = tiles.desk.capture(1).at(1278, 400);
    tiles.desk.swipe(Swipe::End { cancelled: true });
    tiles.rest();
    assert_eq!(between, rgba(GAP));
    tiles.model.activate_workspace(tiles.next_workspace());
    tiles.shell.sync();
    tiles.rest();
    assert_eq!(pulled(&tiles, 1, 1.), [rgba(WALLPAPER.1); 2]);
}

#[test]
fn a_column_that_goes_under_the_fingers_moves_none_that_is_seen() {
    let mut tiles = strip(&["1280x800@60"], 7, 1);
    fingers(&tiles.desk);
    tiles.desk.swipe_by((-616., 0.), ms(400));
    tiles.desk.advance(ms(200));
    let seen = |tiles: &Tiles, number| across(tiles.desk.report().frames.last().unwrap(), number).unwrap();
    let before = seen(&tiles, 5);
    let gone = tiles.windows.remove(1);
    tiles.drawn.remove(1);
    let frames = tiles.desk.cost(|| {
        gone.toplevel.destroy();
        gone.xdg.destroy();
        gone.surface.destroy();
        tiles.app.sync();
        (0..20).for_each(|_| tiles.desk.advance(ms(16)));
    });
    for frame in &frames.frames {
        assert_eq!(across(frame, 5).unwrap(), before);
    }
    tiles.desk.swipe_by((-40., 0.), ms(80));
    tiles.desk.advance(ms(16));
    assert_eq!(seen(&tiles, 5).0, before.0 - 128.);
    lift(&tiles.desk);
    tiles.rest();
}

#[test]
fn a_workspace_that_a_key_goes_to_takes_the_strip_out_of_the_fingers() {
    let mut tiles = strip(&["1280x800@60"], 4, 2);
    fingers(&tiles.desk);
    tiles.desk.swipe_by((-3. * WIDTH, 0.), ms(200));
    tiles.model.activate_workspace(tiles.next_workspace());
    tiles.shell.sync();
    tiles.desk.swipe_by((-WIDTH, 0.), ms(80));
    lift(&tiles.desk);
    assert!(!is_in_front(&mut tiles));
    tiles.use_window(1);
    assert!(is_in_front(&mut tiles));
    assert_eq!(left(&tiles, 1), 0.);
    let picture = tiles.desk.capture(1);
    assert_eq!([(5, 400), (1278, 400)].map(|(x, y)| picture.at(x, y)), [rgba(COLORS[0]), rgba(COLORS[1])]);
}
