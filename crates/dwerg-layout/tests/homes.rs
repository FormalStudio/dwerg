//! What goes where when a display goes, and what goes back when it returns.

#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

mod common;

use std::collections::BTreeMap;

use common::{Random, o, output, w, window};
use dwerg_layout::{
    Arrangement, Command, Count, Desktop, Displays, Dwindle, Layout, NewWindow, Node, Output, OutputId, Rect, Rules,
    Scrolling, Size, Spot, Tile, WindowId, WindowState, WorkspaceId,
};

const TILES: [Tile; 4] = [Tile::Left, Tile::Right, Tile::TopLeft, Tile::Bottom];

fn output_of(desktop: &Desktop, id: u32) -> u32 {
    let on = desktop.window(w(id)).unwrap().workspace;
    desktop.outputs().find(|output| desktop.workspaces(output.id).any(|w| w.id == on)).unwrap().id.raw()
}

/// The output of a window, and the place of its workspace there from 1 on.
fn at(desktop: &Desktop, id: u32) -> (u32, usize) {
    let (output, on) = (output_of(desktop, id), desktop.window(w(id)).unwrap().workspace);
    (output, 1 + desktop.workspaces(o(output)).position(|w| w.id == on).unwrap())
}

fn there(desktop: &mut Desktop, outputs: &[u32]) {
    desktop.apply(Command::SetOutputs(outputs.iter().map(|raw| output(*raw)).collect()));
}

/// Two displays with a window on each, and the second window of the first display on its second workspace.
fn two(displays: Displays, count: Count) -> Desktop {
    let mut desktop = common::desktop(2, Rules { displays, count, ..Rules::default() });
    for (id, on) in [(1, 1), (2, 1), (3, 2)] {
        desktop.apply(Command::AddWindow(NewWindow { output: Some(o(on)), ..window(id) }));
    }
    let second = desktop.workspaces(o(1)).nth(1).unwrap().id;
    desktop.apply(Command::MoveToWorkspace { window: w(2), workspace: second });
    desktop
}

fn all(desktop: &Desktop) -> Vec<(u32, usize)> {
    desktop.all_windows().map(|window| at(desktop, window.id.raw())).collect()
}

fn index(desktop: &Desktop, output: u32) -> usize {
    let active = desktop.active_workspace(o(output));
    1 + desktop.workspaces(o(output)).position(|w| Some(w.id) == active).unwrap()
}

#[test]
fn the_primary_display_goes_and_returns() {
    for count in [Count::Dynamic, Count::Fixed(9)] {
        let mut desktop = two(Displays::Primary, count);
        there(&mut desktop, &[2]);
        assert_eq!(all(&desktop), [(2, 1), (2, 2), (2, 1)], "the window that was here joins the number that was shown");
        desktop.apply(Command::AddWindow(window(4)));
        there(&mut desktop, &[1, 2]);
        assert_eq!(all(&desktop), [(1, 1), (1, 2), (2, 1), (1, 1)]);
    }
}

#[test]
fn a_secondary_display_goes_and_returns() {
    for (displays, index) in [(Displays::Primary, 1), (Displays::Together, 1), (Displays::Separate, 3)] {
        let mut desktop = two(displays, Count::Dynamic);
        there(&mut desktop, &[1]);
        assert_eq!(all(&desktop), [(1, 1), (1, 2), (1, index)], "{displays:?}");
        desktop.apply(Command::ActivateWindow(w(3)));
        desktop.apply(Command::AddWindow(window(4)));
        there(&mut desktop, &[1, 2]);
        // On a workspace that came here whole it goes along, and else it stays.
        let new = if displays == Displays::Separate { (2, 1) } else { (1, 1) };
        assert_eq!(all(&desktop), [(1, 1), (1, 2), (2, 1), new], "{displays:?}");
    }
}

#[test]
fn a_number_is_the_same_on_a_display_that_returns() {
    let mut desktop = two(Displays::Together, Count::Fixed(4));
    let third = desktop.workspaces(o(2)).nth(2).unwrap().id;
    desktop.apply(Command::MoveToWorkspace { window: w(3), workspace: third });
    let before = all(&desktop);
    for gone in [[2], [1]] {
        there(&mut desktop, &gone);
        assert_eq!(desktop.workspaces(o(gone[0])).count(), 4);
        assert_eq!(all(&desktop).iter().map(|at| at.1).collect::<Vec<_>>(), [1, 2, 3]);
    }
    there(&mut desktop, &[1, 2]);
    assert_eq!(all(&desktop), before);
}

#[test]
fn a_display_shows_what_it_showed_or_what_the_user_went_to_since() {
    for visits in [false, true] {
        let mut desktop = two(Displays::Separate, Count::Dynamic);
        let row: Vec<_> = desktop.workspaces(o(1)).map(|w| w.id).collect();
        desktop.apply(Command::ActivateWorkspace(row[1]));
        desktop.apply(Command::ActivateWindow(w(3)));
        there(&mut desktop, &[2]);
        assert_eq!(at(&desktop, 3), (2, 1));
        assert_eq!(index(&desktop, 2), 1, "the user works here");
        if visits {
            desktop.apply(Command::ActivateWorkspace(row[0]));
        }
        there(&mut desktop, &[1, 2]);
        assert_eq!((index(&desktop, 1), index(&desktop, 2)), (if visits { 1 } else { 2 }, 1));
        assert_eq!(desktop.workspaces(o(1)).map(|w| w.id).collect::<Vec<_>>(), row);
    }
}

#[test]
fn a_window_belongs_where_the_user_put_it_since() {
    let mut desktop = two(Displays::Primary, Count::Fixed(4));
    let row: Vec<_> = desktop.workspaces(o(1)).map(|w| w.id).collect();
    desktop.apply(Command::AddWindow(NewWindow { output: Some(o(2)), ..window(4) }));
    there(&mut desktop, &[1]);
    desktop.apply(Command::MoveToWorkspace { window: w(3), workspace: row[2] });
    desktop.apply(Command::MoveToWorkspace { window: w(3), workspace: row[0] });
    there(&mut desktop, &[1, 2]);
    assert_eq!((at(&desktop, 3), at(&desktop, 4)), ((1, 1), (2, 1)));
}

#[test]
fn a_dialog_that_was_opened_since_goes_along() {
    let mut desktop = two(Displays::Primary, Count::Dynamic);
    there(&mut desktop, &[1]);
    desktop.apply(Command::AddWindow(NewWindow { parent: Some(w(3)), ..window(4) }));
    there(&mut desktop, &[1, 2]);
    assert_eq!((at(&desktop, 3), at(&desktop, 4)), ((2, 1), (2, 1)));
}

#[test]
fn a_window_goes_back_in_its_new_state_and_size() {
    let mut desktop = two(Displays::Primary, Count::Dynamic);
    let on = desktop.window(w(3)).unwrap().workspace;
    desktop.apply(Command::Put { window: w(3), on, spot: Spot::Edge(Tile::Left) });
    let own = desktop.window(w(3)).unwrap().restore;
    there(&mut desktop, &[1]);
    assert_eq!(desktop.tile(w(3)), Some(Tile::Left));
    let on = desktop.window(w(3)).unwrap().workspace;
    let mut right = desktop.clone();
    right.apply(Command::Put { window: w(3), on, spot: Spot::Edge(Tile::Right) });
    there(&mut right, &[1, 2]);
    assert_eq!((right.tile(w(3)), right.window(w(3)).unwrap().restore), (Some(Tile::Right), own));

    desktop.apply(Command::SetState { window: w(3), state: WindowState { maximized: true, ..Default::default() } });
    there(&mut desktop, &[1, 2]);
    assert_eq!(desktop.window(w(3)).unwrap().rect, desktop.work_area(o(2)).unwrap());
    desktop.apply(Command::SetState { window: w(3), state: WindowState::default() });
    assert_eq!(desktop.tile(w(3)), Some(Tile::Left));
}

/// Where a window is, whatever number its workspace has now.
type Place = (OutputId, usize, Rect, Option<Rect>, WindowState, Option<Tile>, Vec<WindowId>);

/// The windows that were there from the beginning.
fn places(desktop: &Desktop) -> BTreeMap<WindowId, Place> {
    let first = |id: &WindowId| id.raw() <= 10;
    let mut places = BTreeMap::new();
    for output in desktop.outputs() {
        let used = desktop.workspaces(output.id).filter(|w| w.windows.iter().any(first));
        for (index, workspace) in used.enumerate() {
            for id in workspace.windows.iter().copied().filter(first) {
                let window = desktop.window(id).unwrap();
                let order = workspace.windows.iter().copied().filter(first).collect();
                let tile = desktop.tile(id);
                places.insert(id, (output.id, index, window.rect, window.restore, window.state, tile, order));
            }
        }
    }
    places
}

fn somewhere(random: &mut Random, desktop: &Desktop) -> Option<WorkspaceId> {
    let all: Vec<_> = desktop.outputs().flat_map(|output| desktop.workspaces(output.id)).map(|w| w.id).collect();
    random.pick(&all)
}

/// What a user does with other windows than the first ones.
fn use_it(random: &mut Random, desktop: &mut Desktop) {
    let id = 11 + random.below(5);
    let Some(workspace) = somewhere(random, desktop) else { return };
    desktop.apply(match random.below(6) {
        0 | 1 => Command::AddWindow(window(id)),
        2 => Command::RemoveWindow(w(id)),
        3 => Command::MoveToWorkspace { window: w(id), workspace },
        4 => Command::ActivateWindow(w(id)),
        _ => Command::ActivateWorkspace(workspace),
    });
}

/// After any row that ends with the first displays every window is where it was.
fn rows(displays: Displays, count: Count) {
    for seed in 0..1700 {
        let mut random = Random(seed);
        let mut desktop = common::desktop(3, Rules { count, displays, ..Rules::default() });
        for raw in 1..=10 {
            let on = Some(o(1 + random.below(3)));
            let size = Size::new(f64::from(300 + random.below(1500)), f64::from(200 + random.below(800)));
            let state = WindowState { maximized: random.one_in(5), minimized: random.one_in(6), ..Default::default() };
            let parent = random.one_in(5).then(|| w(1 + random.below(10)));
            desktop.apply(Command::AddWindow(NewWindow { output: on, size, state, parent, ..window(raw) }));
            let on = desktop.window(w(raw)).unwrap().workspace;
            match random.below(4) {
                0 => {
                    let spot = Spot::Edge(random.pick(&TILES).unwrap());
                    desktop.apply(Command::Put { window: w(raw), on, spot });
                }
                1 => {
                    let workspace = somewhere(&mut random, &desktop).unwrap();
                    desktop.apply(Command::MoveToWorkspace { window: w(raw), workspace });
                }
                _ => {}
            }
        }
        let first: Vec<Output> = desktop.outputs().cloned().collect();
        let was = places(&desktop);
        let mut log = Vec::new();
        for _ in 0..random.below(12) {
            let mut now = first.clone();
            now.retain(|_| !random.one_in(2));
            if random.one_in(4) {
                now.push(output(4));
            }
            for output in now.iter_mut().filter(|_| random.one_in(4)) {
                (output.rect.width, output.rect.height) = (1280., 720.);
            }
            log.push(now.iter().map(|output| output.id.raw()).collect::<Vec<_>>());
            let focus = desktop.focus();
            desktop.apply(Command::SetOutputs(now.clone()));
            assert!(desktop.outputs().all(|output| desktop.active_workspace(output.id).is_some()));
            assert!(
                focus.is_none() || desktop.focus() == focus,
                "seed {seed}, {displays:?}, {count:?}: {focus:?} {:?} {log:?}",
                desktop.focus()
            );
            if count == Count::Fixed(9) && !now.is_empty() {
                assert!((1..=9).all(|number| desktop.numbered(number).is_some()));
            }
            (0..random.below(4)).for_each(|_| use_it(&mut random, &mut desktop));
        }
        desktop.apply(Command::SetOutputs(first));
        assert_eq!(places(&desktop), was, "seed {seed}, {displays:?}, {count:?}, {log:?}");
    }
}

#[test]
fn every_window_is_back_with_numbers_on_the_primary_display() {
    rows(Displays::Primary, Count::Dynamic);
}

#[test]
fn every_window_is_back_with_nine_numbers_on_the_primary_display() {
    rows(Displays::Primary, Count::Fixed(9));
}

#[test]
fn every_window_is_back_with_numbers_on_all_displays() {
    rows(Displays::Together, Count::Dynamic);
}

#[test]
fn every_window_is_back_with_nine_numbers_on_all_displays() {
    rows(Displays::Together, Count::Fixed(9));
}

#[test]
fn every_window_is_back_with_numbers_for_each_display() {
    rows(Displays::Separate, Count::Dynamic);
}

#[test]
fn every_window_is_back_with_nine_numbers_on_one_display_each() {
    rows(Displays::Separate, Count::Fixed(9));
}

#[test]
fn a_window_seen_only_on_a_display_that_is_not_its_own_goes_back_there() {
    let mut desktop = two(Displays::Primary, Count::Dynamic);
    // Its middle is on the second display and its left edge on the first. Then it gets small by itself.
    desktop.apply(Command::SetRect { window: w(3), rect: Rect::new(1800., 100., 400., 300.) });
    desktop.apply(Command::SetSize { window: w(3), size: Size::new(100., 100.) });
    let was = desktop.window(w(3)).unwrap().rect;
    assert_eq!((output_of(&desktop, 3), was), (2, Rect::new(1800., 100., 100., 100.)));
    there(&mut desktop, &[2]);
    there(&mut desktop, &[1, 2]);
    assert_eq!((output_of(&desktop, 3), desktop.window(w(3)).unwrap().rect), (2, was));

    // One that the user has moved since stays where it is.
    there(&mut desktop, &[2]);
    desktop.apply(Command::SetRect { window: w(3), rect: Rect::new(2420., 200., 100., 100.) });
    there(&mut desktop, &[1, 2]);
    assert_eq!(desktop.window(w(3)).unwrap().rect, Rect::new(2420., 200., 100., 100.));
}

#[test]
fn each_layout_of_a_workspace_that_returns_is_asked_again_for_who_it_left_out() {
    let mut desktop = two(Displays::Together, Count::Dynamic);
    let lay = |desktop: &mut Desktop, layout: &'static dyn Layout| {
        let workspace = desktop.window(w(3)).unwrap().workspace;
        desktop.apply(Command::SetLayout { workspace, layout: Some(layout) });
        workspace
    };
    let has_leaf = |desktop: &Desktop| {
        let on = desktop.window(w(3)).unwrap().workspace;
        desktop.arrangement(on).unwrap().windows().contains(&w(3))
    };
    let was = lay(&mut desktop, &Dwindle);
    assert!(has_leaf(&desktop));
    // Only the answer to the last question counts.
    for question in 0..16 {
        let arrangement = Arrangement::Fill(Node::Hole);
        desktop.apply(Command::Arrange { workspace: was, question, arrangement, focus: None });
    }
    assert!(!has_leaf(&desktop));
    lay(&mut desktop, &Scrolling);
    assert!(has_leaf(&desktop));
    there(&mut desktop, &[1]);
    there(&mut desktop, &[1, 2]);
    assert_eq!(output_of(&desktop, 3), 2);
    let is = lay(&mut desktop, &Dwindle);
    assert_ne!(is, was);
    assert!(has_leaf(&desktop));
}
