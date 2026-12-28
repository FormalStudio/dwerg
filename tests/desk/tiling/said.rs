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

#[test]
fn a_display_has_the_layout_that_the_file_has_for_its_monitor() {
    let mut tiles = Tiles::new(&["1280x800@60"], "free", 2);
    let mine = "[[display]]\nmodel = \"Headless 1\"\nlayout = \"dwindle\"\n";
    say(&mut tiles, mine);
    assert_eq!(places(&tiles), [[0., 0., 640., 800.], [640., 0., 640., 800.]]);

    // The shell can set another one over it, and take that back.
    for (layout, width) in [(Some("scrolling"), 640.), (Some("free"), 300.), (None, 640.)] {
        tiles.model.set_output_layout(1, layout.map(Into::into));
        tiles.shell.sync();
        tiles.answer();
        tiles.rest();
        assert_eq!(place(&tiles.desk, 2)[2], width, "{layout:?}");
    }

    // One for a monitor that comes later: the windows that go there get one size, that of its layout.
    say(&mut tiles, &format!("{mine}[[display]]\nconnector = \"HEADLESS-2\"\nlayout = \"scrolling\""));
    let heard = tiles.heard();
    tiles.desk.control(&Command::Swap { output: 1, by: "1600x1000@60".into() });
    tiles.answer();
    tiles.rest();
    assert_eq!(places::<2>(&tiles).map(|[_, _, width, height]| (width, height)), [(800., 1000.); 2]);
    assert_eq!(tiles.heard().iter().zip(heard).map(|(now, was)| now - was).collect::<Vec<_>>(), [1, 1]);
}

#[test]
fn a_restored_maximized_app_starts_in_its_column_but_can_maximize_afterwards() {
    let mut tiles = Tiles::with(&["1280x800"], "tiling.layout = 'scrolling'\ntiling.outer-gap = 8", 0);
    let window = tiles.app.bare_window();
    window.toplevel.set_maximized();
    tiles.windows.push(window);
    tiles.drawn.push((0, BLUE));
    tiles.answer();
    tiles.rest();
    let [_, y, w, h] = place(&tiles.desk, 1);
    assert_eq!((y, h), (8., 784.));
    assert!(w < 1280.);
    tiles.windows[0].toplevel.set_maximized();
    tiles.answer();
    tiles.rest();
    assert_eq!(place(&tiles.desk, 1), [0., 0., 1280., 800.]);
}
