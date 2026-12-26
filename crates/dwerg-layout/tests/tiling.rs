//! How windows share a workspace: groups among free windows, a tree, a strip, and what floats over them.

#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

mod common;

use common::{
    connect, desktop,
    layouts::{Halves, Row},
    o, output, row, rules,
    tiles::*,
    w, window,
};
use dwerg_layout::{
    Arrangement, Ask, Change, Command, Count, Desktop, Displays, Edges, Event, Field, Follow, Free, Layout, Level,
    NewWindow, Output, Place, Point, Rect, Rules, Side, Size, Spot, Standing, Tile, Tiling, WindowState,
};

#[test]
fn two_halves_resize_together_down_to_their_smallest_sizes() {
    let mut desktop = laid(&Free, 3);
    put(&mut desktop, 1, Spot::Edge(Tile::Left));
    put(&mut desktop, 2, Spot::Edge(Tile::Right));
    assert_eq!((x(&desktop, 1), x(&desktop, 2)), ((0., 960.), (960., 1920.)));
    assert_eq!(pulled(&desktop, 1, RIGHT), [1, 2]);
    // At the edge of the work area there is no border, and a free window has none at all.
    assert_eq!((pulled(&desktop, 1, LEFT), pulled(&desktop, 3, RIGHT)), (vec![], vec![]));
    let free = desktop.window(w(3)).unwrap().rect;
    pull(&mut desktop, 1, RIGHT, 1200., 0.);
    assert_eq!((x(&desktop, 1), x(&desktop, 2)), ((0., 1200.), (1200., 1920.)));
    let limits = Command::SetLimits { window: w(2), min_size: Size::new(500., 0.), max_size: None };
    desktop.apply(limits);
    pull(&mut desktop, 2, LEFT, 5000., 0.);
    assert_eq!((x(&desktop, 1), x(&desktop, 2)), ((0., 1420.), (1420., 1920.)));
    assert_eq!(desktop.window(w(3)).unwrap().rect, free);
}

#[test]
fn a_size_that_a_tile_chose_in_the_hand_is_its_own_from_then_on() {
    let size = Size::new(300., 200.);
    for lands in [false, true] {
        let mut desktop = laid(&Halves, 2);
        let there = x(&desktop, 1);
        desktop.apply(Command::Hold(Some(w(1))));
        desktop.apply(Command::SetSize { window: w(1), size });
        if lands {
            put(&mut desktop, 1, Spot::At(Place::Swap(w(1))));
        } else {
            desktop.apply(Command::Hold(None));
        }
        assert_eq!(x(&desktop, 1), there);
        desktop.apply(Command::Hold(Some(w(1))));
        assert_eq!(desktop.window(w(1)).unwrap().rect.size(), size);
    }
}

#[test]
fn two_halves_that_do_not_belong_together_keep_their_places() {
    let mut desktop = laid(&Free, 2);
    put(&mut desktop, 1, Spot::Edge(Tile::Left));
    put(&mut desktop, 2, Spot::Edge(Tile::Right));
    pull(&mut desktop, 1, RIGHT, 1200., 0.);
    let tiling = Tiling { together: false, ..Tiling::default() };
    desktop.apply(Command::SetRules(Rules { tiling, ..Rules::default() }));
    let halves = |desktop: &Desktop| (x(desktop, 1), x(desktop, 2));
    assert_eq!(halves(&desktop), ((0., 1200.), (1200., 1920.)));
    assert_eq!(pulled(&desktop, 1, RIGHT), [1]);
    pull(&mut desktop, 1, RIGHT, 1000., 0.);
    assert_eq!(halves(&desktop), ((0., 1000.), (1200., 1920.)));
    // A new one gets what is left beside the one in front, and does not belong to it either.
    put(&mut desktop, 2, Spot::Own);
    put(&mut desktop, 2, Spot::Edge(Tile::Right));
    assert_eq!(halves(&desktop), ((0., 1000.), (1000., 1920.)));
    assert_eq!(pulled(&desktop, 2, LEFT), [2]);
}

#[test]
fn the_room_beside_a_tile_is_the_nearest_that_nobody_has() {
    let mut desktop = laid(&Free, 5);
    let (all, half) = (Rect::new(0., 0., 1920., 1080.), Rect::new(960., 0., 960., 1080.));
    desktop.apply(Command::SetOutput(Output { rect: all, reserved: Default::default(), ..output(1) }));
    let room = |desktop: &Desktop, raw| desktop.room_beside(w(raw));
    assert_eq!(room(&desktop, 1), None, "it is no tile");
    put(&mut desktop, 1, Spot::Edge(Tile::Left));
    assert_eq!(room(&desktop, 1), Some((Tile::Right, half)));
    let on = desktop.window(w(1)).unwrap().workspace;
    desktop.apply(Command::MoveToNewWorkspace { window: w(5), before: on });
    put(&mut desktop, 5, Spot::Edge(Tile::Right));
    assert_eq!(room(&desktop, 1), Some((Tile::Right, half)), "that one is on another workspace");
    put(&mut desktop, 1, Spot::Edge(Tile::TopLeft));
    let below = Rect::new(0., 540., 960., 540.);
    assert_eq!(room(&desktop, 1), Some((Tile::BottomLeft, below)), "first what is in the same half");
    put(&mut desktop, 2, Spot::Edge(Tile::BottomLeft));
    assert_eq!(room(&desktop, 2), Some((Tile::Right, half)));
    pull(&mut desktop, 2, RIGHT, 1200., 0.);
    assert_eq!(room(&desktop, 1), Some((Tile::Right, Rect::new(1200., 0., 720., 1080.))));
    put(&mut desktop, 3, Spot::Edge(Tile::TopRight));
    assert_eq!(room(&desktop, 1), Some((Tile::BottomRight, Rect::new(1200., 540., 720., 540.))));
    put(&mut desktop, 4, Spot::Edge(Tile::BottomRight));
    assert_eq!([1, 2, 3, 4].map(|raw| room(&desktop, raw)), [None; 4]);
    // Where each is by itself the others are in the way as well.
    let tiling = Tiling { together: false, ..Tiling::default() };
    desktop.apply(Command::SetRules(Rules { tiling, ..Rules::default() }));
    assert_eq!(room(&desktop, 1), None);
}

#[test]
fn a_window_put_at_a_side_gets_what_the_other_one_left_there() {
    let mut desktop = laid(&Free, 3);
    put(&mut desktop, 1, Spot::Edge(Tile::Left));
    pull(&mut desktop, 1, RIGHT, 1200., 0.);
    assert_eq!(x(&desktop, 1), (0., 1200.));
    put(&mut desktop, 2, Spot::Edge(Tile::Right));
    assert_eq!(x(&desktop, 2), (1200., 1920.));
    // A quarter over a half: the window that was there keeps its place below, in a group of its own.
    put(&mut desktop, 3, Spot::Edge(Tile::TopLeft));
    assert_eq!((x(&desktop, 3), y(&desktop, 3)), ((0., 1200.), (32., 556.)));
    assert_eq!((x(&desktop, 1), y(&desktop, 1)), ((0., 1200.), (32., 1080.)));
    assert_eq!(pulled(&desktop, 3, RIGHT), [2, 3]);
    // The upper half goes across both, so it begins a group.
    open(&mut desktop, 4);
    put(&mut desktop, 4, Spot::Edge(Tile::Top));
    assert_eq!((x(&desktop, 4), y(&desktop, 4)), ((0., 1920.), (32., 556.)));
    assert_eq!(pulled(&desktop, 4, Edges { bottom: true, ..NONE }), [4]);
}

#[test]
fn quarters_share_a_border_with_the_half_beside_them() {
    let mut desktop = laid(&Free, 3);
    for (raw, tile) in [(1, Tile::TopLeft), (2, Tile::BottomLeft), (3, Tile::Right)] {
        put(&mut desktop, raw, Spot::Edge(tile));
    }
    assert_eq!((y(&desktop, 1), y(&desktop, 2), y(&desktop, 3)), ((32., 556.), (556., 1080.), (32., 1080.)));
    assert_eq!(pulled(&desktop, 1, RIGHT), [1, 2, 3]);
    assert_eq!(pulled(&desktop, 2, TOP), [1, 2]);
    // A corner pulls two borders at once.
    pull(&mut desktop, 2, Edges { top: true, right: true, ..NONE }, 700., 800.);
    assert_eq!((x(&desktop, 1), x(&desktop, 2), x(&desktop, 3)), ((0., 700.), (0., 700.), (700., 1920.)));
    assert_eq!((y(&desktop, 1), y(&desktop, 2)), ((32., 800.), (800., 1080.)));
}

#[test]
fn what_is_snapped_together_comes_to_the_front_together() {
    let mut desktop = laid(&Free, 4);
    put(&mut desktop, 1, Spot::Edge(Tile::Left));
    put(&mut desktop, 2, Spot::Edge(Tile::Right));
    let on = row(&desktop, 1)[0];
    let stack = |desktop: &Desktop| {
        let workspace = desktop.workspaces(o(1)).find(|w| w.id == on).unwrap();
        workspace.windows.iter().map(|id| id.raw()).collect::<Vec<_>>()
    };
    assert_eq!(stack(&desktop), [1, 2, 3, 4]);
    desktop.apply(Command::ActivateWindow(w(1)));
    assert_eq!(stack(&desktop), [3, 4, 2, 1]);
    // One that opens without the focus stays behind both.
    desktop.apply(Command::AddWindow(NewWindow { focus: false, ..window(5) }));
    assert_eq!(stack(&desktop), [3, 4, 5, 2, 1]);
}

#[test]
fn a_tile_that_is_minimized_or_elsewhere_for_a_while_hears_no_other_size() {
    let mut desktop = laid(&Free, 2);
    put(&mut desktop, 1, Spot::Edge(Tile::Left));
    put(&mut desktop, 2, Spot::Edge(Tile::Right));
    pull(&mut desktop, 1, RIGHT, 1200., 0.);
    minimized(&mut desktop, 1, true);
    assert_eq!((x(&desktop, 1), x(&desktop, 2)), ((0., 1200.), (1200., 1920.)));
    minimized(&mut desktop, 1, false);
    // On an empty workspace it has the share it had.
    let other = row(&desktop, 1)[1];
    desktop.apply(Command::MoveToWorkspace { window: w(1), workspace: other });
    assert_eq!((x(&desktop, 1), desktop.arrangement(other).unwrap().windows()), ((0., 1200.), vec![w(1)]));

    // In a layout the others close up, and it still hears nothing.
    let mut desktop = laid(&Halves, 2);
    minimized(&mut desktop, 1, true);
    assert_eq!((x(&desktop, 1), x(&desktop, 2)), ((0., 960.), (0., 1920.)));
    minimized(&mut desktop, 1, false);
    assert_eq!((x(&desktop, 1), x(&desktop, 2)), ((0., 960.), (960., 1920.)));
}

#[test]
fn a_window_in_the_hand_leaves_its_room_open_until_it_lands() {
    let mut desktop = laid(&Halves, 2);
    let own = desktop.window(w(1)).unwrap().restore.unwrap();
    let hand = Rect::new(500., 500., 800., 600.);
    desktop.apply(Command::Hold(Some(w(1))));
    assert_eq!(desktop.window(w(1)).unwrap().rect, own);
    assert_eq!(desktop.apply(Command::SetRect { window: w(1), rect: hand }), [Change::Place(w(1))]);
    assert_eq!((desktop.window(w(1)).unwrap().rect, x(&desktop, 2)), (hand, (960., 1920.)));
    desktop.apply(Command::Hold(None));
    assert_eq!((x(&desktop, 1), desktop.window(w(1)).unwrap().restore), ((0., 960.), Some(own)));

    // Set down on the other side of the other one.
    desktop.apply(Command::Hold(Some(w(1))));
    put(&mut desktop, 1, Spot::At(Place::Beside(w(2), Side::Right)));
    assert_eq!((x(&desktop, 2), x(&desktop, 1), order(&desktop)), ((0., 960.), (960., 1920.), vec![2, 1]));
    // Set down where it is, it floats there, and goes back when it is told.
    desktop.apply(Command::Hold(Some(w(1))));
    desktop.apply(Command::SetRect { window: w(1), rect: hand });
    put(&mut desktop, 1, Spot::Own);
    assert_eq!((desktop.window(w(1)).unwrap().rect, x(&desktop, 2)), (hand, (0., 1920.)));
    desktop.apply(Command::SetFloating { window: w(1), floats: false });
    assert_eq!((x(&desktop, 2), x(&desktop, 1)), ((0., 960.), (960., 1920.)));
}

#[test]
fn a_maximized_window_in_the_hand_is_none_and_becomes_one_again() {
    let mut desktop = laid(&Free, 1);
    let own = desktop.window(w(1)).unwrap().rect;
    state(&mut desktop, 1, WindowState { maximized: true, ..Default::default() });
    desktop.apply(Command::Hold(Some(w(1))));
    let held = desktop.window(w(1)).unwrap();
    assert_eq!((held.rect, held.state.maximized), (own, false));
    desktop.apply(Command::Hold(None));
    let back = desktop.window(w(1)).unwrap();
    assert_eq!((back.rect.width, back.state.maximized, back.restore), (1920., true, Some(own)));
}

#[test]
fn a_window_carried_to_another_output_goes_there_when_it_lands() {
    let mut desktop = desktop(2, Rules::default());
    open(&mut desktop, 1);
    let first = desktop.window(w(1)).unwrap().workspace;
    let there = Rect::new(2500., 300., 800., 600.);
    desktop.apply(Command::Hold(Some(w(1))));
    desktop.apply(Command::SetRect { window: w(1), rect: there });
    assert_eq!(desktop.window(w(1)).unwrap().workspace, first);
    let on = desktop.active_workspace(o(2)).unwrap();
    let mut other = desktop.clone();
    desktop.apply(Command::Put { window: w(1), on, spot: Spot::Own });
    let window = desktop.window(w(1)).unwrap();
    assert_eq!((window.workspace, window.rect), (on, there));
    // As a tile it goes back to the place in its output that it had before.
    other.apply(Command::Put { window: w(1), on, spot: Spot::Edge(Tile::Left) });
    let window = other.window(w(1)).unwrap();
    assert_eq!((window.rect.x, window.restore), (1920., Some(Rect::new(1920. + 560., 256., 800., 600.))));
}

#[test]
fn a_window_in_the_hand_goes_back_to_its_place_also_when_its_output_is_gone() {
    let mut desktop = desktop(2, Rules::default());
    open(&mut desktop, 1);
    desktop.apply(Command::Hold(Some(w(1))));
    desktop.apply(Command::SetRect { window: w(1), rect: Rect::new(300., 300., 800., 600.) });
    connect(&mut desktop, &[2]);
    put(&mut desktop, 1, Spot::Edge(Tile::Left));
    assert_eq!(desktop.window(w(1)).unwrap().restore, Some(Rect::new(1920. + 560., 256., 800., 600.)));
}

#[test]
fn a_border_moves_the_windows_that_touch_it_and_no_others() {
    // 1 | 2 over (3 | 4)
    let mut desktop = laid(&Halves, 4);
    assert_eq!((x(&desktop, 3), x(&desktop, 4)), ((960., 1440.), (1440., 1920.)));
    assert_eq!(pulled(&desktop, 1, RIGHT), [1, 2, 3]);
    pull(&mut desktop, 1, RIGHT, 1100., 0.);
    assert_eq!((x(&desktop, 1), x(&desktop, 2)), ((0., 1100.), (1100., 1920.)));
    assert_eq!((x(&desktop, 3), x(&desktop, 4)), ((1100., 1440.), (1440., 1920.)));
    // Only 3 is in the way, and it takes 200 at least.
    pull(&mut desktop, 1, RIGHT, 1900., 0.);
    assert_eq!((x(&desktop, 1), x(&desktop, 3), x(&desktop, 4)), ((0., 1240.), (1240., 1440.), (1440., 1920.)));
    // The shares stay when a window opens and closes elsewhere.
    desktop.apply(Command::ActivateWindow(w(1)));
    open(&mut desktop, 5);
    desktop.apply(Command::RemoveWindow(w(5)));
    assert_eq!((x(&desktop, 1), x(&desktop, 3), x(&desktop, 4)), ((0., 1240.), (1240., 1440.), (1440., 1920.)));
}

#[test]
fn only_the_window_at_the_border_gives_way_however_deep_it_is() {
    // (1 | 4 over (5 | 6)) over 3, and 2 beside all of it
    let mut desktop = laid(&Halves, 2);
    for (raw, beside, side) in [(3, 1, Side::Bottom), (4, 1, Side::Right), (5, 4, Side::Bottom), (6, 5, Side::Right)] {
        open(&mut desktop, raw);
        put(&mut desktop, raw, Spot::At(Place::Beside(w(beside), side)));
    }
    assert_eq!((x(&desktop, 5), x(&desktop, 6)), ((480., 720.), (720., 960.)));
    pull(&mut desktop, 2, LEFT, 1100., 0.);
    assert_eq!((x(&desktop, 1), x(&desktop, 4), x(&desktop, 3)), ((0., 480.), (480., 1100.), (0., 1100.)));
    assert_eq!((x(&desktop, 5), x(&desktop, 6)), ((480., 720.), (720., 1100.)));
}

#[test]
fn a_window_without_room_floats_until_there_is_some() {
    let mut desktop = laid(&Halves, 2);
    let large = NewWindow { min_size: Size::new(1800., 900.), ..window(3) };
    assert_eq!(desktop.first_size(&large), None);
    desktop.apply(Command::AddWindow(large));
    assert!(!desktop.is_placed(w(3)) && !desktop.floats(w(3)));
    assert_eq!((x(&desktop, 1), x(&desktop, 2)), ((0., 960.), (960., 1920.)));
    let on = row(&desktop, 1)[0];
    assert_eq!(desktop.workspaces(o(1)).find(|w| w.id == on).unwrap().windows, [w(1), w(2), w(3)]);
    desktop.apply(Command::ActivateWindow(w(1)));
    assert_eq!(desktop.workspaces(o(1)).find(|w| w.id == on).unwrap().windows, [w(2), w(1), w(3)]);
    desktop.apply(Command::RemoveWindow(w(1)));
    assert!(desktop.is_placed(w(3)));
    // The one opened last goes first when the display is smaller.
    desktop.apply(Command::SetOutput(Output { rect: Rect::new(0., 0., 900., 700.), ..output(1) }));
    assert_eq!((desktop.is_placed(w(2)), desktop.is_placed(w(3))), (true, false));
    desktop.apply(Command::SetOutput(output(1)));
    assert!(desktop.is_placed(w(2)) && desktop.is_placed(w(3)));
}

#[test]
fn what_floats_is_decided_when_a_window_opens_or_becomes_a_dialog() {
    let size = Size::new(400., 300.);
    let above = WindowState { level: Level::Above, ..Default::default() };
    let sticky = WindowState { sticky: true, ..Default::default() };
    for (new, floats) in [
        (window(2), false),
        (NewWindow { parent: Some(w(1)), ..window(2) }, true),
        (NewWindow { min_size: size, max_size: Some(Size::new(400., 900.)), ..window(2) }, true),
        (NewWindow { min_size: size, max_size: Some(Size::new(900., 900.)), ..window(2) }, false),
        (NewWindow { place: Some(Point::new(5., 50.)), ..window(2) }, true),
        (NewWindow { standing: Standing::Drawn, ..window(2) }, true),
        (NewWindow { state: above, ..window(2) }, true),
        (NewWindow { state: sticky, ..window(2) }, true),
        // A rule wins both ways, but nothing is in the arrangements of all workspaces.
        (NewWindow { floats: Some(true), ..window(2) }, true),
        (NewWindow { parent: Some(w(1)), floats: Some(false), ..window(2) }, false),
        (NewWindow { state: above, floats: Some(false), ..window(2) }, false),
        (NewWindow { state: sticky, floats: Some(false), ..window(2) }, true),
    ] {
        let mut desktop = laid(&Halves, 1);
        assert_eq!(desktop.first_size(&new).is_none(), floats, "{new:?}");
        desktop.apply(Command::AddWindow(new.clone()));
        assert_eq!((desktop.floats(w(2)), desktop.is_placed(w(2))), (floats, !floats), "{new:?}");
        assert_eq!(x(&desktop, 1).1, if floats { 1920. } else { 960. });
    }
    let mut desktop = laid(&Halves, 2);
    desktop.apply(Command::SetLimits { window: w(2), min_size: size, max_size: Some(size) });
    assert!(!desktop.floats(w(2)));
    desktop.apply(Command::SetParent { window: w(2), parent: Some(w(1)) });
    assert!(desktop.floats(w(2)));
    // It does not jump into a place when its parent closes.
    desktop.apply(Command::RemoveWindow(w(1)));
    assert!(desktop.floats(w(2)));
}

#[test]
fn a_workspace_has_the_users_layout_or_that_of_its_number_its_display_or_all() {
    let tiling = Tiling {
        layout: &Halves,
        displays: vec![(o(2), &Row)],
        workspaces: vec![(3, &Free), (1, &Row)],
        ..Tiling::default()
    };
    let names = |desktop: &Desktop, raw| {
        row(desktop, raw).into_iter().map(|id| desktop.layout(id).unwrap().name().to_owned()).collect::<Vec<_>>()
    };
    let fixed = Rules { tiling, ..rules(Count::Fixed(3), Displays::Primary) };
    let mut desktop = desktop(2, fixed.clone());
    assert_eq!(
        (names(&desktop, 1), names(&desktop, 2)),
        (vec!["row".into(), "halves".into(), "free".into()], vec!["row".into()])
    );
    // The one that a display beside the primary one always has is not one of the three.
    let numbers = |raw| row(&desktop, raw).into_iter().map(|id| desktop.number(id)).collect::<Vec<_>>();
    assert_eq!((numbers(1), numbers(2)), (vec![Some(1), Some(2), Some(3)], vec![None]));
    // Without a fixed count no workspace has a number that stays.
    desktop.apply(Command::SetRules(Rules { count: Count::Dynamic, ..fixed }));
    assert_eq!(names(&desktop, 1), ["halves"; 2]);
    let workspace = row(&desktop, 1)[0];
    let set = |layout| Command::SetLayout { workspace, layout };
    assert_eq!(desktop.apply(set(Some(&Free))), [Change::Workspace(workspace)]);
    assert_eq!(names(&desktop, 1), ["free", "halves"]);
    // One that the user gave a layout keeps it on another display.
    desktop.apply(Command::SetOutputs(vec![output(2)]));
    assert_eq!(names(&desktop, 2), ["free", "row"]);
    desktop.apply(set(None));
    assert_eq!(names(&desktop, 2), ["row"; 2]);
}

#[test]
fn a_choice_for_a_number_counts_until_the_settings_say_it_or_something_new() {
    let said = |layout: Option<&'static dyn Layout>| {
        let workspaces = layout.map(|layout| (1, layout)).into_iter().collect();
        let tiling = Tiling { layout: &Halves, workspaces, ..Tiling::default() };
        Command::SetRules(Rules { tiling, ..rules(Count::Fixed(2), Displays::Primary) })
    };
    let (row_, free): (&'static dyn Layout, &'static dyn Layout) = (&Row, &Free);
    let mut desktop = desktop(1, Rules::default());
    desktop.apply(said(None));
    let workspace = row(&desktop, 1)[0];
    let choose = |desktop: &mut Desktop, layout| _ = desktop.apply(Command::SetLayout { workspace, layout });
    let own = |desktop: &Desktop| desktop.own_layout(workspace).map(|layout| layout.name().to_owned());
    assert_eq!((desktop.number(workspace), own(&desktop)), (Some(1), None));

    // The file is behind with two choices, and each comes through it late.
    choose(&mut desktop, Some(row_));
    choose(&mut desktop, Some(free));
    for late in [None, Some(row_), Some(free)] {
        desktop.apply(said(late));
        assert_eq!(own(&desktop).as_deref(), Some("free"), "{late:?}");
    }
    // By now what the user writes by hand counts, also what was chosen before.
    desktop.apply(said(Some(row_)));
    assert_eq!(own(&desktop).as_deref(), Some("row"));

    // As its display, which the file does not say yet.
    choose(&mut desktop, None);
    desktop.apply(said(Some(row_)));
    assert_eq!((own(&desktop), desktop.layout(workspace).unwrap().name()), (None, "halves"));
    desktop.apply(said(None));
    desktop.apply(said(Some(row_)));
    assert_eq!(own(&desktop).as_deref(), Some("row"));

    // Something new in the file is the user's too, while a choice is on its way there.
    choose(&mut desktop, Some(free));
    desktop.apply(said(None));
    assert_eq!(own(&desktop), None);

    // A choice for a workspace without a number ends when it gets one.
    desktop.apply(Command::SetRules(Rules::default()));
    choose(&mut desktop, Some(free));
    assert_eq!((desktop.number(workspace), own(&desktop).as_deref()), (None, Some("free")));
    desktop.apply(said(Some(row_)));
    assert_eq!(own(&desktop).as_deref(), Some("row"));
}

#[test]
fn only_the_users_moves_change_the_order_and_a_layout_that_returns_follows_it() {
    let mut desktop = laid(&Halves, 3);
    pull(&mut desktop, 1, RIGHT, 1200., 0.);
    choose(&mut desktop, &Row);
    assert_eq!(order(&desktop), [1, 2, 3]);
    // Nothing was moved, so everything is where it was.
    choose(&mut desktop, &Halves);
    assert_eq!((x(&desktop, 1), x(&desktop, 2)), ((0., 1200.), (1200., 1920.)));
    choose(&mut desktop, &Row);
    put(&mut desktop, 3, Spot::At(Place::Column(0)));
    assert_eq!(order(&desktop), [3, 1, 2]);
    // The places keep their shares, and the windows fill them.
    choose(&mut desktop, &Halves);
    assert_eq!((x(&desktop, 3), x(&desktop, 1), x(&desktop, 2)), ((0., 1200.), (1200., 1920.), (1200., 1920.)));
    desktop.apply(Command::Ask { window: w(3), ask: Ask::Move(Side::Right) });
    assert_eq!(order(&desktop), [1, 3, 2]);
    // A new one comes after the one it shares the place with, also where another layout was in use.
    desktop.apply(Command::ActivateWindow(w(1)));
    open(&mut desktop, 4);
    assert_eq!(order(&desktop), [1, 4, 3, 2]);
    choose(&mut desktop, &Row);
    let columns = desktop.arrangement(row(&desktop, 1)[0]).unwrap().windows();
    assert_eq!(columns, [w(1), w(4), w(3), w(2)]);
}

/// Puts each new window first.
#[derive(Debug)]
struct Newest;

impl Layout for Newest {
    fn name(&self) -> &str {
        "newest"
    }

    fn next(&self, last: Arrangement, event: &Event, field: &Field) -> Arrangement {
        let next = Row.next(last, event, field);
        let Event::Opened(id) = *event else { return next };
        Row.next(next, &Event::Put(id, Place::Column(0)), field)
    }
}

#[test]
fn a_new_window_is_in_the_order_where_the_layout_puts_it() {
    let mut desktop = laid(&Newest, 3);
    assert_eq!(order(&desktop), [3, 2, 1]);
    choose(&mut desktop, &Row);
    assert_eq!(desktop.arrangement(row(&desktop, 1)[0]).unwrap().windows(), [w(3), w(2), w(1)]);
}

#[test]
fn a_new_column_changes_no_other_and_the_focus_is_whole_in_the_view() {
    let mut desktop = laid(&Row, 1);
    assert_eq!(x(&desktop, 1), (0., 1920.));
    open(&mut desktop, 2);
    assert_eq!((x(&desktop, 1), x(&desktop, 2)), ((0., 960.), (960., 1920.)));
    let size = |desktop: &Desktop, raw| desktop.window(w(raw)).unwrap().rect.size();
    let sizes = (size(&desktop, 1), size(&desktop, 2));
    open(&mut desktop, 3);
    assert_eq!((size(&desktop, 1), size(&desktop, 2)), sizes);
    assert_eq!((x(&desktop, 1), x(&desktop, 2), x(&desktop, 3)), ((-960., 0.), (0., 960.), (960., 1920.)));
    let on = row(&desktop, 1)[0];
    assert_eq!((desktop.strip(on).unwrap().view, &desktop.strip(on).unwrap().stops[..]), (960., &[0., 960.][..]));
    // One that is whole already does not move.
    desktop.apply(Command::ActivateWindow(w(2)));
    assert_eq!(x(&desktop, 2), (0., 960.));
    desktop.apply(Command::ActivateWindow(w(1)));
    assert_eq!(x(&desktop, 1), (0., 960.));
    // The focus is on the right one, and one to its left closes.
    desktop.apply(Command::ActivateWindow(w(3)));
    desktop.apply(Command::RemoveWindow(w(1)));
    assert_eq!((x(&desktop, 2), x(&desktop, 3)), ((0., 960.), (960., 1920.)));
}

#[test]
fn what_changes_to_the_left_does_not_move_the_focus() {
    let mut desktop = laid(&Row, 5);
    desktop.apply(Command::ActivateWindow(w(4)));
    let at = x(&desktop, 4);
    let new = NewWindow { focus: false, ..window(6) };
    desktop.apply(Command::AddWindow(new));
    put(&mut desktop, 6, Spot::At(Place::Column(0)));
    assert_eq!(x(&desktop, 4), at);
    let to = x(&desktop, 6).0 + 400.;
    pull(&mut desktop, 6, RIGHT, to, 0.);
    assert_eq!((x(&desktop, 4), x(&desktop, 6).1 - x(&desktop, 6).0), (at, 400.));
    minimized(&mut desktop, 6, true);
    assert_eq!(x(&desktop, 4), at);
}

#[test]
fn the_side_of_a_column_that_is_not_pulled_stays() {
    let mut desktop = laid(&Row, 4);
    desktop.apply(Command::ActivateWindow(w(3)));
    let (left, right) = x(&desktop, 3);
    assert_eq!((left, right, pulled(&desktop, 3, LEFT)), (0., 960., vec![3]));
    pull(&mut desktop, 3, LEFT, 300., 0.);
    assert_eq!(x(&desktop, 3), (300., 960.));
    pull(&mut desktop, 3, RIGHT, 1200., 0.);
    assert_eq!((x(&desktop, 3), x(&desktop, 4)), ((300., 1200.), (1200., 2160.)));
    // It takes the width that the user gave it along to another strip.
    let there = row(&desktop, 1)[1];
    desktop.apply(Command::MoveToWorkspace { window: w(3), workspace: there });
    assert_eq!(x(&desktop, 3), (510., 1410.));
}

#[test]
fn after_a_swipe_the_focus_is_on_a_column_in_the_view() {
    let mut desktop = laid(&Row, 5);
    let on = row(&desktop, 1)[0];
    let to = |desktop: &mut Desktop, to| desktop.apply(Command::Scroll { workspace: on, to });
    // It rests at the nearest place, and never beyond the ends.
    let changes = to(&mut desktop, 2100.);
    assert!(changes.contains(&Change::Focus(Some(w(4)))), "{changes:?}");
    assert_eq!((desktop.strip(on).unwrap().view, x(&desktop, 4)), (1920., (960., 1920.)));
    // Still whole, so it keeps the focus.
    let changes = to(&mut desktop, 2880.);
    assert!(!changes.iter().any(|change| matches!(change, Change::Focus(_))), "{changes:?}");
    to(&mut desktop, -900.);
    assert_eq!((desktop.strip(on).unwrap().view, desktop.focus()), (0., Some(w(2))));
    // Where the strip has not the focus it does not get it, but goes on from there.
    let other = row(&desktop, 1)[1];
    desktop.apply(Command::ActivateWorkspace(other));
    to(&mut desktop, 2880.);
    assert_eq!(desktop.focus(), None);
    desktop.apply(Command::ActivateWorkspace(on));
    assert_eq!((desktop.strip(on).unwrap().view, desktop.focus()), (2880., Some(w(4))));
}

#[test]
fn a_dialog_goes_along_with_its_window_in_a_strip_and_others_stay_on_the_screen() {
    let mut desktop = laid(&Row, 3);
    desktop.apply(Command::AddWindow(NewWindow { parent: Some(w(3)), ..window(4) }));
    desktop.apply(Command::AddWindow(NewWindow { floats: Some(true), ..window(5) }));
    let (dialog, other) = (x(&desktop, 4), x(&desktop, 5));
    assert_eq!(dialog, (1040., 1840.));
    desktop.apply(Command::ActivateWindow(w(1)));
    assert_eq!((x(&desktop, 3).0, x(&desktop, 4), x(&desktop, 5)), (1920., (2000., 2800.), other));
    // Also when its window was away meanwhile.
    minimized(&mut desktop, 3, true);
    desktop.apply(Command::RemoveWindow(w(1)));
    minimized(&mut desktop, 3, false);
    assert_eq!(x(&desktop, 4).0 - x(&desktop, 3).0, 80.);
}

#[test]
fn a_fullscreen_window_is_a_column_as_wide_as_the_output() {
    let mut desktop = laid(&Row, 3);
    state(&mut desktop, 3, WindowState { fullscreen: true, ..Default::default() });
    assert_eq!(desktop.window(w(3)).unwrap().rect, output(1).rect);
    assert_eq!((x(&desktop, 1), x(&desktop, 2)), ((-1920., -960.), (-960., 0.)));
    let on = row(&desktop, 1)[0];
    desktop.apply(Command::Scroll { workspace: on, to: 0. });
    let away = desktop.window(w(3)).unwrap();
    assert_eq!((away.rect, away.state.fullscreen), (Rect::new(1920., 0., 1920., 1080.), true));
    // In a tree the others stay where they are, below it.
    choose(&mut desktop, &Halves);
    assert_eq!((desktop.window(w(3)).unwrap().rect, x(&desktop, 1)), (output(1).rect, (0., 960.)));
}

#[test]
fn a_strip_that_follows_to_the_middle_stops_at_its_ends_and_lets_a_swipe_be() {
    let mut desktop = with(Tiling { layout: &Row, follow: Follow::Centre, ..Tiling::default() }, 5);
    let on = row(&desktop, 1)[0];
    let view = |desktop: &Desktop| desktop.strip(on).unwrap().view;
    assert_eq!(view(&desktop), 2880.);
    desktop.apply(Command::ActivateWindow(w(3)));
    assert_eq!((view(&desktop), x(&desktop, 3)), (1440., (480., 1440.)));
    desktop.apply(Command::Scroll { workspace: on, to: 1920. });
    assert_eq!((view(&desktop), desktop.focus()), (1920., Some(w(3))));
    desktop.apply(Command::SetLimits { window: w(3), min_size: Size::new(300., 0.), max_size: None });
    assert_eq!(view(&desktop), 1920.);
}

#[test]
fn gaps_are_between_tiles_and_around_them_and_then_nothing_touches() {
    let tiling = |layout| Tiling { layout, gap: 10., outer_gap: 20., ..Tiling::default() };
    let desktop = with(tiling(&Halves), 2);
    assert_eq!((x(&desktop, 1), x(&desktop, 2), y(&desktop, 1)), ((20., 955.), (965., 1900.), (52., 1060.)));
    assert_eq!(desktop.tiled(w(1)), NONE);
    let desktop = with(tiling(&Row), 3);
    assert_eq!((x(&desktop, 1), x(&desktop, 2), x(&desktop, 3)), ((-925., 10.), (20., 955.), (965., 1900.)));
    let all = Edges { left: true, right: true, top: true, bottom: true };
    assert_eq!(laid(&Halves, 2).tiled(w(1)), all);
    assert_eq!((laid(&Row, 3).tiled(w(1)), laid(&Row, 1).tiled(w(1))), (all, all));
}

#[test]
fn windows_in_a_column_share_its_height() {
    let mut desktop = laid(&Row, 3);
    desktop.apply(Command::Ask { window: w(3), ask: Ask::Column(Side::Left) });
    assert_eq!((y(&desktop, 2), y(&desktop, 3)), ((32., 556.), (556., 1080.)));
    assert_eq!((pulled(&desktop, 2, RIGHT), pulled(&desktop, 3, TOP)), (vec![2, 3], vec![2, 3]));
    pull(&mut desktop, 3, TOP, 0., 700.);
    assert_eq!((y(&desktop, 2), y(&desktop, 3)), ((32., 700.), (700., 1080.)));
    let Arrangement::Strip(columns) = desktop.arrangement(row(&desktop, 1)[0]).unwrap() else { panic!() };
    assert!(columns.iter().all(|column| !column.by_hand));
}

#[test]
fn a_window_that_no_display_has_room_for_costs_nobody_a_place() {
    let mut desktop = laid(&Halves, 0);
    open_large(&mut desktop, 1, 2000., 0.);
    (2..=4).for_each(|raw| open(&mut desktop, raw));
    assert_eq!((placed(&desktop, 4), x(&desktop, 2)), (vec![2, 3, 4], (0., 960.)));
    // Also when one becomes so large later.
    let limits = |width| Command::SetLimits { window: w(2), min_size: Size::new(width, 0.), max_size: None };
    let rects = [x(&desktop, 3), x(&desktop, 4)];
    desktop.apply(limits(2000.));
    assert_eq!(placed(&desktop, 4), [3, 4]);
    desktop.apply(limits(0.));
    assert_eq!((placed(&desktop, 4), [x(&desktop, 3), x(&desktop, 4)]), (vec![2, 3, 4], rects));
}

#[test]
fn as_few_windows_as_possible_go_without_room_and_the_one_opened_last_first() {
    let mut desktop = laid(&Halves, 0);
    open_large(&mut desktop, 1, 700., 0.);
    open_large(&mut desktop, 2, 900., 0.);
    // It stands first and is the last to come.
    open_large(&mut desktop, 3, 700., 0.);
    put(&mut desktop, 3, Spot::At(Place::Beside(w(1), Side::Left)));
    open_large(&mut desktop, 4, 300., 0.);
    put(&mut desktop, 4, Spot::At(Place::Beside(w(2), Side::Right)));
    assert_eq!(placed(&desktop, 4), [1, 2, 4]);
    assert_eq!(x(&desktop, 1).0, 0.);
}

#[test]
fn a_client_hears_that_another_edge_is_tiled_also_when_nothing_but_its_place_is_different() {
    let mut desktop = with(Tiling { layout: &Halves, gap: 10., ..Tiling::default() }, 1);
    let all = Edges { left: true, right: true, top: true, bottom: true };
    assert_eq!(desktop.tiled(w(1)), all);
    let changes = desktop.apply(Command::AddWindow(window(2)));
    assert_eq!(desktop.tiled(w(1)), Edges { right: false, ..all });
    assert!(changes.contains(&Change::Window(w(1))), "{changes:?}");
}

#[test]
fn a_tile_has_the_name_of_where_it_is() {
    let mut desktop = laid(&Free, 1);
    assert_eq!(desktop.tile(w(1)), None);
    for tile in [
        Tile::Left,
        Tile::Right,
        Tile::Top,
        Tile::Bottom,
        Tile::TopLeft,
        Tile::TopRight,
        Tile::BottomLeft,
        Tile::BottomRight,
    ] {
        put(&mut desktop, 1, Spot::Edge(tile));
        assert_eq!(desktop.tile(w(1)), Some(tile));
        desktop.apply(Command::Hold(Some(w(1))));
        assert_eq!(desktop.tile(w(1)), None);
        desktop.apply(Command::Hold(None));
    }
    // Under another layout it has none.
    choose(&mut desktop, &Halves);
    assert_eq!(desktop.tile(w(1)), None);
}

#[test]
fn a_window_is_snapped_to_what_is_in_front() {
    let mut desktop = laid(&Free, 2);
    put(&mut desktop, 1, Spot::Edge(Tile::Left));
    put(&mut desktop, 2, Spot::Edge(Tile::Right));
    open(&mut desktop, 3);
    put(&mut desktop, 3, Spot::Edge(Tile::Left));
    pull(&mut desktop, 3, RIGHT, 1200., 0.);
    open(&mut desktop, 4);
    put(&mut desktop, 4, Spot::Edge(Tile::Right));
    assert_eq!((x(&desktop, 4), pulled(&desktop, 3, RIGHT)), ((1200., 1920.), vec![3, 4]));
    // With the other two in front it is theirs.
    desktop.apply(Command::ActivateWindow(w(1)));
    open(&mut desktop, 5);
    put(&mut desktop, 5, Spot::Edge(Tile::Right));
    assert_eq!((x(&desktop, 5), pulled(&desktop, 1, RIGHT)), ((960., 1920.), vec![1, 5]));
    assert_eq!(pulled(&desktop, 3, RIGHT), [3, 4]);
}

#[test]
fn two_windows_have_their_border_again_when_the_one_over_one_of_them_closes() {
    let mut desktop = laid(&Free, 3);
    put(&mut desktop, 1, Spot::Edge(Tile::Left));
    put(&mut desktop, 2, Spot::Edge(Tile::Right));
    pull(&mut desktop, 1, RIGHT, 1200., 0.);
    put(&mut desktop, 3, Spot::Edge(Tile::Left));
    assert_eq!((pulled(&desktop, 3, RIGHT), pulled(&desktop, 1, RIGHT)), (vec![2, 3], vec![1]));
    desktop.apply(Command::RemoveWindow(w(3)));
    assert_eq!(pulled(&desktop, 1, RIGHT), [1, 2]);
    assert_eq!((x(&desktop, 1), x(&desktop, 2)), ((0., 1200.), (1200., 1920.)));

    // Two lie under it, and the one in front of the other is what is seen.
    let mut desktop = laid(&Free, 4);
    for (raw, tile) in [(1, Tile::Left), (2, Tile::Right), (3, Tile::Left), (4, Tile::Left)] {
        put(&mut desktop, raw, Spot::Edge(tile));
    }
    for (behind, seen) in [(1, 3), (3, 1)] {
        let mut desktop = desktop.clone();
        for raw in [behind, seen, 2, 4] {
            desktop.apply(Command::ActivateWindow(w(raw)));
        }
        desktop.apply(Command::RemoveWindow(w(4)));
        let mut both = vec![2, seen];
        both.sort();
        assert_eq!((pulled(&desktop, 2, LEFT), pulled(&desktop, behind, RIGHT)), (both, vec![behind]));
    }

    // One of three in a group.
    let mut desktop = laid(&Free, 3);
    for (raw, tile) in [(1, Tile::TopLeft), (2, Tile::BottomLeft), (3, Tile::Right)] {
        put(&mut desktop, raw, Spot::Edge(tile));
    }
    pull(&mut desktop, 3, LEFT, 700., 0.);
    desktop.apply(Command::RemoveWindow(w(1)));
    // Its place stays open.
    assert_eq!((x(&desktop, 2), y(&desktop, 2), x(&desktop, 3)), ((0., 700.), (556., 1080.), (700., 1920.)));
    assert_eq!(pulled(&desktop, 2, RIGHT), [2, 3]);
}

#[test]
fn a_window_that_floats_for_want_of_room_does_not_float_by_choice_once_it_was_moved() {
    let mut desktop = laid(&Halves, 2);
    open_large(&mut desktop, 3, 1800., 900.);
    let there = Rect::new(100., 100., 1800., 900.);
    desktop.apply(Command::Hold(Some(w(3))));
    desktop.apply(Command::SetRect { window: w(3), rect: there });
    put(&mut desktop, 3, Spot::Own);
    assert_eq!((desktop.window(w(3)).unwrap().rect, desktop.floats(w(3))), (there, false));
    desktop.apply(Command::RemoveWindow(w(1)));
    assert_eq!(placed(&desktop, 3), [2, 3]);
    // One that has a place and is taken out of it does.
    desktop.apply(Command::Hold(Some(w(3))));
    put(&mut desktop, 3, Spot::Own);
    assert!(desktop.floats(w(3)));
}

#[test]
fn windows_keep_their_places_while_there_is_no_display() {
    let tiling = Tiling { layout: &Halves, displays: vec![(o(1), &Row)], ..Tiling::default() };
    let mut desktop = desktop(0, Rules { tiling, ..Rules::default() });
    let small = Output { rect: Rect::new(0., 0., 1366., 768.), ..output(1) };
    desktop.apply(Command::SetOutputs(vec![small.clone()]));
    (1..=3).for_each(|raw| open(&mut desktop, raw));
    let on = first(&desktop);
    let was: Vec<_> = desktop.all_windows().cloned().collect();
    let arrangement = desktop.arrangement(on).cloned();
    let changes = desktop.apply(Command::SetOutputs(Vec::new()));
    assert!(!changes.iter().any(|change| matches!(change, Change::Place(_) | Change::Window(_))), "{changes:?}");
    assert!(desktop.all_windows().eq(&was) && desktop.arrangement(on) == arrangement.as_ref());
    desktop.apply(Command::SetOutputs(vec![small]));
    assert!(desktop.all_windows().eq(&was) && desktop.arrangement(on) == arrangement.as_ref());
}

#[test]
fn a_dialog_goes_along_with_a_window_that_is_snapped_and_back() {
    let mut desktop = laid(&Free, 1);
    desktop.apply(Command::AddWindow(NewWindow { parent: Some(w(1)), size: Size::new(400., 300.), ..window(2) }));
    let was = desktop.window(w(2)).unwrap().rect;
    put(&mut desktop, 1, Spot::Edge(Tile::Left));
    assert_eq!((x(&desktop, 1), x(&desktop, 2)), ((0., 960.), (280., 680.)));
    // What the user does with it counts from there.
    let there = Rect { x: 300., y: 400., ..was };
    desktop.apply(Command::SetRect { window: w(2), rect: there });
    pull(&mut desktop, 1, RIGHT, 1160., 0.);
    assert_eq!((x(&desktop, 2), y(&desktop, 2)), ((400., 800.), (400., 700.)));
    // Nothing of it would be left in the picture.
    desktop.apply(Command::SetRect { window: w(2), rect: Rect { x: 0., y: 1200., ..was } });
    assert_eq!(y(&desktop, 2), (780., 1080.));
}

#[test]
fn a_window_without_room_does_not_float_for_good_on_another_display_either() {
    let mut desktop =
        common::desktop(2, Rules { tiling: Tiling { layout: &Row, ..Tiling::default() }, ..Rules::default() });
    let there = row(&desktop, 2)[0];
    open(&mut desktop, 1);
    // Higher than the display.
    open_large(&mut desktop, 2, 0., 5000.);
    assert_eq!((desktop.is_placed(w(2)), desktop.floats(w(2))), (false, false));
    let mut carried = desktop.clone();
    carried.apply(Command::Hold(Some(w(2))));
    carried.apply(Command::Put { window: w(2), on: there, spot: Spot::Own });
    let window = carried.window(w(2)).unwrap();
    assert_eq!((window.workspace, window.floats), (there, None));
    // One that had a place is to float.
    desktop.apply(Command::Hold(Some(w(1))));
    desktop.apply(Command::Put { window: w(1), on: there, spot: Spot::Own });
    assert_eq!(desktop.window(w(1)).unwrap().floats, Some(true));
}

#[test]
fn no_window_has_the_name_of_a_tile_that_it_is_not_in() {
    let mut desktop = laid(&Free, 2);
    put(&mut desktop, 1, Spot::Edge(Tile::Left));
    assert_eq!(desktop.tile(w(1)), Some(Tile::Left));
    for state_now in [
        WindowState { maximized: true, ..WindowState::default() },
        WindowState { fullscreen: true, ..WindowState::default() },
    ] {
        state(&mut desktop, 1, state_now);
        assert_eq!(desktop.tile(w(1)), None);
        state(&mut desktop, 1, WindowState::default());
        assert_eq!(desktop.tile(w(1)), Some(Tile::Left));
    }
    let min_size = Size::new(5000., 0.);
    desktop.apply(Command::SetLimits { window: w(1), min_size, max_size: None });
    assert_eq!((desktop.is_placed(w(1)), desktop.tile(w(1))), (false, None));
}

#[test]
fn a_smallest_size_with_a_part_of_a_pixel_is_never_cut() {
    let mut desktop = laid(&Halves, 0);
    open_large(&mut desktop, 1, 1000.4, 0.);
    open_large(&mut desktop, 2, 0., 0.);
    assert_eq!((x(&desktop, 1), x(&desktop, 2)), ((0., 1001.), (1001., 1920.)));
    let mut desktop = laid(&Halves, 1);
    open_large(&mut desktop, 2, 0., 700.4);
    open(&mut desktop, 3);
    assert_eq!((y(&desktop, 2), y(&desktop, 3)), ((32., 733.), (733., 1080.)));
}

#[test]
fn a_window_from_among_free_ones_floats_for_good_where_the_user_lets_it_go() {
    let mut desktop = laid(&Free, 2);
    let on = row(&desktop, 1)[1];
    desktop.apply(Command::SetLayout { workspace: on, layout: Some(&Halves) });
    desktop.apply(Command::Put { window: w(1), on, spot: Spot::Own });
    assert!(desktop.floats(w(1)));
}

#[test]
fn a_tile_does_not_change_places_with_a_window_that_has_none() {
    let mut desktop = laid(&Free, 2);
    put(&mut desktop, 1, Spot::Edge(Tile::Left));
    assert_eq!(put(&mut desktop, 1, Spot::At(Place::Swap(w(2)))), []);
    assert_eq!((desktop.tile(w(1)), desktop.tile(w(2))), (Some(Tile::Left), None));
}

#[test]
fn a_dialog_that_was_put_somewhere_lies_there_and_not_as_it_lay_to_its_window() {
    let mut desktop = laid(&Halves, 2);
    desktop.apply(Command::AddWindow(NewWindow { parent: Some(w(1)), size: Size::new(400., 300.), ..window(9) }));
    let rect = Rect::new(1300., 600., 400., 300.);
    desktop.apply(Command::Hold(Some(w(9))));
    desktop.apply(Command::SetRect { window: w(9), rect });
    let on = first(&desktop);
    desktop.apply(Command::Put { window: w(9), on, spot: Spot::Own });
    assert_eq!(desktop.window(w(9)).unwrap().rect, rect);
}

#[test]
fn a_new_window_opens_beside_the_parent_of_the_dialog_in_use() {
    let mut desktop = laid(&Row, 2);
    desktop.apply(Command::AddWindow(NewWindow { parent: Some(w(1)), ..window(9) }));
    assert_eq!(desktop.focus(), Some(w(9)));
    open(&mut desktop, 3);
    assert_eq!([1, 3, 2].map(|raw| x(&desktop, raw).0 < x(&desktop, 3).0), [true, false, false]);
    let tiles: Vec<_> = order(&desktop).into_iter().filter(|raw| *raw != 9).collect();
    assert_eq!(tiles, [1, 3, 2]);
}

/// Forgets about its tiles when it is asked for something.
#[derive(Debug)]
struct Forgets;

impl Layout for Forgets {
    fn name(&self) -> &str {
        "forgets"
    }

    fn next(&self, last: Arrangement, event: &Event, field: &Field) -> Arrangement {
        if matches!(event, Event::Opened(_)) { Halves.next(last, event, field) } else { Arrangement::default() }
    }
}

#[test]
fn a_layout_that_answers_with_free_windows_loses_no_tile() {
    let mut desktop = laid(&Forgets, 3);
    let on = first(&desktop);
    let was = desktop.arrangement(on).cloned();
    assert_eq!(placed(&desktop, 3), [1, 2, 3]);
    desktop.apply(Command::Ask { window: w(3), ask: Ask::NextSize });
    desktop.apply(Command::SetLimits { window: w(3), min_size: Size::new(300., 0.), max_size: None });
    put(&mut desktop, 3, Spot::At(Place::Swap(w(1))));
    assert_eq!((desktop.arrangement(on).cloned(), order(&desktop)), (was, vec![1, 2, 3]));
    desktop.apply(Command::RemoveWindow(w(3)));
    assert_eq!((placed(&desktop, 2), y(&desktop, 2)), (vec![1, 2], (32., 1080.)));
}
