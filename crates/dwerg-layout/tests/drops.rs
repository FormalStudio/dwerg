//! Where a window goes that is let go over windows that are laid out.

#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

mod common;

use common::{Random, output, tiles::*, w};
use dwerg_layout::{
    Ask, Command, Desktop, Dwindle, Free, Insets, Layout, Output, Place, Point, Rect, Rules, Scrolling, Side, Size,
    Spot, Tile, Tiling,
};

/// 1600 x 900 with windows 1 to `count`.
fn screen(layout: &'static dyn Layout, count: u32) -> Desktop {
    let mut desktop = laid(layout, 0);
    let rect = Rect::new(0., 0., 1600., 900.);
    desktop.apply(Command::SetOutput(Output { rect, reserved: Insets::default(), ..output(1) }));
    (1..=count).for_each(|raw| open(&mut desktop, raw));
    desktop
}

fn over(desktop: &Desktop, raw: u32, x: f64, y: f64) -> Place {
    desktop.over(w(raw), first(desktop), Point::new(x, y)).unwrap()
}

fn hold(desktop: &mut Desktop, raw: u32) {
    desktop.apply(Command::Hold(Some(w(raw))));
}

#[test]
fn a_quarter_at_each_side_of_a_tile_is_beside_it_and_its_middle_is_its_place() {
    // 1 has the left half, 2 and 3 share the right one.
    let mut desktop = screen(&Dwindle, 3);
    hold(&mut desktop, 3);
    let beside = |side| Place::Beside(w(1), side);
    assert_eq!(over(&desktop, 3, 199., 450.), beside(Side::Left));
    assert_eq!(over(&desktop, 3, 201., 450.), Place::Swap(w(1)));
    assert_eq!(over(&desktop, 3, 601., 450.), beside(Side::Right));
    assert_eq!(over(&desktop, 3, 400., 224.), beside(Side::Top));
    assert_eq!(over(&desktop, 3, 400., 676.), beside(Side::Bottom));
    // The nearest side in a corner, by the share of the tile.
    assert_eq!(over(&desktop, 3, 80., 80.), beside(Side::Top));
    // All of its own room is where it was.
    for (x, y) in [(801., 451.), (1200., 600.), (1599., 899.)] {
        assert_eq!(over(&desktop, 3, x, y), Place::Swap(w(3)));
    }
    let own = Rect::new(800., 450., 800., 450.);
    assert_eq!(desktop.lands(w(3), first(&desktop), Place::Swap(w(3))), Some(own));
}

#[test]
fn between_columns_and_past_the_last_one_is_a_new_column() {
    let mut desktop = screen(&Scrolling, 0);
    let tiling = Tiling { layout: &Scrolling, gap: 20., outer_gap: 10., ..Tiling::default() };
    desktop.apply(Command::SetRules(Rules { tiling, ..Rules::default() }));
    (1..=2).for_each(|raw| open(&mut desktop, raw));
    let on = first(&desktop);
    // From elsewhere, over the gap in the middle and the edges.
    assert_eq!(over(&desktop, 9, 798., 450.), Place::Beside(w(1), Side::Right));
    assert_eq!(over(&desktop, 9, 802., 450.), Place::Beside(w(2), Side::Left));
    assert_eq!(over(&desktop, 9, 1599., 450.), Place::Beside(w(2), Side::Right));
    assert_eq!(over(&desktop, 9, 0., 450.), Place::Beside(w(1), Side::Left));
    // Its own room, also when it is a column.
    hold(&mut desktop, 1);
    assert_eq!(over(&desktop, 1, 300., 450.), Place::Swap(w(1)));
    assert_eq!(over(&desktop, 1, 1590., 450.), Place::Beside(w(2), Side::Right));
    assert_eq!(desktop.lands(w(1), on, Place::Beside(w(2), Side::Right)), Some(Rect::new(810., 10., 780., 880.)));
}

#[test]
fn a_point_means_the_tile_that_a_moved_strip_has_there() {
    let mut desktop = screen(&Scrolling, 4);
    assert_eq!(over(&desktop, 9, 400., 450.), Place::Swap(w(3)));
    desktop.apply(Command::ActivateWindow(w(1)));
    assert_eq!(over(&desktop, 9, 400., 450.), Place::Swap(w(1)));
}

#[test]
fn among_free_windows_a_point_is_no_place_and_without_any_it_is_the_whole_area() {
    let empty = screen(&Scrolling, 0);
    assert_eq!(over(&empty, 1, 5., 5.), Place::Column(0));
    let mut free = screen(&Dwindle, 1);
    free.apply(Command::SetLayout { workspace: first(&free), layout: Some(&dwerg_layout::Free) });
    assert_eq!(free.over(w(1), first(&free), Point::new(5., 5.)), None);
}

#[test]
fn a_place_that_would_cost_another_window_its_own_leads_back() {
    let mut desktop = screen(&Dwindle, 0);
    open_large(&mut desktop, 1, 700., 0.);
    open_large(&mut desktop, 2, 700., 500.);
    open_large(&mut desktop, 3, 300., 300.);
    let was = desktop.window(w(3)).unwrap().rect;
    hold(&mut desktop, 3);
    assert_eq!(over(&desktop, 3, 10., 200.), Place::Beside(w(1), Side::Left));
    assert_eq!(desktop.lands(w(3), first(&desktop), Place::Beside(w(1), Side::Left)), Some(was));
}

#[test]
fn a_window_lands_where_it_was_said_to() {
    for layout in [&Dwindle as &'static dyn Layout, &Scrolling] {
        for seed in 1..60 {
            let mut random = Random(seed);
            let mut desktop = screen(layout, 0);
            for raw in 1..=5 {
                open_large(&mut desktop, raw, f64::from(random.below(6)) * 100., f64::from(random.below(6)) * 100.);
            }
            for _ in 0..12 {
                let raw = random.below(5) + 1;
                desktop.apply(Command::Ask { window: w(random.below(5) + 1), ask: Ask::Column(Side::Left) });
                hold(&mut desktop, raw);
                let (x, y) = (f64::from(random.below(1600)), f64::from(random.below(900)));
                let (place, on) = (over(&desktop, raw, x, y), first(&desktop));
                let said = desktop.lands(w(raw), on, place);
                put(&mut desktop, raw, Spot::At(place));
                let window = desktop.window(w(raw)).unwrap();
                assert_eq!(said, desktop.is_laid_out(w(raw)).then_some(window.rect), "{seed}: {raw} at {x}, {y}");
                assert!(window.rect.size() != Size::default());
            }
        }
    }
}

#[test]
fn among_free_windows_only_a_tile_that_is_there_has_a_place() {
    let mut desktop = screen(&Free, 3);
    let on = first(&desktop);
    let at = |desktop: &Desktop, x, y| desktop.over(w(3), on, Point::new(x, y));
    assert_eq!(at(&desktop, 400., 450.), None);
    put(&mut desktop, 1, Spot::Edge(Tile::Left));
    hold(&mut desktop, 3);
    assert_eq!(at(&desktop, 1200., 450.), None, "nobody is there");
    let below = Place::Beside(w(1), Side::Bottom);
    assert_eq!((at(&desktop, 400., 800.), at(&desktop, 400., 450.)), (Some(below), Some(Place::Swap(w(1)))));
    let there = Rect::new(0., 450., 800., 450.);
    assert_eq!(desktop.lands(w(3), on, below), Some(there));
    put(&mut desktop, 3, Spot::At(below));
    let rects = [1, 3].map(|raw| desktop.window(w(raw)).unwrap().rect);
    assert_eq!(rects, [Rect::new(0., 0., 800., 450.), there]);
    // Of two on each other it is the one in front, and never the window itself.
    put(&mut desktop, 2, Spot::Edge(Tile::Left));
    let on_top = |desktop: &Desktop, raw| desktop.over(w(raw), on, Point::new(400., 225.));
    assert_eq!((on_top(&desktop, 3), on_top(&desktop, 2)), (Some(Place::Swap(w(2))), Some(Place::Swap(w(1)))));
}
