//! Displays that come, go and change with the layouts that arrange every window.

#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

mod common;

use std::collections::BTreeSet;

use common::{Random, o, row, tiles::*, w, window};
use dwerg_layout::{
    Ask, Command, Count, Desktop, Displays, Dwindle, Edges, Free, Layout, NewWindow, Output, Pin, Place, Point, Rect,
    Rules, Scrolling, Side, Size, Spot, Tiling, WindowId, WorkspaceId,
};

const SIDES: [Side; 4] = [Side::Left, Side::Right, Side::Top, Side::Bottom];

/// Everything that can be asked about where windows are.
fn all(desktop: &Desktop) -> Vec<(WindowId, WorkspaceId, Rect, Vec<WindowId>)> {
    let of = |id| {
        let window = desktop.window(id).unwrap();
        (id, window.workspace, window.rect, desktop.order(window.workspace).to_vec())
    };
    desktop.all_windows().map(|window| of(window.id)).collect()
}

/// Windows on every display, moved and resized in a way that no layout would by itself.
fn used(random: &mut Random, desktop: &mut Desktop) {
    for raw in 1..=12 {
        let on = o(1 + random.below(3));
        let part = |random: &mut Random| f64::from(random.below(5)) * 100.;
        let min_size = Size::new(part(random), part(random));
        desktop.apply(Command::AddWindow(NewWindow { output: Some(on), min_size, ..window(raw) }));
        if random.one_in(3) {
            let on = desktop.numbered(1 + random.below(9) as usize).unwrap();
            desktop.apply(Command::MoveToWorkspace { window: w(raw), workspace: on });
        }
    }
    for _ in 0..30 {
        let (id, side) = (w(1 + random.below(12)), random.pick(&SIDES).unwrap());
        let ask = random.pick(&[Ask::Move(side), Ask::Column(side), Ask::NextSize, Ask::Turn]).unwrap();
        desktop.apply(match random.below(6) {
            0 | 1 => Command::Ask { window: id, ask },
            2 => {
                let to = Point::new(f64::from(random.below(5760)), f64::from(random.below(1080)));
                Command::Pull { window: id, sides: random.pick(&[LEFT, RIGHT, TOP]).unwrap(), to }
            }
            3 => {
                let on = desktop.window(id).unwrap().workspace;
                Command::Put { window: id, on, spot: Spot::At(Place::Beside(w(1 + random.below(12)), side)) }
            }
            4 => {
                Command::Scroll { workspace: desktop.window(id).unwrap().workspace, to: f64::from(random.below(4000)) }
            }
            _ => Command::ActivateWindow(id),
        });
        desktop.apply(Command::EndPull);
    }
}

#[test]
fn every_window_is_where_it_was_when_the_displays_are_the_first_ones_again() {
    let layouts: [[&'static dyn Layout; 3]; 4] = [
        [&Dwindle, &Dwindle, &Dwindle],
        [&Scrolling, &Scrolling, &Scrolling],
        [&Scrolling, &Free, &Dwindle],
        [&Dwindle, &Scrolling, &Free],
    ];
    for seed in 0..120 {
        let mut random = Random(seed);
        let which = layouts[seed as usize % layouts.len()];
        let displays = (1..=3).map(o).zip(which).collect();
        // Each workspace has its display in the settings, which is what brings it back, and no display is without one.
        let home = |random: &mut Random, workspace| if workspace > 3 { 1 + random.below(3) } else { workspace };
        let pins = (1..=9).map(|workspace| Pin { workspace, output: o(home(&mut random, workspace)) }).collect();
        let gap = f64::from(random.below(2)) * 8.;
        let tiling = Tiling { displays, gap, outer_gap: gap, ..Tiling::default() };
        let rules = Rules { count: Count::Fixed(9), displays: Displays::Separate, pins, tiling, ..Rules::default() };
        let mut desktop = common::desktop(3, rules);
        used(&mut random, &mut desktop);

        let was = all(&desktop);
        let first: Vec<Output> = desktop.outputs().cloned().collect();
        let numbered = |desktop: &Desktop| -> Vec<_> { (1..=9).map(|number| desktop.numbered(number)).collect() };
        let numbers = numbered(&desktop);
        for _ in 0..12 {
            let mut now = first.clone();
            now.retain(|_| !random.one_in(3));
            for output in &mut now {
                if random.one_in(3) {
                    (output.rect.width, output.rect.height) =
                        random.pick(&[(1280., 720.), (1080., 1920.), (3440., 1440.)]).unwrap();
                }
            }
            desktop.apply(Command::SetOutputs(now.clone()));
            assert_eq!(numbered(&desktop), numbers, "seed {seed}");
            let there: BTreeSet<_> =
                now.iter().flat_map(|output| desktop.workspaces(output.id)).map(|w| w.id).collect();
            assert!(now.is_empty() || desktop.all_windows().all(|window| there.contains(&window.workspace)));
        }
        desktop.apply(Command::SetOutputs(first));
        assert_eq!(all(&desktop), was, "seed {seed}");
    }
}

#[test]
fn a_window_that_was_put_on_a_third_display_belongs_there() {
    // Its workspace ends with its display, so that it is the window that has a home.
    let mut desktop = common::desktop(3, common::rules(Count::Dynamic, Displays::Primary));
    desktop.apply(Command::AddWindow(NewWindow { output: Some(o(2)), ..window(1) }));
    common::connect(&mut desktop, &[1, 3]);
    assert!(row(&desktop, 1).contains(&desktop.window(w(1)).unwrap().workspace));
    let there = common::output(3).rect;
    let rect = Rect::new(there.x + 100., 100., 800., 600.);
    desktop.apply(Command::SetRect { window: w(1), rect });
    common::connect(&mut desktop, &[1, 2, 3]);
    assert_eq!(desktop.window(w(1)).unwrap().rect, rect);
    assert!(row(&desktop, 3).contains(&desktop.window(w(1)).unwrap().workspace));
}

/// Only the primary display keeps its workspaces when the others go, so those of two end at once.
#[test]
fn each_workspace_that_ended_comes_back_as_it_was_laid_out() {
    let tiling = Tiling { layout: &Dwindle, ..Tiling::default() };
    let mut desktop = common::desktop(3, Rules { displays: Displays::Primary, tiling, ..Rules::default() });
    for raw in 1..=4_u32 {
        desktop.apply(Command::AddWindow(NewWindow { output: Some(o(1 + raw.div_ceil(2))), ..window(raw) }));
    }
    let sides = Edges { right: true, ..NONE };
    pull(&mut desktop, 1, sides, 1920. + 500., 500.);
    pull(&mut desktop, 3, sides, 2. * 1920. + 700., 500.);
    // The workspaces are others then.
    let places = |desktop: &Desktop| all(desktop).into_iter().map(|(id, _, rect, order)| (id, rect, order)).collect();
    let was: Vec<_> = places(&desktop);
    common::connect(&mut desktop, &[1]);
    assert!(places(&desktop) != was);
    common::connect(&mut desktop, &[1, 2, 3]);
    assert_eq!(places(&desktop), was);
}

#[test]
fn a_layout_changed_with_ten_windows_and_back_leaves_every_one_where_it_was() {
    for (one, other) in [(&Free as &'static dyn Layout, &Dwindle as &'static dyn Layout), (&Dwindle, &Scrolling)] {
        for (one, other) in [(one, other), (other, one), (&Free, &Scrolling)] {
            let mut desktop = laid(one, 10);
            let sides = Edges { right: true, ..NONE };
            (1..=10).for_each(|raw| pull(&mut desktop, raw, sides, 700., 500.));
            let was = all(&desktop);
            choose(&mut desktop, other);
            assert!(all(&desktop) != was);
            choose(&mut desktop, one);
            assert_eq!(all(&desktop), was, "{one:?} and {other:?}");
            assert_eq!(row(&desktop, 1).len(), 2);
        }
    }
}
