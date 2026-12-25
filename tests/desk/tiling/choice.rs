//! A layout for a workspace and for a display, by the key that goes through them and by what the shell asks for.

use dwerg_test::Role;

use super::*;
use crate::windows::client::Part;

const SUPER: u32 = 125;
const T: u32 = 20;
const ESCAPE: u32 = 1;
const LEFT_ARROW: u32 = 105;
const RIGHT_ARROW: u32 = 106;
const SIZE: (i32, i32) = (200, 40);

fn key(tiles: &Tiles, code: u32, pressed: bool) {
    tiles.desk.control(&Command::Key { code, pressed });
}

/// Holds Super, presses these keys one after the other, and lets go.
fn choose(tiles: &mut Tiles, codes: &[u32]) {
    key(tiles, SUPER, true);
    codes.iter().for_each(|code| press(&tiles.desk, &[*code]));
    key(tiles, SUPER, false);
    tiles.answer();
    tiles.rest();
}

/// The layout of a workspace as the shell knows it, and whether it is its own.
fn told(tiles: &mut Tiles, workspace: u32) -> (String, bool) {
    tiles.shell.sync();
    let last = tiles.shell.last(&tiles.model, &format!("WorkspaceLayout {{ workspace: {workspace},")).unwrap();
    (last.split('"').nth(1).unwrap().to_owned(), last.ends_with("own: 1 }"))
}

fn selected(tiles: &mut Tiles) -> Vec<String> {
    tiles.shell.sync();
    let all = tiles.shell.told(&tiles.model).into_iter().filter(|told| told.starts_with("LayoutSelected"));
    all.map(|told| told.split('"').nth(1).unwrap().to_owned()).collect()
}

/// The workspace that an output shows.
fn shown(tiles: &mut Tiles, output: u32) -> u32 {
    tiles.shell.sync();
    let all = tiles.shell.told(&tiles.model);
    let of = |told: &&str| told.contains(&format!("output: {output},")) && told.ends_with("active: 1 }");
    let last = all.into_iter().filter(|told| told.starts_with("Workspace {")).rfind(of).unwrap();
    last.split(['{', ',', ':']).nth(2).unwrap().trim().parse().unwrap()
}

/// The surface with the layouts, with a picture.
fn switcher(tiles: &mut Tiles) -> Part {
    let part = tiles.shell.part(Role::Switcher, "window-layout", None, SIZE);
    tiles.shell.fill(&part, SIZE, GREEN);
    part
}

fn opened(tiles: &mut Tiles, part: &Part) -> bool {
    tiles.shell.sync();
    tiles.shell.last(&part.role, "Opened").is_some()
}

fn draw(tiles: &mut Tiles, part: &Part) {
    tiles.shell.sync();
    part.role.ready(tiles.shell.serial(&part.role));
    tiles.shell.fill(part, SIZE, GREEN);
}

#[test]
fn the_layout_changes_once_when_the_key_is_let_go() {
    let mut tiles = Tiles::new(&["1280x800@60"], "free", 2);
    let free = [1, 2].map(|number| place(&tiles.desk, number));
    let before = tiles.heard();
    key(&tiles, SUPER, true);
    for _ in 0..2 {
        press(&tiles.desk, &[T]);
        tiles.answer();
        tiles.rest();
        assert_eq!([1, 2].map(|number| place(&tiles.desk, number)), free, "on the way through");
    }
    assert_eq!(selected(&mut tiles), ["dwindle", "scrolling"]);
    key(&tiles, SUPER, false);
    tiles.answer();
    tiles.rest();
    assert_eq!([1, 2].map(|number| place(&tiles.desk, number)), [[0., 0., 640., 800.], [640., 0., 640., 800.]]);
    let sizes = tiles.windows.iter().zip(before).map(|(window, before)| {
        let sizes = tiles.sizes(window);
        sizes[before - 1..].windows(2).filter(|two| two[0] != two[1]).count() as u32
    });
    budget!("2S", "sizes-for-another-layout", sizes.max().unwrap());
    let workspace = shown(&mut tiles, 1);
    assert_eq!(told(&mut tiles, workspace), ("scrolling".into(), true));
    // After the last comes the first, and the windows are where they were.
    choose(&mut tiles, &[T]);
    assert_eq!([1, 2].map(|number| place(&tiles.desk, number)), free);
}

#[test]
fn the_arrows_go_both_ways_and_escape_leaves_all_as_it_was() {
    let mut tiles = Tiles::new(&["1280x800@60"], "dwindle", 2);
    let workspace = shown(&mut tiles, 1);
    choose(&mut tiles, &[T, LEFT_ARROW, LEFT_ARROW, RIGHT_ARROW]);
    assert_eq!(selected(&mut tiles), ["scrolling", "dwindle", "free", "dwindle"]);
    assert_eq!(told(&mut tiles, workspace), ("dwindle".into(), false), "the one it had is no choice");
    choose(&mut tiles, &[T, ESCAPE]);
    assert_eq!(told(&mut tiles, workspace), ("dwindle".into(), false));
    let heard = tiles.app.told(&tiles.app.keyboard).into_iter().filter(|told| told.starts_with("Key {"));
    let codes = [T, LEFT_ARROW, RIGHT_ARROW, ESCAPE].map(|code| format!("key: {code},"));
    assert!(!heard.into_iter().any(|told| codes.iter().any(|code| told.contains(code))), "the app hears of them");
    // They are the tiles' again.
    choose(&mut tiles, &[LEFT_ARROW]);
    assert_eq!(selected(&mut tiles).len(), 5);
}

#[test]
fn the_layouts_are_shown_only_to_somebody_who_holds_the_key() {
    let mut tiles = Tiles::new(&["1280x800@60"], "free", 2);
    let part = switcher(&mut tiles);
    choose(&mut tiles, &[T]);
    assert!(!opened(&mut tiles, &part), "a short press needs no picture");
    key(&tiles, SUPER, true);
    press(&tiles.desk, &[T]);
    draw(&mut tiles, &part);
    assert!(!opened(&mut tiles, &part));
    tiles.desk.advance(ms(160));
    assert!(opened(&mut tiles, &part));
    // A press beside it is no choice either.
    tiles.desk.control(&Command::Pointer { x: 10., y: 790. });
    tiles.desk.control(&Command::Button { code: LEFT, pressed: true });
    tiles.desk.control(&Command::Button { code: LEFT, pressed: false });
    key(&tiles, SUPER, false);
    tiles.rest();
    let workspace = shown(&mut tiles, 1);
    assert_eq!(told(&mut tiles, workspace), ("dwindle".into(), true));
    assert!(tiles.shell.last(&part.role, "Closed").is_some());
}

#[test]
fn a_picture_that_comes_after_the_key_was_let_go_is_not_shown() {
    let mut tiles = Tiles::new(&["1280x800@60"], "free", 1);
    choose(&mut tiles, &[T]);
    tiles.shell.sync();
    assert!(tiles.shell.last(&tiles.model, "Wanted { name: \"window-layout\"").is_some());
    let late = switcher(&mut tiles);
    tiles.rest();
    assert!(!opened(&mut tiles, &late));
}

#[test]
fn a_picture_that_is_made_while_the_key_is_held_opens() {
    let mut tiles = Tiles::new(&["1280x800@60"], "free", 1);
    key(&tiles, SUPER, true);
    press(&tiles.desk, &[T]);
    let part = switcher(&mut tiles);
    tiles.desk.advance(ms(16));
    assert!(opened(&mut tiles, &part));
    key(&tiles, SUPER, false);
    tiles.rest();
    tiles.shell.sync();
    assert!(tiles.shell.last(&part.role, "Closed").is_some());
}

#[test]
fn a_workspace_has_its_own_layout_or_that_of_its_display() {
    let mut tiles = Tiles::new(&["1280x800@60", "1280x800@60"], "free", 2);
    let [first, second] = [1, 2].map(|output| shown(&mut tiles, output));
    let next = tiles.next_workspace();
    let set = |tiles: &mut Tiles, output: u32, layout: Option<&str>| {
        tiles.model.set_output_layout(output, layout.map(Into::into));
        tiles.shell.sync();
        tiles.answer();
        tiles.rest();
    };
    set(&mut tiles, 1, Some("dwindle"));
    assert_eq!(told(&mut tiles, first), ("dwindle".into(), false));
    assert_eq!(told(&mut tiles, second), ("free".into(), false), "of another display");
    assert_eq!(place(&tiles.desk, 1), [0., 0., 640., 800.]);

    let own = |tiles: &mut Tiles, layout: Option<&str>| {
        tiles.model.set_workspace_layout(first, layout.map(Into::into));
        tiles.shell.sync();
        tiles.answer();
        tiles.rest();
    };
    own(&mut tiles, Some("scrolling"));
    assert_eq!(told(&mut tiles, first), ("scrolling".into(), true));
    own(&mut tiles, Some("of a plugin that is gone"));
    assert_eq!(told(&mut tiles, first), ("scrolling".into(), true));
    set(&mut tiles, 1, None);
    assert_eq!(told(&mut tiles, first), ("scrolling".into(), true), "its own stays");
    own(&mut tiles, None);
    assert_eq!(told(&mut tiles, first), ("free".into(), false));
    // One that has no windows has a layout too.
    set(&mut tiles, 2, Some("scrolling"));
    assert_eq!(told(&mut tiles, second), ("scrolling".into(), false));
    // One made later is told of with its layout, and a shell that comes later hears all of it.
    assert!(tiles.shell.last(&tiles.model, &format!("WorkspaceLayout {{ workspace: {next},")).is_some());
    let mut again = shell(&tiles.desk);
    let model = again.shell.as_ref().unwrap().get_desktop(&again.handle, ());
    again.sync();
    let line = format!("WorkspaceLayout {{ workspace: {second}, layout: \"scrolling\", own: 0 }}");
    assert_eq!(again.last(&model, &line), Some(&*line));
}
