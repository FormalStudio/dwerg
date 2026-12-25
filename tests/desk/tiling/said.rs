//! What the user's file says of tiles and columns, changed while windows are open.

use super::*;

fn say(tiles: &mut Tiles, toml: &str) {
    tiles.desk.control(&Command::Settings { toml: toml.into() });
    tiles.answer();
    tiles.rest();
}

fn places<const N: usize>(tiles: &Tiles) -> [[f64; 4]; N] {
    std::array::from_fn(|at| place(&tiles.desk, at as u32 + 1))
}

#[test]
fn gaps_are_between_windows_and_at_the_edges_and_go_again() {
    let mut tiles = Tiles::new(&["1280x800@60"], "dwindle", 3);
    let before: [_; 3] = places(&tiles);
    say(&mut tiles, "[tiling]\nlayout = \"dwindle\"\ngap = 8\nouter-gap = 16");
    let with = [[16., 16., 620., 768.], [644., 16., 620., 380.], [644., 404., 620., 380.]];
    assert_eq!(places(&tiles), with);
    say(&mut tiles, "tiling.layout = \"dwindle\"");
    assert_eq!(places(&tiles), before);
}

#[test]
fn columns_are_as_wide_and_stand_where_the_file_has_them() {
    let mut tiles = Tiles::new(&["1280x800@60"], "scrolling", 2);
    let widths = |tiles: &Tiles| places::<3>(tiles).map(|[_, _, width, _]| width);
    say(&mut tiles, "[tiling]\nlayout = \"scrolling\"\ncolumn-width = 0.4\nwidths = [0.8, 0.25]");
    tiles.open();
    tiles.rest();
    assert_eq!(widths(&tiles), [640., 640., 512.], "only a new one has the new width");
    for width in [1024., 320., 1024.] {
        direction::key(&mut tiles, "Super+r");
        assert_eq!(widths(&tiles), [640., 640., width]);
    }
    tiles.use_window(2);
    tiles.rest();
    assert_eq!(place(&tiles.desk, 2)[0], 0.);
    tiles.use_window(1);
    tiles.rest();
    say(&mut tiles, "[tiling]\nlayout = \"scrolling\"\nfollow = \"centre\"");
    tiles.use_window(2);
    tiles.rest();
    assert_eq!(place(&tiles.desk, 2)[0], 320.);
}
