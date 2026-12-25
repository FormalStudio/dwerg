//! The bar that shows where a strip is while it moves.

use dwerg_comp::control::Level;

use super::{
    swipes::{fingers, lift, strip},
    *,
};

const SCREEN: &str = "1280x800@60";
/// The bar on it, and the scale of eight columns of 640 in that.
const BAR: (u32, u32, u32) = (400, 880, 786);
const SCALE: f64 = 472. / 5120.;

/// Whether a pixel is one of a window behind the bar.
fn is_window(pixel: [u8; 4]) -> bool {
    COLORS.map(rgba).contains(&pixel)
}

/// Whether there is something of the bar.
fn is_there(tiles: &Tiles) -> bool {
    let picture = tiles.desk.capture(1);
    (BAR.0..BAR.1).any(|x| !is_window(picture.at(x, BAR.2)))
}

/// From where to where the lighter part goes that stands for the view, read above the columns.
fn view(tiles: &Tiles) -> (f64, f64) {
    let picture = tiles.desk.capture(1);
    let bright = |x: &u32| picture.at(*x, BAR.2 - 4 + 1)[..3].iter().map(|part| u32::from(*part)).max().unwrap() > 110;
    // The windows are seen beside its round ends.
    let inside = BAR.0 + 2..BAR.1 - 2;
    let first = inside.clone().find(bright).expect("nothing of the view");
    let last = inside.rev().find(bright).unwrap();
    (f64::from(first - BAR.0), f64::from(last + 1 - BAR.0))
}

#[test]
fn a_bar_comes_with_a_strip_that_moves_and_goes_a_second_after_it() {
    let mut tiles = strip(&[SCREEN, SCREEN], 8, 1);
    let other = tiles.desk.capture(2);
    assert!(!is_there(&tiles));
    tiles.use_window(6);
    tiles.desk.advance(ms(200));
    assert!(is_there(&tiles));
    assert_eq!(tiles.desk.capture(2).pixels, other.pixels, "only where the strip is");
    // The spring is there after less than a second, and more than that is left of the bar's own.
    tiles.desk.advance(ms(1_000));
    assert!(is_there(&tiles));
    tiles.rest();
    assert!(!is_there(&tiles));
    let rest = tiles.desk.cost(|| tiles.desk.advance(ms(10_000)));
    assert_eq!(rest.passes(), 0, "{:?}", rest.frames);
}

#[test]
fn the_part_in_view_goes_with_the_fingers_and_stays_in_the_bar() {
    let tiles = strip(&[SCREEN], 8, 1);
    fingers(&tiles.desk);
    tiles.desk.swipe_by((-16., 0.), ms(8));
    // The bar is there after 150 ms, and as long as the fingers are.
    tiles.desk.advance(ms(3_000));
    assert!(is_there(&tiles), "the fingers only rest");
    let start = view(&tiles).0;
    for step in 1..=4 {
        tiles.desk.swipe_by((-swipes::WIDTH / 2., 0.), ms(160));
        tiles.desk.advance(ms(32));
        let (from, to) = view(&tiles);
        let wanted = start + f64::from(step) * 640. * SCALE;
        assert!((from - wanted).abs() <= 2., "{step}: {from} and not {wanted}");
        assert!((to - from - 1280. * SCALE).abs() <= 7., "{step}: {from} to {to}");
    }
    // Far past the end.
    tiles.desk.swipe_by((-swipes::WIDTH * 4., 0.), ms(300));
    tiles.desk.advance(ms(32));
    let (_, to) = view(&tiles);
    assert!((470. ..=480.).contains(&to), "{to}");
    lift(&tiles.desk);
}

#[test]
fn a_strip_with_every_column_in_view_has_no_bar() {
    let mut tiles = strip(&[SCREEN], 2, 1);
    tiles.use_window(2);
    for _ in 0..10 {
        tiles.desk.advance(ms(16));
        assert!(!is_there(&tiles));
    }
}

#[test]
fn the_bar_leaves_with_its_workspace_and_in_the_overview() {
    let mut tiles = strip(&[SCREEN], 8, 1);
    let next = tiles.next_workspace();
    tiles.use_window(6);
    tiles.desk.advance(ms(200));
    assert!(is_there(&tiles));
    tiles.model.activate_workspace(next);
    tiles.shell.sync();
    tiles.desk.advance(ms(600));
    let empty = tiles.desk.capture(1);
    tiles.rest();
    assert!(empty.pixels == tiles.desk.capture(1).pixels, "nothing of it is left on the next workspace");

    tiles.use_window(1);
    tiles.desk.advance(ms(200));
    tiles.desk.control(&Command::Overview { view: 1 });
    tiles.desk.advance(ms(900));
    let overview = tiles.desk.capture(1);
    tiles.rest();
    assert!(overview.pixels == tiles.desk.capture(1).pixels, "nor in the overview");
}

#[test]
fn a_window_that_opens_out_of_view_lights_its_part() {
    let mut tiles = strip(&[SCREEN], 4, 1);
    let lit = |tiles: &Tiles| {
        let picture = tiles.desk.capture(1);
        let is_lit = |x: &u32| picture.at(*x, BAR.2)[..3] == [98, 160, 234];
        let first = (BAR.0..BAR.1).find(is_lit);
        first.map(|first| (first - BAR.0, (BAR.0..BAR.1).rfind(is_lit).unwrap() + 1 - BAR.0))
    };
    let open = |tiles: &mut Tiles| {
        let wish = Command::Wish { app: "quiet".into(), place: None, level: Level::Normal, listed: true, focus: false };
        tiles.desk.control(&wish);
        let window = tiles.app.bare_window();
        window.toplevel.set_app_id("quiet".into());
        tiles.windows.push(window);
        tiles.drawn.push((0, GREEN));
        tiles.answer();
        tiles.desk.advance(ms(200));
        let lit = lit(tiles);
        tiles.answer();
        tiles.rest();
        lit
    };
    assert_eq!(open(&mut tiles), None, "beside the first one it is in view");
    tiles.use_window(5);
    tiles.rest();
    // The third of six columns of 640.
    let (from, to) = open(&mut tiles).expect("a part is lit");
    let scale = 472. / 3840.;
    let wanted = [4. + 1280. * scale, 4. + 1920. * scale];
    assert!((f64::from(from) - wanted[0]).abs() < 3. && (f64::from(to) - wanted[1]).abs() < 3., "{from} to {to}");
    assert!(lit(&tiles).is_none(), "it goes with the bar");
}

#[test]
fn how_the_bar_looks() {
    let mut tiles = strip(&["960x400@60"], 6, 1);
    tiles.use_window(4);
    tiles.desk.advance(ms(1_000));
    golden!("2S", "bar", tiles.desk.capture(1));
}
