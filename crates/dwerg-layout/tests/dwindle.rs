//! The layout in which each new window halves the place of another one.

#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

mod common;

use common::{output, tiles::*, w, window};
use dwerg_layout::{
    Ask, Command, Desktop, Dwindle, Free, Insets, NewWindow, Output, Place, Rect, Scrolling, Side, Size, Spot,
    WindowState,
};

fn ask(desktop: &mut Desktop, raw: u32, ask: Ask) -> bool {
    !desktop.apply(Command::Ask { window: w(raw), ask }).is_empty()
}

/// An area of that size at 0, 0.
fn resize(desktop: &mut Desktop, width: f64, height: f64) {
    let rect = Rect::new(0., 0., width, height);
    desktop.apply(Command::SetOutput(Output { rect, reserved: Insets::default(), ..output(1) }));
}

/// x, y, width and height of windows 1 to `count`.
fn rects(desktop: &Desktop, count: u32) -> Vec<[f64; 4]> {
    let rect = |raw| desktop.window(w(raw)).unwrap().rect;
    (1..=count).map(rect).map(|rect| [rect.x, rect.y, rect.width, rect.height]).collect()
}

/// 1600 x 900 with windows 1 to `count`.
fn screen(count: u32) -> Desktop {
    let mut desktop = laid(&Dwindle, 0);
    resize(&mut desktop, 1600., 900.);
    (1..=count).for_each(|raw| open(&mut desktop, raw));
    desktop
}

#[test]
fn a_new_window_halves_the_longer_side_of_the_one_in_use() {
    let mut desktop = screen(4);
    let four = [[0., 0., 800., 900.], [800., 0., 800., 450.], [800., 450., 400., 450.], [1200., 450., 400., 450.]];
    assert_eq!(rects(&desktop, 4), four);
    desktop.apply(Command::ActivateWindow(w(1)));
    open(&mut desktop, 5);
    assert_eq!(rects(&desktop, 5)[0], [0., 0., 800., 450.]);
    assert_eq!(rects(&desktop, 5)[4], [0., 450., 800., 450.]);
    assert_eq!((&rects(&desktop, 4)[1..], order(&desktop)), (&four[1..], vec![1, 5, 2, 3, 4]));
}

#[test]
fn only_the_other_half_takes_the_place_of_a_window_that_closes() {
    let mut desktop = screen(4);
    pull(&mut desktop, 4, LEFT, 1100., 0.);
    let was = rects(&desktop, 4);
    desktop.apply(Command::RemoveWindow(w(2)));
    let rect = |raw| desktop.window(w(raw)).unwrap().rect;
    assert_eq!(x(&desktop, 1), (0., 800.));
    assert_eq!((rect(3), rect(4)), (Rect::new(800., 0., 300., 900.), Rect::new(1100., 0., 500., 900.)));
    assert_eq!((was[2][2], was[3][2]), (300., 500.));
}

#[test]
fn a_window_that_is_maximized_or_minimized_is_halved_by_its_own_place() {
    let mut desktop = screen(2);
    let mut expected = desktop.clone();
    open(&mut expected, 3);
    state(&mut desktop, 2, WindowState { maximized: true, ..WindowState::default() });
    open(&mut desktop, 3);
    state(&mut desktop, 2, WindowState::default());
    assert_eq!(rects(&desktop, 3), rects(&expected, 3));

    let mut desktop = laid(&Free, 3);
    resize(&mut desktop, 1600., 900.);
    minimized(&mut desktop, 2, true);
    choose(&mut desktop, &Dwindle);
    minimized(&mut desktop, 2, false);
    assert_eq!(rects(&desktop, 3), rects(&expected, 3));
}

#[test]
fn a_window_goes_where_it_has_room() {
    // Not in half the width, so below.
    let mut desktop = screen(1);
    open_large(&mut desktop, 2, 900., 300.);
    assert_eq!(rects(&desktop, 2), [[0., 0., 1600., 450.], [0., 450., 1600., 450.]]);
    // Not beside the one in use, but in the largest place.
    let mut desktop = screen(4);
    open_large(&mut desktop, 5, 700., 400.);
    assert_eq!(rects(&desktop, 5)[4], [0., 450., 800., 450.]);
    assert_eq!(order(&desktop), [1, 5, 2, 3, 4]);
    // In no half, but the other one can give way.
    let mut desktop = screen(1);
    open_large(&mut desktop, 2, 1000., 600.);
    assert_eq!(rects(&desktop, 2), [[0., 0., 600., 900.], [600., 0., 1000., 900.]]);
    let mut desktop = screen(0);
    open_large(&mut desktop, 1, 1000., 300.);
    open_large(&mut desktop, 2, 1000., 500.);
    assert_eq!(rects(&desktop, 2), [[0., 0., 1600., 400.], [0., 400., 1600., 500.]]);
}

#[test]
fn a_window_without_room_floats_and_gets_its_leaf_beside_the_one_in_use() {
    let mut desktop = screen(2);
    desktop.apply(Command::ActivateWindow(w(1)));
    let was = rects(&desktop, 2);
    open_large(&mut desktop, 3, 1500., 850.);
    assert_eq!((placed(&desktop, 3), rects(&desktop, 2)), (vec![1, 2], was));
    assert_eq!(order(&desktop), [1, 3, 2]);
    resize(&mut desktop, 4000., 1000.);
    assert_eq!((placed(&desktop, 3), y(&desktop, 3)), (vec![1, 2, 3], (150., 1000.)));
}

#[test]
fn splits_turn_with_the_area_and_back() {
    let mut desktop = screen(4);
    pull(&mut desktop, 1, RIGHT, 1000., 0.);
    let was = rects(&desktop, 4);
    resize(&mut desktop, 900., 1600.);
    let turned = [[0., 0., 900., 1000.], [0., 1000., 450., 600.], [450., 1000., 450., 200.], [450., 1200., 450., 400.]];
    assert_eq!(rects(&desktop, 4), turned);
    resize(&mut desktop, 800., 1600.);
    resize(&mut desktop, 1600., 900.);
    assert_eq!(rects(&desktop, 4), was);
    // While another layout is in use the area turns as well.
    choose(&mut desktop, &Scrolling);
    resize(&mut desktop, 900., 1600.);
    choose(&mut desktop, &Dwindle);
    assert_eq!(rects(&desktop, 4), turned);
}

#[test]
fn the_next_size_goes_round_and_leaves_out_what_changes_nothing() {
    let mut desktop = screen(2);
    let mut widths = |raw, count: u32| -> Vec<f64> {
        let mut next = || {
            ask(&mut desktop, raw, Ask::NextSize);
            desktop.window(w(raw)).unwrap().rect.width
        };
        (0..count).map(|_| next()).collect()
    };
    assert_eq!(widths(1, 4), [1066., 533., 800., 1066.]);
    assert_eq!(widths(2, 3), [800., 1067., 534.]);
    let mut desktop = screen(1);
    assert!(!ask(&mut desktop, 1, Ask::NextSize), "it has no split");
    // At its smallest size 1/3 and 1/2 are the same.
    open_large(&mut desktop, 2, 800., 0.);
    let mut wide = Vec::new();
    for _ in 0..3 {
        ask(&mut desktop, 2, Ask::NextSize);
        wide.push(desktop.window(w(2)).unwrap().rect.width);
    }
    assert_eq!(wide, [1067., 800., 1067.]);
}

#[test]
fn keys_mean_the_split_that_can_be_seen() {
    let mut desktop = screen(3);
    minimized(&mut desktop, 3, true);
    assert_eq!(x(&desktop, 2), (800., 1600.));
    assert!(ask(&mut desktop, 2, Ask::NextSize));
    assert_eq!(x(&desktop, 2), (533., 1600.));
    assert!(ask(&mut desktop, 2, Ask::Turn));
    assert_eq!(rects(&desktop, 1), [[0., 0., 1600., 300.]]);
}

#[test]
fn a_split_turns_unless_that_would_cost_a_window_its_place() {
    let mut desktop = screen(2);
    ask(&mut desktop, 2, Ask::Turn);
    assert_eq!(rects(&desktop, 2), [[0., 0., 1600., 450.], [0., 450., 1600., 450.]]);
    ask(&mut desktop, 2, Ask::Turn);
    assert_eq!(rects(&desktop, 2), [[0., 0., 800., 900.], [800., 0., 800., 900.]]);
    let mut desktop = screen(1);
    open_large(&mut desktop, 2, 0., 800.);
    let was = rects(&desktop, 2);
    assert!(!ask(&mut desktop, 2, Ask::Turn));
    assert_eq!(rects(&desktop, 2), was);
}

#[test]
fn a_window_moves_past_its_neighbour_or_into_the_place_of_one() {
    let mut desktop = screen(2);
    pull(&mut desktop, 1, RIGHT, 600., 0.);
    assert!(ask(&mut desktop, 1, Ask::Move(Side::Right)));
    assert_eq!(rects(&desktop, 2), [[1000., 0., 600., 900.], [0., 0., 1000., 900.]]);
    assert_eq!(order(&desktop), [2, 1]);
    assert!(!ask(&mut desktop, 1, Ask::Move(Side::Right)), "nothing is there");
    assert!(!ask(&mut desktop, 1, Ask::Move(Side::Top)));

    // Of two beside it, to the one that was raised last.
    let mut desktop = screen(3);
    desktop.apply(Command::ActivateWindow(w(2)));
    desktop.apply(Command::ActivateWindow(w(1)));
    assert!(ask(&mut desktop, 1, Ask::Move(Side::Right)));
    assert_eq!(rects(&desktop, 3), [[800., 0., 800., 450.], [0., 0., 800., 450.], [0., 450., 1600., 450.]]);
    assert_eq!(order(&desktop), [2, 1, 3]);
}

#[test]
fn a_window_lands_beside_a_tile_or_changes_places_with_it() {
    let mut desktop = screen(3);
    put(&mut desktop, 3, Spot::At(Place::Beside(w(1), Side::Left)));
    assert_eq!(rects(&desktop, 3), [[400., 0., 400., 900.], [800., 0., 800., 900.], [0., 0., 400., 900.]]);
    put(&mut desktop, 3, Spot::At(Place::Swap(w(2))));
    assert_eq!(rects(&desktop, 3), [[400., 0., 400., 900.], [0., 0., 400., 900.], [800., 0., 800., 900.]]);
    assert_eq!(order(&desktop), [2, 1, 3]);
    // One that floats has no place to give, so it opens there.
    desktop.apply(Command::AddWindow(NewWindow { floats: Some(true), ..window(4) }));
    put(&mut desktop, 4, Spot::At(Place::Swap(w(3))));
    assert_eq!(rects(&desktop, 4)[2..], [[800., 0., 800., 450.], [800., 450., 800., 450.]]);
}

#[test]
fn it_goes_on_with_a_strip_that_it_takes_over() {
    let mut desktop = laid(&Scrolling, 2);
    pull(&mut desktop, 1, RIGHT, 480., 0.);
    let on = first(&desktop);
    desktop.apply(Command::TakeOver { workspace: on, layout: &Dwindle });
    open(&mut desktop, 3);
    assert_eq!(placed(&desktop, 3), [1, 2, 3]);
    assert_eq!((x(&desktop, 1), x(&desktop, 3)), ((0., 640.), (1280., 1920.)));
    assert_eq!(desktop.window(w(3)).unwrap().rect.size(), Size::new(640., 1048.));
}
