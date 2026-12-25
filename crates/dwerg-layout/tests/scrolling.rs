//! The layout of columns in a row.

#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

mod common;

use common::{output, row, tiles::*, w, window};
use dwerg_layout::{
    Ask, Change, Command, Desktop, Dwindle, Edges, Follow, Free, Insets, NewWindow, Output, Place, Rect, Scrolling,
    Side, Size, Spot, Step, Tiling, WindowState,
};

fn ask(desktop: &mut Desktop, raw: u32, ask: Ask) -> bool {
    !desktop.apply(Command::Ask { window: w(raw), ask }).is_empty()
}

/// An area of that size at 0, 0.
fn resize(desktop: &mut Desktop, width: f64, height: f64) {
    let rect = Rect::new(0., 0., width, height);
    desktop.apply(Command::SetOutput(Output { rect, reserved: Insets::default(), ..output(1) }));
}

/// 1600 x 900 with windows 1 to `count`.
fn screen(count: u32) -> Desktop {
    let mut desktop = laid(&Scrolling, 0);
    resize(&mut desktop, 1600., 900.);
    (1..=count).for_each(|raw| open(&mut desktop, raw));
    desktop
}

/// The windows of each column.
fn columns(desktop: &Desktop) -> Vec<Vec<u32>> {
    let strip = desktop.strip(first(desktop)).unwrap();
    strip.columns.iter().map(|column| column.windows.iter().map(|id| id.raw()).collect()).collect()
}

fn wide(desktop: &Desktop, raw: u32) -> f64 {
    desktop.window(w(raw)).unwrap().rect.width
}

#[test]
fn a_new_window_is_a_column_beside_the_one_in_use_and_resizes_no_other() {
    let mut desktop = screen(1);
    assert_eq!(x(&desktop, 1), (0., 1600.));
    open(&mut desktop, 2);
    assert_eq!((x(&desktop, 1), x(&desktop, 2)), ((0., 800.), (800., 1600.)));
    desktop.apply(Command::ActivateWindow(w(1)));
    for raw in 3..=8 {
        let sizes =
            |desktop: &Desktop| -> Vec<_> { (1..raw).map(|raw| desktop.window(w(raw)).unwrap().rect.size()).collect() };
        let was = sizes(&desktop);
        open(&mut desktop, raw);
        assert_eq!(sizes(&desktop), was);
    }
    assert_eq!(columns(&desktop).concat(), [1, 3, 4, 5, 6, 7, 8, 2]);
    desktop.apply(Command::RemoveWindow(w(5)));
    assert!((1..=8).filter(|raw| *raw != 5).all(|raw| wide(&desktop, raw) == 800.));
}

#[test]
fn widths_go_round_in_both_directions() {
    let mut desktop = screen(3);
    let mut widths = |what, count: u32| -> Vec<f64> {
        let mut next = || {
            ask(&mut desktop, 2, what);
            assert_eq!((wide(&desktop, 1), wide(&desktop, 3)), (800., 800.));
            wide(&desktop, 2)
        };
        (0..count).map(|_| next()).collect()
    };
    assert_eq!(widths(Ask::NextSize, 5), [1066., 1600., 533., 800., 1066.]);
    assert_eq!(widths(Ask::Turn, 5), [800., 533., 1600., 1066., 800.]);
    // From a width that is not in the list to the next one, with a gap as well.
    let mut desktop = with(Tiling { layout: &Scrolling, gap: 7., ..Tiling::default() }, 2);
    pull(&mut desktop, 1, RIGHT, 1000., 0.);
    ask(&mut desktop, 1, Ask::NextSize);
    assert_eq!(wide(&desktop, 1), 1277.);
    ask(&mut desktop, 1, Ask::Turn);
    assert_eq!(wide(&desktop, 1), 956.);
}

#[test]
fn a_lone_column_has_the_width_that_the_user_gives_it_and_only_then() {
    let mut desktop = screen(1);
    ask(&mut desktop, 1, Ask::NextSize);
    assert_eq!(x(&desktop, 1), (534., 1067.));
    let mut desktop = screen(2);
    desktop.apply(Command::RemoveWindow(w(2)));
    assert_eq!(x(&desktop, 1), (0., 1600.));
}

#[test]
fn widths_that_are_less_than_a_window_can_be_are_left_out() {
    let mut desktop = screen(1);
    open_large(&mut desktop, 2, 900., 0.);
    let mut widths = Vec::new();
    for _ in 0..4 {
        ask(&mut desktop, 2, Ask::NextSize);
        widths.push(wide(&desktop, 2));
    }
    assert_eq!(widths, [1066., 1600., 900., 1066.]);
}

#[test]
fn a_window_goes_into_the_column_beside_it_and_out_to_either_side() {
    let mut desktop = screen(3);
    pull(&mut desktop, 1, RIGHT, 600., 0.);
    let one = wide(&desktop, 1);
    assert!(ask(&mut desktop, 2, Ask::Column(Side::Left)));
    assert_eq!(columns(&desktop), [vec![1, 2], vec![3]]);
    assert!(ask(&mut desktop, 3, Ask::Column(Side::Left)));
    assert_eq!(columns(&desktop), [vec![1, 2, 3]]);
    assert_eq!([1, 2, 3].map(|raw| y(&desktop, raw)), [(0., 300.), (300., 600.), (600., 900.)]);
    // As wide as the column it leaves.
    assert!(ask(&mut desktop, 2, Ask::Column(Side::Right)));
    assert_eq!((columns(&desktop), wide(&desktop, 2)), (vec![vec![1, 3], vec![2]], one));
    assert!(ask(&mut desktop, 1, Ask::Column(Side::Left)));
    assert_eq!((columns(&desktop), order(&desktop)), (vec![vec![1], vec![3], vec![2]], vec![1, 3, 2]));
    assert!(!ask(&mut desktop, 1, Ask::Column(Side::Left)), "nothing is there");
    assert!(!ask(&mut desktop, 1, Ask::Column(Side::Top)));
}

#[test]
fn a_key_puts_no_window_into_a_column_that_is_full() {
    let mut desktop = screen(1);
    open_large(&mut desktop, 2, 0., 800.);
    assert!(!ask(&mut desktop, 1, Ask::Column(Side::Right)));
    assert_eq!(columns(&desktop), [[1], [2]]);
}

#[test]
fn a_window_moves_past_the_column_that_can_be_seen_and_up_and_down_in_its_own() {
    let mut desktop = screen(4);
    pull(&mut desktop, 1, RIGHT, 300., 0.);
    let one = wide(&desktop, 1);
    minimized(&mut desktop, 2, true);
    assert!(ask(&mut desktop, 1, Ask::Move(Side::Right)));
    assert_eq!((columns(&desktop), wide(&desktop, 1)), (vec![vec![3], vec![1], vec![4]], one));
    minimized(&mut desktop, 2, false);
    assert_eq!(columns(&desktop), [[2], [3], [1], [4]]);
    assert!(!ask(&mut desktop, 4, Ask::Move(Side::Right)), "nothing is there");

    ask(&mut desktop, 4, Ask::Column(Side::Left));
    pull(&mut desktop, 1, Edges { bottom: true, ..NONE }, 0., 300.);
    assert!(!ask(&mut desktop, 1, Ask::Move(Side::Top)));
    assert!(ask(&mut desktop, 1, Ask::Move(Side::Bottom)));
    assert_eq!((columns(&desktop)[2].clone(), y(&desktop, 1)), (vec![4, 1], (600., 900.)));
    // Only the window goes, not the others in its column.
    assert!(ask(&mut desktop, 1, Ask::Move(Side::Left)));
    assert_eq!(columns(&desktop), [[2], [3], [1], [4]]);
}

#[test]
fn a_window_lands_in_a_column_between_two_or_in_the_place_of_another() {
    let mut desktop = screen(4);
    put(&mut desktop, 4, Spot::At(Place::Beside(w(1), Side::Bottom)));
    put(&mut desktop, 3, Spot::At(Place::Beside(w(1), Side::Bottom)));
    assert_eq!(columns(&desktop), [vec![1, 3, 4], vec![2]]);
    assert_eq!([1, 3, 4].map(|raw| y(&desktop, raw)), [(0., 225.), (225., 450.), (450., 900.)]);
    put(&mut desktop, 3, Spot::At(Place::Beside(w(4), Side::Left)));
    assert_eq!(columns(&desktop), [vec![3], vec![1, 4], vec![2]]);
    put(&mut desktop, 4, Spot::At(Place::Swap(w(2))));
    assert_eq!(columns(&desktop), [vec![3], vec![1, 2], vec![4]]);
    put(&mut desktop, 1, Spot::At(Place::Column(9)));
    assert_eq!((columns(&desktop), order(&desktop)), (vec![vec![3], vec![2], vec![4], vec![1]], vec![3, 2, 4, 1]));
    desktop.apply(Command::AddWindow(NewWindow { floats: Some(true), ..window(5) }));
    put(&mut desktop, 5, Spot::At(Place::Swap(w(3))));
    assert_eq!(columns(&desktop), [[3], [5], [2], [4], [1]]);
}

#[test]
fn a_window_that_does_not_fit_under_the_others_gets_a_column_of_its_own() {
    let mut desktop = screen(2);
    open_large(&mut desktop, 3, 0., 800.);
    put(&mut desktop, 3, Spot::At(Place::Beside(w(1), Side::Bottom)));
    assert_eq!((columns(&desktop), placed(&desktop, 3)), (vec![vec![1], vec![3], vec![2]], vec![1, 2, 3]));
    // Also when it finds out later, or when it comes back.
    let limits = |raw, height| Command::SetLimits { window: w(raw), min_size: Size::new(0., height), max_size: None };
    put(&mut desktop, 2, Spot::At(Place::Beside(w(1), Side::Bottom)));
    assert_eq!(columns(&desktop), [vec![1, 2], vec![3]]);
    let mut other = desktop.clone();
    desktop.apply(limits(2, 850.));
    assert_eq!(columns(&desktop), [[1], [2], [3]]);
    minimized(&mut other, 2, true);
    other.apply(limits(1, 850.));
    minimized(&mut other, 2, false);
    assert_eq!(columns(&other), [[1], [2], [3]]);
    // One that is taller than the area has no room there either.
    desktop.apply(limits(3, 1000.));
    assert_eq!((columns(&desktop), placed(&desktop, 3)), (vec![vec![1], vec![2]], vec![1, 2]));
}

#[test]
fn a_window_that_is_dropped_gives_way_and_nobody_else() {
    for place in [Place::Beside(w(4), Side::Bottom), Place::Beside(w(2), Side::Top), Place::Swap(w(3))] {
        let mut desktop = screen(0);
        open_large(&mut desktop, 1, 0., 800.);
        (2..=5).for_each(|raw| open(&mut desktop, raw));
        ask(&mut desktop, 3, Ask::Column(Side::Left));
        ask(&mut desktop, 4, Ask::Column(Side::Left));
        assert_eq!(columns(&desktop), [vec![1], vec![2, 3, 4], vec![5]]);
        put(&mut desktop, 1, Spot::At(place));
        assert_eq!(columns(&desktop), [vec![2, 3, 4], vec![1], vec![5]], "{place:?}");
        assert_eq!(order(&desktop), [2, 3, 4, 1, 5]);
    }
}

#[test]
fn whoever_has_no_room_in_a_column_any_more_has_one_beside_it_until_there_is() {
    let mut desktop = screen(3);
    ask(&mut desktop, 2, Ask::Column(Side::Left));
    let limits = |raw, height| Command::SetLimits { window: w(raw), min_size: Size::new(0., height), max_size: None };
    let was = desktop.clone();
    desktop.apply(limits(1, 850.));
    assert_eq!((columns(&desktop), placed(&desktop, 3)), (vec![vec![1], vec![2], vec![3]], vec![1, 2, 3]));
    let mut back = desktop.clone();
    back.apply(limits(1, 0.));
    assert_eq!(columns(&back), columns(&was));
    // What the user does with it is done with the columns that can be seen, and stays.
    assert_eq!(desktop.step(w(2), Side::Left), Step::To(w(1)));
    ask(&mut desktop, 2, Ask::NextSize);
    assert_eq!([1, 2].map(|raw| wide(&desktop, raw)), [800., 1066.]);
    desktop.apply(limits(1, 0.));
    assert_eq!(columns(&desktop), [[1], [2], [3]]);
}

#[test]
fn the_order_follows_the_strip_when_more_than_the_moved_window_has_another_place() {
    let mut desktop = screen(3);
    put(&mut desktop, 2, Spot::At(Place::Beside(w(1), Side::Bottom)));
    put(&mut desktop, 3, Spot::At(Place::Beside(w(1), Side::Bottom)));
    assert_eq!((columns(&desktop), order(&desktop)), (vec![vec![1, 3, 2]], vec![1, 3, 2]));
    desktop.apply(Command::SetLimits { window: w(1), min_size: Size::new(0., 700.), max_size: None });
    assert_eq!(columns(&desktop), [vec![1, 2], vec![3]]);
    ask(&mut desktop, 1, Ask::Move(Side::Bottom));
    assert_eq!((columns(&desktop), order(&desktop)), (vec![vec![2, 1], vec![3]], vec![2, 1, 3]));
}

#[test]
fn a_move_says_where_it_goes() {
    let mut desktop = screen(4);
    ask(&mut desktop, 2, Ask::Column(Side::Left));
    assert_eq!(columns(&desktop), [vec![1, 2], vec![3], vec![4]]);
    let steps = |desktop: &Desktop, raw| {
        [Side::Left, Side::Right, Side::Top, Side::Bottom].map(|side| desktop.step(w(raw), side))
    };
    // To the left nothing lies, and yet there is somewhere to go.
    assert_eq!(steps(&desktop, 1), [Step::Out, Step::Out, Step::End, Step::To(w(2))]);
    assert_eq!(desktop.toward(w(1), Side::Left), None);
    assert_eq!(steps(&desktop, 3), [Step::To(w(2)), Step::To(w(4)), Step::End, Step::End]);
    assert_eq!(steps(&desktop, 4), [Step::To(w(3)), Step::End, Step::End, Step::End]);
    choose(&mut desktop, &Free);
    assert_eq!(steps(&desktop, 1), [Step::End; 4]);
}

#[test]
fn a_column_is_whole_again_after_a_display_that_was_too_low_for_it() {
    let mut desktop = screen(1);
    open_large(&mut desktop, 2, 0., 400.);
    open_large(&mut desktop, 3, 0., 400.);
    ask(&mut desktop, 3, Ask::Column(Side::Left));
    let was = [1, 2, 3].map(|raw| desktop.window(w(raw)).unwrap().rect);
    assert_eq!(columns(&desktop), [vec![1], vec![2, 3]]);
    resize(&mut desktop, 1600., 700.);
    assert_eq!((columns(&desktop), placed(&desktop, 3)), (vec![vec![1], vec![2], vec![3]], vec![1, 2, 3]));
    resize(&mut desktop, 1600., 900.);
    assert_eq!([1, 2, 3].map(|raw| desktop.window(w(raw)).unwrap().rect), was);
}

#[test]
fn a_column_wider_than_the_screen_rests_at_each_of_its_ends() {
    let mut desktop = screen(1);
    open_large(&mut desktop, 2, 2000., 0.);
    assert_eq!(wide(&desktop, 2), 2000.);
    assert_eq!(desktop.strip(first(&desktop)).unwrap().stops, [0., 800., 1200.]);
}

#[test]
fn a_column_keeps_its_width_on_another_strip() {
    let mut desktop = screen(3);
    ask(&mut desktop, 3, Ask::Turn);
    let (width, there) = (wide(&desktop, 3), row(&desktop, 1)[1]);
    desktop.apply(Command::MoveToWorkspace { window: w(3), workspace: there });
    assert_eq!((width, wide(&desktop, 3)), (533., 533.));
}

#[test]
fn it_goes_on_with_a_tree_that_it_takes_over() {
    let mut desktop = laid(&Dwindle, 3);
    resize(&mut desktop, 1600., 900.);
    let was = [1, 2, 3].map(|raw| desktop.window(w(raw)).unwrap().rect);
    let on = first(&desktop);
    let changes = desktop.apply(Command::TakeOver { workspace: on, layout: &Scrolling });
    assert_eq!(changes, [Change::Workspace(on)]);
    open(&mut desktop, 4);
    let now = [1, 2, 3].map(|raw| desktop.window(w(raw)).unwrap().rect.size());
    assert_eq!((columns(&desktop), now), (vec![vec![1], vec![2, 3], vec![4]], was.map(Rect::size)));
    assert_eq!(x(&desktop, 4), (800., 1600.));
}

#[test]
fn the_view_follows_to_the_middle_when_that_is_the_setting() {
    let mut desktop = with(Tiling { layout: &Scrolling, follow: Follow::Centre, ..Tiling::default() }, 5);
    desktop.apply(Command::ActivateWindow(w(3)));
    assert_eq!(x(&desktop, 3), (480., 1440.));
}

#[test]
fn a_maximized_window_shows_its_next_size_when_it_is_none_any_more() {
    let mut desktop = screen(2);
    state(&mut desktop, 2, WindowState { maximized: true, ..WindowState::default() });
    ask(&mut desktop, 2, Ask::NextSize);
    state(&mut desktop, 2, WindowState::default());
    assert_eq!(wide(&desktop, 2), 1066.);
}

#[test]
fn a_direction_leads_to_the_tile_there_and_used_last() {
    let mut desktop = screen(4);
    ask(&mut desktop, 3, Ask::Column(Side::Left));
    assert_eq!(columns(&desktop), [vec![1], vec![2, 3], vec![4]]);
    let toward = |desktop: &Desktop, raw, side| desktop.toward(w(raw), side).map(|id| id.raw());
    assert_eq!(toward(&desktop, 1, Side::Right), Some(3));
    desktop.apply(Command::ActivateWindow(w(2)));
    desktop.apply(Command::ActivateWindow(w(1)));
    assert_eq!(toward(&desktop, 1, Side::Right), Some(2));
    assert_eq!(toward(&desktop, 2, Side::Bottom), Some(3));
    assert_eq!([Side::Left, Side::Top].map(|side| toward(&desktop, 1, side)), [None, None]);
    // One that covers the others is still in its place.
    state(&mut desktop, 2, WindowState { fullscreen: true, ..WindowState::default() });
    assert_eq!([Side::Left, Side::Bottom, Side::Right].map(|side| toward(&desktop, 2, side)), [1, 3, 4].map(Some));
    state(&mut desktop, 2, WindowState::default());

    // From one that floats by where it is in the picture, and to the one under it when nothing else is there.
    desktop.apply(Command::ActivateWindow(w(4)));
    desktop.apply(Command::AddWindow(NewWindow { floats: Some(true), ..window(5) }));
    desktop.apply(Command::SetRect { window: w(5), rect: Rect::new(1000., 100., 400., 400.) });
    assert_eq!((x(&desktop, 3), x(&desktop, 4)), ((0., 800.), (800., 1600.)));
    assert_eq!([Side::Left, Side::Right].map(|side| toward(&desktop, 5, side)), [2, 4].map(Some));
    choose(&mut desktop, &Free);
    assert_eq!(toward(&desktop, 1, Side::Right), None);
}

#[test]
fn after_a_column_got_another_width_the_strip_goes_on_from_what_is_seen() {
    let tiling = Tiling { layout: &Scrolling, column_width: 0.4, widths: vec![0.8], ..Tiling::default() };
    let mut desktop = with(tiling, 3);
    desktop.apply(Command::Ask { window: w(3), ask: Ask::NextSize });
    assert_eq!(x(&desktop, 3), (384., 1920.));
    desktop.apply(Command::ActivateWindow(w(2)));
    assert_eq!(x(&desktop, 2), (0., 768.));
}
