//! A layout for a workspace and for a display, by the key that goes through them and by what the shell asks for.

use dwerg_protocol::client::dwerg_desktop_v1::WindowState;
use dwerg_test::Role;

use super::*;
use crate::windows::client::Part;

const SUPER: u32 = 125;
const T: u32 = 20;
const ESCAPE: u32 = 1;
const LEFT_ARROW: u32 = 105;
const RIGHT_ARROW: u32 = 106;
const UP_ARROW: u32 = 103;
const DOWN_ARROW: u32 = 108;
const END: u32 = 107;
const RIGHT_BUTTON: u32 = 0x111;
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
fn the_arrows_go_the_way_they_point_when_the_row_begins_at_the_right() {
    let mut tiles = Tiles::new(&["1280x800@60"], "dwindle", 1);
    tiles.model.set_direction(1);
    tiles.shell.sync();
    choose(&mut tiles, &[T, LEFT_ARROW, RIGHT_ARROW, RIGHT_ARROW, ESCAPE]);
    assert_eq!(selected(&mut tiles), ["scrolling", "free", "scrolling", "dwindle"]);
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
fn a_picture_that_is_made_while_the_key_is_held_opens_when_it_is_time() {
    let mut tiles = Tiles::new(&["1280x800@60"], "free", 1);
    key(&tiles, SUPER, true);
    press(&tiles.desk, &[T]);
    tiles.desk.advance(ms(60));
    let part = switcher(&mut tiles);
    tiles.desk.advance(ms(64));
    assert!(!opened(&mut tiles, &part), "the first one waits as long as every other");
    tiles.desk.advance(ms(48));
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

/// Holds Super and has the layouts on the screen, with the next one selected.
fn hold(tiles: &mut Tiles, part: &Part) {
    key(tiles, SUPER, true);
    press(&tiles.desk, &[T]);
    draw(tiles, part);
    tiles.desk.advance(ms(200));
    assert!(opened(tiles, part));
}

fn is_open(tiles: &mut Tiles, part: &Part) -> bool {
    tiles.shell.sync();
    let all = tiles.shell.told(&part.role);
    let last = all.into_iter().rfind(|told| told.starts_with("Opened") || told.starts_with("Closed"));
    last.is_some_and(|told| told.starts_with("Opened"))
}

fn button(tiles: &Tiles, pressed: bool) {
    tiles.desk.control(&Command::Button { code: LEFT, pressed });
}

#[test]
fn a_display_without_a_window_is_the_one_that_gets_a_layout_when_it_is_in_use() {
    let mut tiles = Tiles::new(&["1280x800@60", "1280x800@60"], "free", 1);
    let part = switcher(&mut tiles);
    let [first, second] = [1, 2].map(|output| shown(&mut tiles, output));
    // The pointer stays on the first one.
    tiles.desk.control(&Command::Pointer { x: 100., y: 790. });
    tiles.model.activate_workspace(second);
    tiles.shell.sync();
    hold(&mut tiles, &part);
    let on = tiles.desk.report().surfaces.iter().find(|s| s.name == "window-layout").unwrap().output;
    assert_eq!(on, 2);
    key(&tiles, SUPER, false);
    tiles.rest();
    assert_eq!(told(&mut tiles, second), ("dwindle".into(), true));
    assert_eq!(told(&mut tiles, first), ("free".into(), false));
}

#[test]
fn a_key_that_is_lost_chooses_nothing() {
    let mut tiles = Tiles::new(&["1280x800@60"], "free", 1);
    let part = switcher(&mut tiles);
    let workspace = shown(&mut tiles, 1);
    hold(&mut tiles, &part);
    tiles.desk.control(&Command::KeyLost { code: SUPER });
    tiles.rest();
    assert_eq!(told(&mut tiles, workspace), ("free".into(), false));
    assert!(!is_open(&mut tiles, &part));
}

#[test]
fn another_shortcut_leaves_the_choice_and_does_what_it_does() {
    let mut tiles = Tiles::new(&["1280x800@60"], "dwindle", 2);
    let _other = super::swipes::destination(&mut tiles, 1);
    let part = switcher(&mut tiles);
    let workspace = shown(&mut tiles, 1);
    // Up and down are none here.
    hold(&mut tiles, &part);
    press(&tiles.desk, &[UP_ARROW]);
    press(&tiles.desk, &[DOWN_ARROW]);
    assert!(is_open(&mut tiles, &part));
    press(&tiles.desk, &[END]);
    tiles.rest();
    assert!(!is_open(&mut tiles, &part));
    assert_ne!(shown(&mut tiles, 1), workspace, "to the last workspace");
    key(&tiles, SUPER, false);
    tiles.rest();
    assert_eq!(told(&mut tiles, workspace), ("dwindle".into(), false));
    let now = shown(&mut tiles, 1);
    assert_eq!(told(&mut tiles, now), ("dwindle".into(), false));
}

#[test]
fn a_press_on_a_window_leaves_the_choice() {
    let mut tiles = Tiles::new(&["1280x800@60"], "dwindle", 1);
    let part = switcher(&mut tiles);
    let workspace = shown(&mut tiles, 1);
    tiles.desk.control(&Command::Pointer { x: 100., y: 700. });
    // Its menu, and the window itself.
    for code in [RIGHT_BUTTON, LEFT] {
        hold(&mut tiles, &part);
        assert!(is_open(&mut tiles, &part), "{code}");
        tiles.desk.control(&Command::Button { code, pressed: true });
        tiles.rest();
        assert!(!is_open(&mut tiles, &part), "{code}");
        key(&tiles, SUPER, false);
        tiles.desk.control(&Command::Button { code, pressed: false });
        tiles.rest();
        assert_eq!(told(&mut tiles, workspace), ("dwindle".into(), false), "{code}");
    }
}

#[test]
fn a_workspace_that_leaves_takes_the_choice_along() {
    let mut tiles = Tiles::new(&["1280x800@60"], "free", 1);
    let part = switcher(&mut tiles);
    let workspace = shown(&mut tiles, 1);
    hold(&mut tiles, &part);
    tiles.model.activate_workspace(tiles.next_workspace());
    tiles.shell.sync();
    assert!(!is_open(&mut tiles, &part));
    key(&tiles, SUPER, false);
    tiles.rest();
    assert_eq!(told(&mut tiles, workspace), ("free".into(), false));
}

#[test]
fn with_the_button_down_the_click_decides_and_not_the_key() {
    let mut tiles = Tiles::new(&["1280x800@60"], "free", 1);
    let part = switcher(&mut tiles);
    let workspace = shown(&mut tiles, 1);
    tiles.desk.control(&Command::Pointer { x: 640., y: 400. });
    for clicks in [true, false] {
        hold(&mut tiles, &part);
        let before = told(&mut tiles, workspace);
        button(&tiles, true);
        key(&tiles, SUPER, false);
        tiles.rest();
        assert_eq!(told(&mut tiles, workspace), before, "the button is still down");
        assert!(is_open(&mut tiles, &part));
        button(&tiles, false);
        if clicks {
            tiles.model.set_workspace_layout(workspace, Some("scrolling".into()));
        }
        draw(&mut tiles, &part);
        tiles.rest();
        // Next to all of them it is none.
        assert_eq!(told(&mut tiles, workspace), ("scrolling".into(), true));
        assert!(!is_open(&mut tiles, &part));
    }
}

#[test]
fn a_dialog_and_the_lock_end_the_choice() {
    let mut tiles = Tiles::new(&["1280x800@60"], "free", 1);
    let part = switcher(&mut tiles);
    let workspace = shown(&mut tiles, 1);
    hold(&mut tiles, &part);
    let dialog = tiles.shell.part(Role::Dialog, "question", None, (100, 100));
    tiles.shell.fill(&dialog, (100, 100), GREEN);
    dialog.role.open();
    dialog.surface.commit();
    tiles.shell.sync();
    assert!(!is_open(&mut tiles, &part));
    key(&tiles, SUPER, false);
    tiles.rest();
    assert_eq!(told(&mut tiles, workspace), ("free".into(), false));
    dialog.role.close();
    tiles.shell.sync();
    tiles.rest();

    hold(&mut tiles, &part);
    tiles.desk.control(&Command::Lock(true));
    assert!(!is_open(&mut tiles, &part));
    key(&tiles, SUPER, false);
    tiles.rest();
    assert_eq!(told(&mut tiles, workspace), ("free".into(), false));
}

#[test]
fn the_layouts_do_not_open_without_their_key() {
    let mut tiles = Tiles::new(&["1280x800@60"], "free", 1);
    let part = switcher(&mut tiles);
    tiles.model.toggle_surface("window-layout".into());
    tiles.shell.sync();
    assert_eq!(tiles.shell.last(&part.role, "Update"), None, "it is not even asked for a picture");
    tiles.rest();
    assert!(!opened(&mut tiles, &part));
}

#[test]
fn a_click_on_the_layout_in_use_is_no_choice() {
    let mut tiles = Tiles::new(&["1280x800@60"], "dwindle", 1);
    let part = switcher(&mut tiles);
    let workspace = shown(&mut tiles, 1);
    hold(&mut tiles, &part);
    tiles.model.set_workspace_layout(workspace, Some("dwindle".into()));
    tiles.shell.sync();
    key(&tiles, SUPER, false);
    tiles.rest();
    assert!(!is_open(&mut tiles, &part));
    assert_eq!(told(&mut tiles, workspace), ("dwindle".into(), false));
}

/// Maximized, fullscreen and minimized ones too.
#[test]
fn through_all_layouts_and_back_every_window_is_as_it_was() {
    let mut tiles = Tiles::new(&["1280x800@60"], "free", 5);
    for (number, state) in [(1, WindowState::Maximized), (2, WindowState::Fullscreen), (3, WindowState::Minimized)] {
        tiles.model.set_window_state(number, state, 1);
        tiles.shell.sync();
        tiles.answer();
        tiles.rest();
    }
    let all = |tiles: &mut Tiles| {
        tiles.shell.sync();
        [1, 2, 3, 4, 5].map(|number| {
            let is = tiles.shell.last(&tiles.model, &format!("Window {{ window: {number},")).unwrap().to_owned();
            (place(&tiles.desk, number), is)
        })
    };
    let before = all(&mut tiles);
    for layout in ["dwindle", "scrolling", "free"] {
        choose(&mut tiles, &[T]);
        let workspace = shown(&mut tiles, 1);
        assert_eq!(told(&mut tiles, workspace).0, layout);
        assert_eq!(all(&mut tiles).map(|(_, is)| is), before.clone().map(|(_, is)| is), "{layout}");
    }
    assert_eq!(all(&mut tiles), before);
    // And each has its own place under what it was.
    for (number, state) in [(1, WindowState::Maximized), (2, WindowState::Fullscreen)] {
        tiles.model.set_window_state(number, state, 0);
        tiles.shell.sync();
        tiles.answer();
        tiles.rest();
        assert!(place(&tiles.desk, number)[2] < 1280., "{number}");
    }
}

/// What the shell was asked to write, by the number of the workspace.
fn saves(tiles: &mut Tiles) -> Vec<(u32, Option<String>)> {
    tiles.shell.sync();
    let all = tiles.shell.told(&tiles.model).into_iter().filter(|told| told.starts_with("SaveWorkspaceLayout"));
    let number = |told: &str| told.split_once("number: ").unwrap().1.split(',').next().unwrap().parse().unwrap();
    all.map(|told| (number(told), told.split('"').nth(1).map(ToOwned::to_owned))).collect()
}

#[test]
fn a_choice_for_a_numbered_workspace_is_to_be_written_and_no_other() {
    let mut tiles = Tiles::new(&["1280x800@60"], "free", 1);
    let workspace = shown(&mut tiles, 1);
    choose(&mut tiles, &[T]);
    assert_eq!((told(&mut tiles, workspace), saves(&mut tiles)), (("dwindle".into(), true), vec![]));

    // With a number the settings say what it has, and they say nothing yet.
    let settings = |tiles: &Tiles, more: &str| {
        tiles.desk.control(&Command::Settings { toml: format!("workspaces.count = 3\n{more}") });
    };
    settings(&tiles, "");
    assert_eq!(told(&mut tiles, workspace), ("free".into(), false));
    choose(&mut tiles, &[T]);
    let mut wanted = vec![(1, Some("dwindle".to_owned()))];
    assert_eq!((told(&mut tiles, workspace), saves(&mut tiles)), (("dwindle".into(), true), wanted.clone()));
    // Something else in the file changes before that is there.
    settings(&tiles, "tiling.gap = 8");
    assert_eq!(told(&mut tiles, workspace), ("dwindle".into(), true));
    settings(&tiles, "[[workspaces.layout]]\nworkspace = 1\nlayout = \"dwindle\"");
    assert_eq!(told(&mut tiles, workspace), ("dwindle".into(), true));
    // By hand.
    settings(&tiles, "[[workspaces.layout]]\nworkspace = 1\nlayout = \"scrolling\"");
    assert_eq!((told(&mut tiles, workspace), saves(&mut tiles)), (("scrolling".into(), true), wanted.clone()));

    // As its display, which it is asked for twice.
    for _ in 0..2 {
        tiles.model.set_workspace_layout(workspace, None);
    }
    wanted.push((1, None));
    assert_eq!((told(&mut tiles, workspace), saves(&mut tiles)), (("free".into(), false), wanted.clone()));
    let third = |told: &&str| told.starts_with("Workspace {") && told.contains("index: 2,");
    let third = tiles.shell.told(&tiles.model).into_iter().rfind(third).unwrap();
    let third = third.split(['{', ',', ':']).nth(2).unwrap().trim().parse().unwrap();
    tiles.model.set_workspace_layout(third, Some("scrolling".into()));
    let number = saves(&mut tiles).last().unwrap().clone();
    assert_eq!(number, (3, Some("scrolling".into())));
}

#[test]
fn the_menu_of_the_desktop_waits_for_a_dialog_and_the_lock() {
    let mut tiles = Tiles::new(&["1280x800@60"], "free", 0);
    let menus = |tiles: &mut Tiles| {
        tiles.desk.control(&Command::Pointer { x: 900., y: 700. });
        for pressed in [true, false] {
            tiles.desk.control(&Command::Button { code: RIGHT_BUTTON, pressed });
        }
        tiles.shell.sync();
        tiles.shell.told(&tiles.model).iter().filter(|told| told.starts_with("DesktopMenu")).count()
    };
    assert_eq!(menus(&mut tiles), 1);
    let dialog = tiles.shell.part(Role::Dialog, "question", None, (100, 100));
    tiles.shell.fill(&dialog, (100, 100), GREEN);
    dialog.role.open();
    dialog.surface.commit();
    tiles.shell.sync();
    tiles.rest();
    assert_eq!(menus(&mut tiles), 1, "a dialog is open");
    dialog.role.close();
    tiles.shell.sync();
    tiles.rest();
    assert_eq!(menus(&mut tiles), 2);
    tiles.desk.control(&Command::Lock(true));
    tiles.rest();
    assert_eq!(menus(&mut tiles), 2, "the session is locked");
}
