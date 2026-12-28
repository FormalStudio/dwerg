//! Keys that go to a tile, or take a window there.

use super::*;

pub fn key(tiles: &mut Tiles, shortcut: &str) {
    press(&tiles.desk, &keys(&shortcut.parse().unwrap()));
    tiles.answer();
    tiles.rest();
}

fn focus(tiles: &Tiles) -> u32 {
    tiles.desk.report().windows.last().unwrap().0
}

/// Left and top of windows 1 to `count`.
fn spots(tiles: &Tiles, count: u32) -> Vec<(f64, f64)> {
    (1..=count).map(|number| place(&tiles.desk, number)).map(|[x, y, ..]| (x, y)).collect()
}

#[test]
fn the_focus_goes_to_the_tile_on_a_side_and_from_the_last_one_to_the_display() {
    let mut tiles = Tiles::new(&["1280x800@60", "1280x800@60"], "dwindle", 3);
    assert_eq!(spots(&tiles, 3), [(0., 0.), (640., 0.), (640., 400.)]);
    for (shortcut, to) in [("Super+Up", 2), ("Super+Left", 1), ("Super+Left", 1), ("Super+Right", 2)] {
        key(&mut tiles, shortcut);
        assert_eq!(focus(&tiles), to, "{shortcut}");
    }
    // A window there, and back to where the focus was.
    key(&mut tiles, "Super+Ctrl+Shift+Right");
    assert_eq!((focus(&tiles), place(&tiles.desk, 2)[0]), (2, 1280.));
    assert_eq!(spots(&tiles, 1), [(0., 0.)]);
    key(&mut tiles, "Super+Left");
    assert_ne!(focus(&tiles), 2);
    key(&mut tiles, "Super+Right");
    key(&mut tiles, "Super+Right");
    assert_eq!(focus(&tiles), 2);
}

#[test]
fn no_key_leads_to_a_display_that_is_dark() {
    let mut tiles = Tiles::new(&["1280x800@60", "1280x800@60"], "dwindle", 1);
    tiles.desk.control(&Command::Lose { output: 2 });
    for shortcut in ["Super+Right", "Super+Shift+Right", "Super+Ctrl+Shift+Right"] {
        press(&tiles.desk, &keys(&shortcut.parse().unwrap()));
        tiles.answer();
        assert_eq!(tiles.desk.report().outputs.len(), 2, "{shortcut} does not end the wait");
        assert_eq!((focus(&tiles), place(&tiles.desk, 1)[0]), (1, 0.), "{shortcut}");
    }
}

#[test]
fn a_window_moves_past_a_tile_and_then_to_the_display() {
    let mut tiles = Tiles::new(&["1280x800@60", "1280x800@60"], "scrolling", 2);
    assert_eq!(spots(&tiles, 2), [(0., 0.), (640., 0.)]);
    tiles.use_window(1);
    key(&mut tiles, "Super+Shift+Right");
    assert_eq!(spots(&tiles, 2), [(640., 0.), (0., 0.)]);
    key(&mut tiles, "Super+Shift+Right");
    assert!(place(&tiles.desk, 1)[0] >= 1280., "{:?}", spots(&tiles, 2));
    assert_eq!(focus(&tiles), 1);
    key(&mut tiles, "Super+Shift+Left");
    assert!(place(&tiles.desk, 1)[0] < 1280.);
}

#[test]
fn columns_take_windows_in_and_go_through_the_widths() {
    let mut tiles = Tiles::new(&["1200x800@60"], "scrolling", 3);
    key(&mut tiles, "Super+Ctrl+Left");
    assert_eq!(place(&tiles.desk, 3)[1..], [400., 600., 400.], "under the second one");
    key(&mut tiles, "Super+Up");
    assert_eq!(focus(&tiles), 2);
    key(&mut tiles, "Super+Ctrl+Right");
    assert_eq!(place(&tiles.desk, 2)[1..], [0., 600., 800.]);
    let mut widths = Vec::new();
    for shortcut in ["Super+r", "Super+r", "Super+r", "Super+Shift+r"] {
        key(&mut tiles, shortcut);
        widths.push(place(&tiles.desk, 2)[2]);
    }
    assert_eq!(widths, [800., 1200., 400., 1200.]);
}

#[test]
fn a_window_leaves_the_tiles_and_comes_back() {
    let mut tiles = Tiles::new(&["1280x800@60"], "dwindle", 2);
    let was = spots(&tiles, 2);
    key(&mut tiles, "Super+Shift+t");
    assert_eq!(place(&tiles.desk, 1), [0., 0., 1280., 800.]);
    assert_eq!(place(&tiles.desk, 2)[2..], [300., 200.]);
    key(&mut tiles, "Super+Shift+t");
    assert_eq!(spots(&tiles, 2), was);
    // Among free windows the same keys mean what they mean in GNOME.
    tiles.desk.control(&Command::Settings { toml: String::new() });
    tiles.answer();
    key(&mut tiles, "Super+Left");
    assert_eq!(place(&tiles.desk, 2), [0., 0., 640., 800.]);
}

#[test]
fn keyboard_focus_glides_to_the_tile_until_the_mouse_takes_over() {
    let settings = "tiling.layout='scrolling'\nwindows.pointer-follows-focus=true\nkeys.lock=['Super+Ctrl+l']\nkeys.focus-right=['Super+l']";
    let mut tiles = Tiles::with(&["1200x800"], settings, 2);
    let at = |x, y| Command::Pointer { x, y };
    tiles.desk.control(&at(950., 400.));
    press(&tiles.desk, &keys(&"Super+Left".parse().unwrap()));
    tiles.desk.advance(ms(80));
    let x = tiles.desk.report().pointer.0;
    assert!((301.0..949.0).contains(&x), "{x}");
    tiles.desk.control(&at(100., 150.));
    tiles.rest();
    assert_eq!(tiles.desk.report().pointer, (100., 150.));
    key(&mut tiles, "Super+l");
    assert_eq!(focus(&tiles), 2);
    assert_eq!(tiles.desk.report().pointer, (900., 400.));
    tiles.desk.control(&Command::Settings { toml: "tiling.layout='scrolling'".into() });
    key(&mut tiles, "Super+Left");
    assert_eq!(tiles.desk.report().pointer, (900., 400.));
}
