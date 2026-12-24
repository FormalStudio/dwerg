//! Random commands, and after each one what `Desktop` guarantees.

#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

mod common;

use std::collections::BTreeSet;

use common::{o, output, w, window};
use dwerg_layout::{
    Change, Command, Count, Desktop, Displays, Insets, Level, NewWindow, Output, OutputId, Picker, Pin, Point, Rect,
    Rules, Size, Tile, View, Window, WindowId, WindowState, Workspace, WorkspaceId,
};

/// SplitMix64, so that a failure is the same failure on every run.
struct Random(u64);

impl Random {
    fn below(&mut self, end: u32) -> u32 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) % u64::from(end)) as u32
    }

    fn one_in(&mut self, of: u32) -> bool {
        self.below(of) == 0
    }

    fn rect(&mut self) -> Rect {
        let mut part = |end| f64::from(self.below(end));
        Rect::new(part(6000) - 500., part(1500) - 200., part(2000), part(1200))
    }

    /// One of the four, not always where it was, as large, or with the same edges.
    fn output(&mut self, id: OutputId) -> Output {
        let mut output = output(id.raw());
        if self.one_in(3) {
            (output.rect.width, output.rect.height) = (900., 1400.);
        }
        if self.one_in(3) {
            (output.rect.x, output.rect.y) = (f64::from(self.below(3)) * 1000., f64::from(self.below(3)) * 1500.);
        }
        if self.one_in(3) {
            let mut edge = || f64::from(self.below(3)) * 40.;
            output.reserved = Insets { top: edge(), right: edge(), bottom: edge(), left: edge() };
        }
        let notch = Rect::new(output.rect.width / 2. - 100., 0., 200., 38.);
        output.notch = self.one_in(4).then_some(notch);
        output
    }

    /// All outputs there are from now on.
    fn outputs(&mut self, desktop: &Desktop) -> Vec<Output> {
        let mut all: Vec<_> = desktop.outputs().cloned().collect();
        match self.below(6) {
            0 => {}
            1 => all.clear(),
            2 => all.reverse(),
            3 => {
                let new = (1..=4).map(o).find(|id| all.iter().all(|output| output.id != *id));
                if !all.is_empty() {
                    all.remove(self.below(all.len() as u32) as usize);
                }
                let at = self.below(all.len() as u32 + 1) as usize;
                new.into_iter().for_each(|id| all.insert(at, self.output(id)));
            }
            _ => {
                let first = self.below(4);
                all = (0..4).map(|i| o(1 + (first + i) % 4)).map(|id| self.output(id)).collect();
                all.retain(|_| !self.one_in(2));
            }
        }
        all
    }

    fn state(&mut self) -> WindowState {
        WindowState {
            minimized: self.one_in(5),
            maximized: self.one_in(5),
            fullscreen: self.one_in(6),
            level: [Level::Normal, Level::Normal, Level::Above, Level::OverFullscreen][self.below(4) as usize],
            sticky: self.one_in(6),
            tile: [None, None, Some(Tile::Left), Some(Tile::Right)][self.below(4) as usize],
        }
    }
}

/// Numbers from a small range, so that many name something that is gone or was never there.
fn command(random: &mut Random, desktop: &Desktop) -> Command {
    let id = w(1 + random.below(14));
    let on = o(1 + random.below(4));
    let all: Vec<WorkspaceId> = (1..=4).flat_map(|raw| common::row(desktop, raw)).collect();
    let gone = WorkspaceId::new(1).unwrap();
    let workspace = all.get(random.below(all.len() as u32 + 1) as usize).copied().unwrap_or(gone);
    let parent = (!random.one_in(3)).then(|| w(1 + random.below(14)));
    match random.below(26) {
        0 => Command::SetRules(Rules {
            count: if random.one_in(2) { Count::Dynamic } else { Count::Fixed(random.below(8)) },
            displays: [Displays::Primary, Displays::Together, Displays::Separate][random.below(3) as usize],
            primary: random.one_in(2).then_some(on),
            pins: (0..random.below(4))
                .map(|_| Pin { workspace: random.below(9), output: o(1 + random.below(4)) })
                .collect(),
        }),
        1 | 2 => Command::SetOutputs(random.outputs(desktop)),
        3 => Command::SetOutput(random.output(on)),
        4..=8 => {
            let rect = random.rect();
            Command::AddWindow(NewWindow {
                output: random.one_in(3).then_some(on),
                place: random.one_in(3).then_some(Point::new(rect.x, rect.y)),
                parent: parent.filter(|_| random.one_in(2)),
                size: rect.size(),
                state: if random.one_in(2) { random.state() } else { WindowState::default() },
                focus: !random.one_in(4),
                listed: !random.one_in(5),
                ..window(id.raw())
            })
        }
        9 => Command::RemoveWindow(id),
        10 | 11 => Command::ActivateWindow(id),
        12 | 13 => Command::ActivateWorkspace(workspace),
        14 | 15 => Command::MoveToWorkspace { window: id, workspace },
        16 => Command::MoveToNewWorkspace { window: id, before: workspace },
        17 | 18 => Command::SetRect { window: id, rect: random.rect() },
        19 | 20 => Command::SetState { window: id, state: random.state() },
        21 => Command::Tile { window: id, tile: random.state().tile },
        22 => {
            Command::SetLimits { window: id, min_size: random.rect().size(), max_size: Some(Size::new(3000., 3000.)) }
        }
        23 | 24 => Command::SetSize { window: id, size: random.rect().size() },
        _ => Command::SetParent { window: id, parent },
    }
}

/// The window and those it is a dialog of.
fn lineage(desktop: &Desktop, id: WindowId) -> impl Iterator<Item = &Window> {
    std::iter::successors(desktop.window(id), |window| desktop.window(window.parent?))
}

fn level(desktop: &Desktop, id: WindowId) -> Level {
    lineage(desktop, id).map(|w| w.state.level).max().unwrap()
}

fn is_shown(desktop: &Desktop, id: WindowId) -> bool {
    lineage(desktop, id).all(|w| !w.state.minimized)
}

fn output_of(desktop: &Desktop, window: &Window) -> Option<Output> {
    let has = |output: &&Output| desktop.workspaces(output.id).any(|w| w.id == window.workspace);
    desktop.outputs().find(has).cloned()
}

/// What can be said without an output too.
fn hold_windows(desktop: &Desktop, known: &BTreeSet<WindowId>) {
    let ids: BTreeSet<_> = desktop.all_windows().map(|w| w.id).collect();
    assert_eq!(&ids, known, "a window is lost or came back");
    let listed: BTreeSet<_> = desktop.windows().map(|w| w.id).collect();
    let expected: BTreeSet<_> = desktop.all_windows().filter(|w| w.listed).map(|w| w.id).collect();
    assert_eq!((listed.len(), &listed), (desktop.windows().count(), &expected));
    if let Some(focus) = desktop.focus() {
        assert!(desktop.window(focus).unwrap().listed && is_shown(desktop, focus));
        assert_eq!(desktop.windows().last().map(|w| w.id), Some(focus));
    }
    for window in desktop.all_windows() {
        assert!(window.parent.is_none_or(|parent| known.contains(&parent)));
        assert_eq!(desktop.level(window.id), level(desktop, window.id));
        for rect in [Some(window.rect), window.restore].into_iter().flatten() {
            assert!([rect.x, rect.y].iter().all(|v| v.abs() < 20_000.), "{rect:?}");
            assert!([rect.width, rect.height].iter().all(|v| (0. ..=4000.).contains(v)), "{rect:?}");
        }
        let WindowState { fullscreen, maximized, tile, .. } = window.state;
        assert_eq!(window.restore.is_some(), fullscreen || maximized || tile.is_some());
        let Some(output) = output_of(desktop, window) else { continue };
        let area = output.work_area();
        match (fullscreen, maximized, tile) {
            (true, ..) => assert_eq!(window.rect, output.rect),
            (_, true, _) => assert_eq!(window.rect, area),
            (.., Some(tile)) => {
                assert!((window.rect.width - area.width / 2.).abs() < 1. && window.rect.height == area.height);
                let right = window.rect.x + window.rect.width == area.x + area.width;
                assert!(if tile == Tile::Left { window.rect.x == area.x } else { right });
            }
            _ => {}
        }
    }
}

/// Who is over the panel, from what is on top: the family of a fullscreen window that is there itself.
fn hold_layers(desktop: &Desktop, workspace: &Workspace) {
    let over: Vec<_> = workspace.windows.iter().copied().filter(|id| desktop.is_over_panel(*id)).collect();
    assert!(workspace.windows.ends_with(&over), "over the panel and under a window that is not");
    let lower = |id: &&WindowId| level(desktop, **id) < Level::OverFullscreen;
    assert!(workspace.windows.iter().filter(|id| !lower(id)).all(|id| over.contains(id)));
    let game =
        |id: WindowId| lineage(desktop, id).find(|w| w.state.fullscreen && w.workspace == workspace.id).map(|w| w.id);
    let seen = |id: &&WindowId| is_shown(desktop, **id) && desktop.window(**id).unwrap().listed;
    let top = workspace.windows.iter().rev().filter(lower).find(seen).copied();
    let family: Vec<_> = over.iter().filter(lower).copied().collect();
    // One that stays on top hides which was used last.
    let above = workspace.windows.iter().filter(seen).any(|id| level(desktop, *id) == Level::Above);
    let expected = top.and_then(game).filter(|_| !above || !family.is_empty());
    let expected: Vec<_> = workspace
        .windows
        .iter()
        .filter(lower)
        .copied()
        .filter(|id| expected.is_some_and(|game| lineage(desktop, *id).any(|w| w.id == game)))
        .collect();
    assert_eq!(family, expected, "over the panel on {:?}", workspace.id);
}

fn hold(desktop: &Desktop, rules: &Rules, known: &BTreeSet<WindowId>) {
    hold_windows(desktop, known);
    let outputs: Vec<OutputId> = desktop.outputs().map(|output| output.id).collect();
    if outputs.is_empty() {
        assert_eq!((desktop.primary_output(), desktop.output_in_use()), (None, None));
        // What waits is as it has to be as soon as there is an output, whichever.
        let mut connected = desktop.clone();
        connected.apply(Command::SetOutputs(vec![Output { id: o(9), ..output(1) }]));
        hold(&connected, rules, known);
        return;
    }
    let primary = rules.primary.filter(|id| outputs.contains(id)).or(outputs.first().copied());
    assert_eq!(desktop.primary_output(), primary);
    let mut seen: Vec<WindowId> = Vec::new();
    for output in &outputs {
        let row: Vec<_> = desktop.workspaces(*output).collect();
        let active = desktop.active_workspace(*output).unwrap();
        let index = row.iter().position(|w| w.id == active).unwrap();
        for workspace in &row {
            for (i, id) in workspace.windows.iter().enumerate() {
                let window = desktop.window(*id).unwrap();
                assert_eq!(window.workspace, workspace.id);
                if let Some(parent) = window.parent.and_then(|p| workspace.windows.iter().position(|id| *id == p)) {
                    assert!(parent < i, "a dialog is under its parent");
                }
                if window.state.sticky {
                    assert_eq!(workspace.id, active);
                }
            }
            hold_layers(desktop, workspace);
            // With the sticky windows, whose parent can be on another workspace.
            let mut windows = desktop.placement_at(*output, View::Desktop, workspace.id, Picker::Gnome).windows;
            windows.retain(|(id, _)| {
                desktop.window(*id).unwrap().workspace == workspace.id
                    || lineage(desktop, *id).any(|window| window.state.sticky)
            });
            for (i, (id, _)) in windows.iter().enumerate() {
                let parent = desktop.window(*id).unwrap().parent;
                assert!(windows[i..].iter().all(|(other, _)| Some(*other) != parent), "a dialog is under its parent");
            }
            seen.extend(&workspace.windows);
        }
        let empty = |i: usize| !row[i].windows.iter().any(|id| desktop.window(*id).unwrap().listed);
        let primary = desktop.primary_output() == Some(*output);
        match (rules.displays, rules.count) {
            (Displays::Primary, _) if !primary => assert_eq!(row.len(), 1),
            (Displays::Primary | Displays::Together, Count::Fixed(count)) => assert_eq!(row.len() as u32, count.max(1)),
            (Displays::Separate, Count::Fixed(_)) => assert!(!row.is_empty()),
            (Displays::Together, Count::Dynamic) => {
                assert!(row.len() >= 2 && row.len() == desktop.workspaces(outputs[0]).count());
                let first = desktop.active_workspace(outputs[0]).unwrap();
                assert_eq!(desktop.workspaces(outputs[0]).position(|w| w.id == first), Some(index));
                let used = |i: usize| {
                    outputs.iter().filter_map(|output| desktop.workspaces(*output).nth(i)).any(|workspace| {
                        workspace.windows.iter().any(|id| {
                            desktop.window(*id).unwrap().listed && !lineage(desktop, *id).any(|w| w.state.sticky)
                        })
                    })
                };
                let last = row.len() - 1;
                assert!(!used(last) || index == last, "no empty workspace at the end");
                assert!(row.len() == 2 || (0..last).all(|i| used(i) || i == index), "an empty workspace is left over");
            }
            (_, Count::Dynamic) => {
                assert!(row.len() >= 2 && (empty(row.len() - 1) || index == row.len() - 1));
                let idle = (0..row.len() - 1).filter(|i| empty(*i) && *i != index).count();
                assert!(idle == 0 || row.len() == 2, "an empty workspace is left over");
            }
        }
        for view in [View::Desktop, View::Windows, View::Apps] {
            let placement = desktop.placement(*output, view);
            assert_eq!(placement.workspaces.len(), row.len());
            let finite = |r: &Rect| {
                [r.x, r.y, r.width, r.height].iter().all(|v| v.is_finite()) && r.width >= 0. && r.height >= 0.
            };
            assert!(placement.windows.iter().all(|(_, rect)| finite(rect)), "{:?}", placement.windows);
            assert!(placement.workspaces.iter().all(|(_, rect)| finite(rect)));
            let ids: BTreeSet<_> = placement.windows.iter().map(|(id, _)| *id).collect();
            assert_eq!(ids.len(), placement.windows.len(), "a window is there twice");
        }
    }
    assert_eq!(seen.len(), known.len(), "a window is on no output, or on two workspaces");
    if let (Displays::Separate, Count::Fixed(count)) = (rules.displays, rules.count) {
        let count = count.max(1);
        for number in 1..=count {
            let workspace = desktop.numbered(number as usize).unwrap();
            let on = outputs.iter().find(|output| desktop.workspaces(**output).any(|w| w.id == workspace)).copied();
            let pin = rules.pins.iter().find(|pin| pin.workspace == number).map(|pin| pin.output);
            assert_eq!(on, pin.filter(|output| outputs.contains(output)).or(desktop.primary_output()));
        }
        assert_eq!(desktop.numbered(count as usize + 1), None);
    }
    if let Some(focus) = desktop.focus().and_then(|focus| desktop.window(focus)) {
        assert!(outputs.iter().any(|output| desktop.active_workspace(*output) == Some(focus.workspace)));
    }
}

/// A window keeps its size and its place in its output. On another one, or when its own has another size, it is inside,
/// and nothing says that it was anywhere else on the way.
fn stay(before: &Desktop, after: &Desktop, command: &Command) {
    for is in after.all_windows() {
        let Some(was) = before.window(is.id) else { continue };
        if matches!(command, Command::SetRect { window, .. } if *window == is.id) {
            continue;
        }
        let home = |window: &Window| window.restore.unwrap_or(window.rect);
        let (old, new) = (home(was), home(is));
        if matches!(command, Command::SetSize { window, .. } if *window == is.id) {
            assert_eq!((old.x, old.y, was.workspace), (new.x, new.y, is.workspace));
            continue;
        }
        assert_eq!(old.size(), new.size(), "{:?}", is.id);
        // Where nobody sees them, the windows are as on the output that was the primary one.
        let last = before.primary_output().and_then(|id| before.output(id)).cloned();
        let (from, to) = (output_of(before, was), output_of(after, is));
        let seen = to.is_some();
        if let (Some(from), Some(to)) = (from, to.or(last)) {
            let there = Rect { x: old.x + (to.rect.x - from.rect.x), y: old.y + (to.rect.y - from.rect.y), ..old };
            let same = from.rect == to.rect || (from.id == to.id || !seen) && from.rect.size() == to.rect.size();
            assert_eq!(new, if same { there } else { there.moved_into(to.work_area()) }, "{:?}", is.id);
        } else if !seen {
            assert_eq!(old, new, "{:?} moved", is.id);
        }
    }
}

/// What a caller sees who follows the changes only is what is there.
fn told(before: &Desktop, after: &Desktop, changes: &[Change]) {
    for (i, change) in changes.iter().enumerate() {
        assert!(!changes[i + 1..].contains(change), "{change:?} twice");
    }
    let ids: BTreeSet<_> = before.all_windows().chain(after.all_windows()).map(|w| w.id).collect();
    for id in ids {
        let (was, is) = (before.window(id), after.window(id));
        let beside = |w: &Window| Window { rect: Rect::default(), restore: None, ..w.clone() };
        let place = was.is_some() && was.map(beside) == is.map(beside);
        assert_eq!(changes.contains(&Change::Window(id)), is.is_some() && !place, "{id:?}");
        assert_eq!(changes.contains(&Change::Place(id)), place && was != is, "{id:?}");
        assert_eq!(changes.contains(&Change::WindowRemoved(id)), is.is_none());
    }
    for raw in 1..=4 {
        let on = o(raw);
        let (was, is) = (before.output(on), after.output(on));
        let is_primary = |desktop: &Desktop| desktop.primary_output() == Some(on);
        let other = was != is || is_primary(before) != is_primary(after);
        assert_eq!(changes.contains(&Change::Output(on)), is.is_some() && other);
        assert_eq!(changes.contains(&Change::OutputRemoved(on)), was.is_some() && is.is_none());
        let old: Vec<_> = before.workspaces(on).collect();
        for (i, workspace) in after.workspaces(on).enumerate() {
            let same = old.get(i).is_some_and(|w| w.id == workspace.id)
                && (before.active_workspace(on) == Some(workspace.id))
                    == (after.active_workspace(on) == Some(workspace.id));
            assert_eq!(changes.contains(&Change::Workspace(workspace.id)), !same);
            let was = (1..=4).flat_map(|raw| before.workspaces(o(raw))).find(|w| w.id == workspace.id);
            if let Some(was) = was {
                // `hold` has compared the last one with what is on top.
                let place = |desktop: &Desktop, id: &WindowId| {
                    (*id, level(desktop, *id), is_shown(desktop, *id), desktop.is_over_panel(*id))
                };
                let was: Vec<_> = was.windows.iter().map(|id| place(before, id)).collect();
                let is: Vec<_> = workspace.windows.iter().map(|id| place(after, id)).collect();
                assert_eq!(changes.contains(&Change::Stacking(workspace.id)), was != is);
            }
        }
    }
    let focus = (before.focus() != after.focus()).then_some(Change::Focus(after.focus()));
    assert_eq!(changes.iter().find(|change| matches!(change, Change::Focus(_))), focus.as_ref());
}

fn run(seeds: std::ops::Range<u64>) {
    for seed in seeds {
        let mut random = Random(seed);
        let mut desktop = Desktop::new();
        let mut rules = Rules::default();
        let mut known = BTreeSet::new();
        let mut said = Vec::new();
        for _ in 0..150 {
            let command = command(&mut random, &desktop);
            match &command {
                Command::SetRules(new) => rules = new.clone(),
                Command::AddWindow(new) => drop(known.insert(new.id)),
                Command::RemoveWindow(id) => drop(known.remove(id)),
                _ => {}
            }
            said.push(command.clone());
            let before = desktop.clone();
            let check = std::panic::catch_unwind(|| {
                let mut desktop = before.clone();
                let changes = desktop.apply(command.clone());
                hold(&desktop, &rules, &known);
                told(&before, &desktop, &changes);
                stay(&before, &desktop, &command);
                if let Command::SetOutputs(all) = &command {
                    assert!(desktop.outputs().eq(all));
                    assert!(!before.outputs().eq(all) || changes.is_empty(), "the same outputs again: {changes:?}");
                }
                desktop
            });
            desktop = check.unwrap_or_else(|_| {
                let last = &said[said.len().saturating_sub(6)..];
                panic!("seed {seed}, after {} commands, the last {last:#?}", said.len())
            });
        }
    }
}

// In four parts, which run side by side.

#[test]
fn no_sequence_of_commands_loses_a_window_or_breaks_a_guarantee() {
    run(0..75);
}

#[test]
fn nor_does_a_second_lot() {
    run(1000..1075);
}

#[test]
fn nor_a_third() {
    run(2000..2075);
}

#[test]
fn nor_a_fourth() {
    run(3000..3075);
}
