//! What a command costs with many windows, counted in allocations. It is done for each key and each step of a pointer.

#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

mod common;

use std::{
    alloc::{GlobalAlloc, Layout as Memory, System},
    cell::Cell,
};

use common::{
    layouts::{Halves, Row},
    row,
    tiles::*,
    w,
};
use dwerg_layout::{
    Command, Desktop, Dwindle, Free, Layout, Output, Point, Rect, Rules, Scrolling, Spot, Tile, Tiling, WindowState,
};

struct Counting;

thread_local! {
    static COUNT: Cell<usize> = const { Cell::new(0) };
}

// SAFETY: hands everything on to the system's allocator.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, memory: Memory) -> *mut u8 {
        COUNT.set(COUNT.get() + 1);
        unsafe { System.alloc(memory) }
    }

    unsafe fn dealloc(&self, at: *mut u8, memory: Memory) {
        unsafe { System.dealloc(at, memory) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

fn cost(desktop: &Desktop, command: Command) -> usize {
    let mut desktop = desktop.clone();
    let before = COUNT.get();
    let changes = desktop.apply(command);
    let cost = COUNT.get() - before;
    assert!(!changes.is_empty(), "nothing happened");
    cost
}

const LAYOUTS: [&dyn Layout; 5] = [&Free, &Halves, &Row, &Dwindle, &Scrolling];

/// `count` windows on an area that has room for all of them.
fn many(layout: &'static dyn Layout, count: u32) -> Desktop {
    let mut desktop = common::desktop(1, Rules { tiling: Tiling { layout, ..Tiling::default() }, ..Rules::default() });
    let rect = Rect::new(0., 0., 40_000., 40_000.);
    desktop.apply(Command::SetOutput(Output { rect, ..common::output(1) }));
    for raw in 1..=count {
        // So that a tree has the same depth everywhere.
        desktop.apply(Command::ActivateWindow(w((raw / 2).max(1))));
        open(&mut desktop, raw);
        if layout == &Free as &dyn Layout {
            // In pairs, one over the other.
            put(&mut desktop, raw, Spot::Edge(if raw % 2 == 1 { Tile::Left } else { Tile::Right }));
        }
    }
    assert_eq!(placed(&desktop, count).len(), count as usize);
    desktop
}

/// What activating, a pull, an opening and a change to each layout cost.
fn costs(layout: &'static dyn Layout, count: u32) -> [usize; 8] {
    let desktop = many(layout, count);
    let sides = LEFT;
    let window = (1..=count).rev().map(w).find(|id| !desktop.pulled(*id, sides).is_empty()).unwrap();
    let left = desktop.window(window).unwrap().rect.x;
    let to = Point::new(left - 10., 100.);
    let workspace = first(&desktop);
    let change = |to: &'static dyn Layout| {
        if to == layout { 0 } else { cost(&desktop, Command::SetLayout { workspace, layout: Some(to) }) }
    };
    [
        cost(&desktop, Command::ActivateWindow(w(count / 2))),
        cost(&desktop, Command::Pull { window, sides, to }),
        cost(&desktop, Command::AddWindow(common::window(count + 1))),
        change(&Free),
        change(&Halves),
        change(&Row),
        change(&Dwindle),
        change(&Scrolling),
    ]
}

#[test]
fn what_a_command_costs_grows_no_faster_than_the_windows() {
    for layout in LAYOUTS {
        let (some, all) = (costs(layout, 50), costs(layout, 100));
        println!("{layout:?}: {some:?} with 50, {all:?} with 100");
        for ((some, all), most) in some.into_iter().zip(all).zip([500, 1000, 1000, 1000, 1000, 1000, 1100, 1000]) {
            assert!(all <= most, "{layout:?}: {all} of {most}");
            assert!(all <= some * 21 / 10, "{layout:?}: {some} with 50 and {all} with 100");
        }
    }
}

/// What it costs to lay out windows that have not all room on a display, and to open one more there.
fn full(layout: &'static dyn Layout, count: u32, maximized: bool) -> [usize; 2] {
    let mut desktop = laid(&Free, count);
    if maximized {
        state(&mut desktop, 1, WindowState { maximized, ..WindowState::default() });
    }
    let change = Command::SetLayout { workspace: first(&desktop), layout: Some(layout) };
    let costs = cost(&desktop, change.clone());
    desktop.apply(change);
    [costs, cost(&desktop, Command::AddWindow(common::window(count + 1)))]
}

#[test]
fn windows_without_room_cost_no_more_than_others() {
    for (layout, maximized) in [&Dwindle as &dyn Layout, &Scrolling].into_iter().flat_map(|l| [(l, false), (l, true)]) {
        let (some, all) = (full(layout, 50, maximized), full(layout, 100, maximized));
        println!("{layout:?}, maximized: {maximized}: {some:?} with 50, {all:?} with 100");
        for (some, all) in some.into_iter().zip(all) {
            assert!(all <= 1100 && all <= some * 21 / 10, "{layout:?}: {some} with 50 and {all} with 100");
        }
    }
}

#[test]
fn windows_on_other_workspaces_cost_nothing_more() {
    for layout in LAYOUTS {
        let mut desktop = many(layout, 40);
        let there = row(&desktop, 1)[1];
        let alone = cost(&desktop, Command::ActivateWindow(w(20)));
        for raw in 41..=100 {
            open(&mut desktop, raw);
            desktop.apply(Command::MoveToWorkspace { window: w(raw), workspace: there });
        }
        desktop.apply(Command::ActivateWindow(w(40)));
        let beside = cost(&desktop, Command::ActivateWindow(w(20)));
        println!("{layout:?}: {alone} alone, {beside} with 60 elsewhere");
        assert!(beside <= alone + 60, "{layout:?}: {alone} alone, {beside} with 60 elsewhere");
    }
}

#[test]
fn a_window_in_the_hand_costs_nothing() {
    let mut desktop = many(&Halves, 100);
    desktop.apply(Command::Hold(Some(w(50))));
    let rect = desktop.window(w(50)).unwrap().rect;
    let step = Command::SetRect { window: w(50), rect: Rect { x: rect.x + 1., ..rect } };
    // The list with the one change.
    assert!(cost(&desktop, step) <= 1);
}
