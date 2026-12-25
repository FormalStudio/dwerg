//! Random commands, and after each one what `Desktop` guarantees.

#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

mod common;

use std::collections::BTreeSet;

use common::{
    Random,
    layouts::{Halves, Row, Wild},
    o, output, w, window,
};
use dwerg_layout::{
    Arrangement, Ask, Change, Command, Count, Desktop, Displays, Edges, Follow, Free, Insets, Layout, Level, NewWindow,
    Node, Output, OutputId, Picker, Pin, Place, Point, Rect, Rules, Side, Size, Spot, Tile, Tiling, View, Window,
    WindowId, WindowState, Workspace, WorkspaceId,
};

const LAYOUTS: [&dyn Layout; 7] = [&Free, &Free, &Halves, &Halves, &Row, &Row, &Wild];

const TILES: [Tile; 8] = [
    Tile::Left,
    Tile::Right,
    Tile::Top,
    Tile::Bottom,
    Tile::TopLeft,
    Tile::TopRight,
    Tile::BottomLeft,
    Tile::BottomRight,
];

/// What a test asks of the generator beside numbers.
trait Things {
    fn rect(&mut self) -> Rect;
    fn output(&mut self, id: OutputId) -> Output;
    fn outputs(&mut self, desktop: &Desktop) -> Vec<Output>;
    fn state(&mut self) -> WindowState;
    fn tiling(&mut self) -> Tiling;
    fn spot(&mut self) -> Spot;
    fn side(&mut self) -> Side;
}

impl Things for Random {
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
            tile: self.pick(&TILES).filter(|_| self.one_in(2)),
        }
    }

    fn tiling(&mut self) -> Tiling {
        let mut layout = || self.pick(&LAYOUTS).unwrap();
        Tiling {
            layout: layout(),
            displays: vec![(o(1), layout()), (o(3), layout())],
            workspaces: vec![(2, layout())],
            gap: f64::from(self.below(3)) * 7.,
            outer_gap: f64::from(self.below(3)) * 5.,
            follow: if self.one_in(3) { Follow::Centre } else { Follow::Least },
            ..Tiling::default()
        }
    }

    fn spot(&mut self) -> Spot {
        let beside = w(1 + self.below(14));
        match self.below(6) {
            0 => Spot::Own,
            1 | 2 => Spot::Edge(self.pick(&TILES).unwrap()),
            3 => Spot::At(Place::Beside(beside, self.side())),
            4 => Spot::At(Place::Swap(beside)),
            _ => Spot::At(Place::Column(self.below(5) as usize)),
        }
    }

    fn side(&mut self) -> Side {
        self.pick(&[Side::Left, Side::Right, Side::Top, Side::Bottom]).unwrap()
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
    match random.below(42) {
        0 => Command::SetRules(Rules {
            count: if random.one_in(2) { Count::Dynamic } else { Count::Fixed(random.below(8)) },
            displays: [Displays::Primary, Displays::Together, Displays::Separate][random.below(3) as usize],
            primary: random.one_in(2).then_some(on),
            pins: (0..random.below(4))
                .map(|_| Pin { workspace: random.below(9), output: o(1 + random.below(4)) })
                .collect(),
            tiling: random.tiling(),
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
                floats: random.one_in(5).then(|| random.one_in(2)),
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
        21 | 26 | 27 => Command::Put { window: id, on: workspace, spot: random.spot() },
        28 | 29 => Command::SetLayout { workspace, layout: random.pick(&LAYOUTS).filter(|_| !random.one_in(4)) },
        30 => Command::SetFloating { window: id, floats: random.one_in(2) },
        31 | 32 => {
            let side = random.side();
            let asks = [Ask::Move(side), Ask::Column(side), Ask::NextSize, Ask::Turn];
            Command::Ask { window: id, ask: random.pick(&asks).unwrap() }
        }
        33..=35 => {
            let to = random.rect();
            let mut on = || random.one_in(3);
            let sides = Edges { left: on(), right: on(), top: on(), bottom: on() };
            Command::Pull { window: id, sides, to: Point::new(to.x, to.y) }
        }
        36 | 37 => Command::Scroll { workspace, to: random.rect().x },
        38..=40 => Command::Hold(random.one_in(3).then_some(id)),
        22 => {
            let least = random.rect().size();
            let least = if random.one_in(3) { least } else { Size::new(least.width / 5., least.height / 5.) };
            Command::SetLimits { window: id, min_size: least, max_size: Some(Size::new(3000., 3000.)) }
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
fn hold_windows(desktop: &Desktop, known: &BTreeSet<WindowId>, held: Option<WindowId>) {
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
        let Some(output) = output_of(desktop, window) else { continue };
        let held = held == Some(window.id);
        let cover = match window.state {
            _ if held => None,
            WindowState { fullscreen: true, .. } => Some(output.rect),
            WindowState { maximized: true, .. } => Some(output.work_area()),
            _ => None,
        };
        let leaf = desktop.arrangement(window.workspace).unwrap().contains(window.id);
        if let Some(cover) = cover {
            assert!(window.restore.is_some());
            let in_strip = leaf && desktop.strip(window.workspace).is_some();
            assert_eq!(window.rect, if in_strip { Rect { x: window.rect.x, ..cover } } else { cover });
        }
        // One in the hand and one that floats have their own size.
        let free = desktop.layout(window.workspace).unwrap() == &Free as &dyn Layout;
        let away = held || !leaf || !free && desktop.floats(window.id) && is_shown(desktop, window.id);
        assert!(cover.is_some() || !away || window.restore.is_none(), "{window:?}");
        assert!(!free || leaf == window.state.tile.is_some(), "{window:?}");
    }
}

fn hold_shares(node: &Node) {
    if let Node::Split { parts, .. } = node {
        let sum: f64 = parts.iter().map(|(share, _)| share).sum();
        assert!(parts.len() > 1 && (sum - 1.).abs() < 1e-6 && parts.iter().all(|(share, _)| *share > 0.), "{parts:?}");
        parts.iter().for_each(|(_, part)| hold_shares(part));
    }
}

/// What holds for the windows of a workspace that have a place in its arrangement.
fn hold_tiles(desktop: &Desktop, rules: &Rules, workspace: &Workspace, output: &Output, held: Option<WindowId>) {
    let (layout, arrangement) = (desktop.layout(workspace.id).unwrap(), desktop.arrangement(workspace.id).unwrap());
    let leaves = arrangement.windows();
    let unique: BTreeSet<_> = leaves.iter().copied().collect();
    let here: BTreeSet<_> = workspace.windows.iter().copied().collect();
    assert!(unique.len() == leaves.len() && unique.is_subset(&here), "a leaf twice, or of a window elsewhere");
    let order = desktop.order(workspace.id);
    assert_eq!((order.len(), order.iter().copied().collect::<BTreeSet<_>>()), (here.len(), here.clone()));

    let (gap, outer) = (rules.tiling.gap, rules.tiling.outer_gap);
    let area = output.work_area().inset(Insets { top: outer, right: outer, bottom: outer, left: outer });
    let free = layout == &Free as &dyn Layout;
    let tile = |id: &WindowId| {
        let window = desktop.window(*id).unwrap();
        let there = Some(*id) != held && is_shown(desktop, *id) && (free || !desktop.floats(*id));
        (there && window.restore.is_some()).then_some(window)
    };
    let covers = |window: &Window| window.state.fullscreen || window.state.maximized;
    let tiles: Vec<_> = leaves.iter().filter_map(tile).filter(|window| !covers(window)).collect();
    for tile in &tiles {
        let (rect, least) = (tile.rect, tile.min_size);
        assert!(rect.width >= least.width.max(200.) - 1e-6 && rect.height >= least.height.max(120.) - 1e-6, "{tile:?}");
        assert!(rect.y >= area.y && rect.y + rect.height <= area.y + area.height + 1e-6, "{tile:?} in {area:?}");
        let inside = rect.x >= area.x - 1e-6 && rect.x + rect.width <= area.x + area.width + 1e-6;
        assert!(inside || desktop.strip(workspace.id).is_some(), "{tile:?} in {area:?}");
    }
    let room = |rect: Rect| (rect.width + gap) * (rect.height + gap);
    let apart = |tiles: &[&Window]| {
        for (i, a) in tiles.iter().enumerate() {
            for b in &tiles[i + 1..] {
                let (a, b) = (a.rect, b.rect);
                let beside = a.x + a.width + gap <= b.x + 1e-6 || b.x + b.width + gap <= a.x + 1e-6;
                let over = a.y + a.height + gap <= b.y + 1e-6 || b.y + b.height + gap <= a.y + 1e-6;
                assert!(beside || over, "{a:?} and {b:?} overlap");
            }
        }
    };
    match arrangement {
        Arrangement::Free { groups } => {
            groups.iter().for_each(hold_shares);
            for group in groups {
                let group = group.windows();
                assert!(!group.is_empty());
                apart(&tiles.iter().copied().filter(|tile| group.contains(&tile.id)).collect::<Vec<_>>());
            }
        }
        Arrangement::Fill(tree) => {
            hold_shares(tree);
            apart(&tiles);
            // One in the hand leaves its room open, and one that covers all is not in its own.
            let all_there = leaves.iter().filter(|id| Some(**id) != held).filter_map(tile).all(|w| !covers(w));
            if !tiles.is_empty() && all_there && held.is_none_or(|held| !leaves.contains(&held)) {
                let sum: f64 = tiles.iter().map(|tile| room(tile.rect)).sum();
                assert!((sum - room(area)).abs() < 1., "{sum} of {} is full", room(area));
            }
        }
        Arrangement::Strip(columns) => {
            columns.iter().for_each(|column| hold_shares(&column.node));
            apart(&tiles);
            let Some(strip) = desktop.strip(workspace.id) else { return assert!(tiles.is_empty()) };
            assert!(strip.stops.is_sorted_by(|a, b| a < b), "{:?}", strip.stops);
            assert!(strip.view >= strip.stops[0] && strip.view <= *strip.stops.last().unwrap(), "{strip:?}");
            assert!(strip.columns.windows(2).all(|two| two[1].x == two[0].x + two[0].width + gap), "{strip:?}");
            let used = desktop.windows().filter(|w| strip.column(w.id).is_some()).last();
            if let Some(column) = used.and_then(|window| strip.column(window.id)) {
                let (from, to) = (column.x - strip.view, column.x - strip.view + column.width - area.width);
                let covers = column.windows.iter().any(|id| covers(desktop.window(*id).unwrap()));
                assert!(
                    covers || from >= 0. && to <= 1e-6 || from <= 0. && to >= -1e-6,
                    "not whole: {column:?} {strip:?}"
                );
            }
        }
    }
    // Windows that a layout arranges lie under all others.
    if !free {
        let floating =
            |id: &WindowId| desktop.level(*id) == Level::Normal && desktop.window(*id).unwrap().restore.is_none();
        let first = workspace.windows.iter().position(floating).unwrap_or(workspace.windows.len());
        // But for one that is a dialog of one that floats.
        let over = |tile: &&Window| {
            let floats =
                lineage(desktop, tile.id).any(|w| w.restore.is_none() || desktop.floats(w.id) || Some(w.id) == held);
            floats || desktop.level(tile.id) > Level::Normal || desktop.is_over_panel(tile.id)
        };
        let at = |id| workspace.windows.iter().position(|other| *other == id).unwrap();
        assert!(tiles.iter().filter(|tile| !over(tile)).all(|tile| at(tile.id) < first));
    }
    // A layout that forgets nobody has them all.
    if !free && layout != &Wild as &dyn Layout {
        assert!(here.iter().all(|id| desktop.floats(*id) || leaves.contains(id)), "one has no leaf");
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
    // One that stays on top hides which was used last, and so does one over the windows of a layout.
    let free = desktop.layout(workspace.id).unwrap() == &Free as &dyn Layout;
    let above = !free || workspace.windows.iter().filter(seen).any(|id| level(desktop, *id) == Level::Above);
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

fn hold(desktop: &Desktop, rules: &Rules, known: &BTreeSet<WindowId>, held: Option<WindowId>) {
    hold_windows(desktop, known, held);
    let outputs: Vec<OutputId> = desktop.outputs().map(|output| output.id).collect();
    if outputs.is_empty() {
        assert_eq!((desktop.primary_output(), desktop.output_in_use()), (None, None));
        // What waits is as it has to be as soon as there is an output, whichever.
        let mut connected = desktop.clone();
        connected.apply(Command::SetOutputs(vec![Output { id: o(9), ..output(1) }]));
        hold(&connected, rules, known, held);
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
            hold_tiles(desktop, rules, workspace, desktop.output(*output).unwrap(), held);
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
fn stay(before: &Desktop, after: &Desktop, command: &Command, held: Option<WindowId>) {
    for is in after.all_windows() {
        let Some(was) = before.window(is.id) else { continue };
        match command {
            Command::SetRect { window, .. } | Command::Put { window, .. } if *window == is.id => continue,
            Command::Hold(_) if held == Some(is.id) => continue,
            _ => {}
        }
        let home = |window: &Window| window.restore.unwrap_or(window.rect);
        let (old, new) = (home(was), home(is));
        if matches!(command, Command::SetSize { window, .. } if *window == is.id) {
            assert_eq!((old.x, old.y, was.workspace), (new.x, new.y, is.workspace));
            continue;
        }
        assert_eq!(old.size(), new.size(), "{:?}", is.id);
        // A dialog goes along with a parent in a strip.
        if is.parent.is_some() && after.strip(is.workspace).is_some() {
            continue;
        }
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
                && before.layout(workspace.id) == after.layout(workspace.id)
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

/// Where everything is, with the windows of a strip as from its start.
fn picture(desktop: &Desktop) -> Vec<(WindowId, Rect)> {
    let place = |window: &Window| {
        let view =
            desktop.strip(window.workspace).filter(|strip| strip.column(window.id).is_some()).map_or(0., |s| s.view);
        // The dialogs of a strip's windows go along with them.
        let dialog = window.parent.is_some() && desktop.strip(window.workspace).is_some() && window.restore.is_none();
        (window.id, Rect { x: if dialog { 0. } else { window.rect.x + view }, ..window.rect })
    };
    desktop.all_windows().filter(|window| is_shown(desktop, window.id)).map(place).collect()
}

/// A window that is away for a while, and a workspace that has another layout for a while, leave everything as it was.
fn come_back(desktop: &Desktop, held: Option<WindowId>, seed: u64) {
    let mut random = Random(seed ^ desktop.all_windows().count() as u64);
    let tiles: Vec<_> = desktop.all_windows().filter(|w| w.restore.is_some() && is_shown(desktop, w.id)).collect();
    let Some(window) = random.pick(&tiles).filter(|_| held.is_none() && desktop.outputs().count() > 0) else { return };
    // One that answers anything does so each time it is asked.
    let wild = |raw| common::row(desktop, raw).iter().any(|on| desktop.layout(*on).unwrap() == &Wild as &dyn Layout);
    if (1..=4).any(wild) {
        return;
    }
    let (id, workspace, state) = (window.id, window.workspace, window.state);
    let was = picture(desktop);
    let after = |commands: Vec<Command>| {
        let mut desktop = desktop.clone();
        commands.into_iter().for_each(|command| drop(desktop.apply(command)));
        desktop
    };

    let moved = Command::SetRect { window: id, rect: random.rect() };
    let back = after(vec![Command::Hold(Some(id)), moved, Command::Hold(None)]);
    assert_eq!(picture(&back), was, "{id:?} was in the hand");

    let away = Command::SetState { window: id, state: WindowState { minimized: true, ..state } };
    let back = after(vec![away, Command::SetState { window: id, state }]);
    assert_eq!(picture(&back), was, "{id:?} was minimized");

    if !desktop.floats(id) {
        let floats = |floats| Command::SetFloating { window: id, floats };
        assert_eq!(picture(&after(vec![floats(true), floats(false)])), was, "{id:?} floated");
    }

    let (min_size, max_size) = (window.min_size, window.max_size);
    let large = Command::SetLimits { window: id, min_size: Size::new(9000., 9000.), max_size: None };
    let back = after(vec![large, Command::SetLimits { window: id, min_size, max_size }]);
    assert_eq!(picture(&back), was, "{id:?} had no room");

    let layout = |layout| Command::SetLayout { workspace, layout: Some(layout) };
    let own = desktop.layout(workspace).unwrap();
    let others: Vec<_> =
        [&Free as &'static dyn Layout, &Halves, &Row].into_iter().filter(|other| *other != own).collect();
    let mut row: Vec<_> = others.into_iter().map(layout).collect();
    row.push(layout(own));
    assert_eq!(picture(&after(row)), was, "{workspace:?} had other layouts");

    let output = output_of(desktop, window).unwrap();
    let mut other = random.output(output.id);
    other.rect = Rect { width: other.rect.width * 0.7, ..other.rect };
    let back = after(vec![Command::SetOutput(other), Command::SetOutput(output)]);
    let tiles = |desktop: &Desktop| {
        let mut picture = picture(desktop);
        picture.retain(|(id, _)| desktop.window(*id).unwrap().restore.is_some());
        picture
    };
    assert_eq!(tiles(&back), tiles(desktop), "another display and back");
}

fn run(seeds: std::ops::Range<u64>) {
    for seed in seeds {
        let mut random = Random(seed);
        let mut desktop = Desktop::new();
        let mut rules = Rules::default();
        let mut known = BTreeSet::new();
        let mut said = Vec::new();
        let mut held = None;
        for _ in 0..150 {
            let command = command(&mut random, &desktop);
            match &command {
                Command::SetRules(new) => rules = new.clone(),
                Command::AddWindow(new) => drop(known.insert(new.id)),
                Command::RemoveWindow(id) => drop(known.remove(id)),
                _ => {}
            }
            let was_held = held;
            held = match command {
                Command::Hold(id) => id.filter(|id| known.contains(id)),
                Command::Put { window, on, .. } if desktop.layout(on).is_some() => held.filter(|id| *id != window),
                Command::RemoveWindow(id) => held.filter(|held| *held != id),
                _ => held,
            };
            said.push(command.clone());
            let before = desktop.clone();
            let check = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let mut desktop = before.clone();
                let changes = desktop.apply(command.clone());
                hold(&desktop, &rules, &known, held);
                told(&before, &desktop, &changes);
                stay(&before, &desktop, &command, was_held);
                if said.len() % 5 == 0 {
                    come_back(&desktop, held, seed);
                }
                if let Command::SetOutputs(all) = &command {
                    assert!(desktop.outputs().eq(all));
                    assert!(!before.outputs().eq(all) || changes.is_empty(), "the same outputs again: {changes:?}");
                }
                desktop
            }));
            desktop = check.unwrap_or_else(|_| {
                let last = &said[said.len().saturating_sub(6)..];
                panic!("seed {seed}, after {} commands, the last {last:?}", said.len())
            });
        }
    }
}

// In parts, which run side by side.

#[test]
fn no_sequence_of_commands_loses_a_window_or_breaks_a_guarantee() {
    run(0..38);
}

#[test]
fn nor_does_a_second_lot() {
    run(1000..1038);
}

#[test]
fn nor_a_third() {
    run(2000..2038);
}

#[test]
fn nor_a_fourth() {
    run(3000..3038);
}

#[test]
fn nor_a_fifth() {
    run(4000..4038);
}

#[test]
fn nor_a_sixth() {
    run(5000..5038);
}

#[test]
fn nor_a_seventh() {
    run(6000..6038);
}

#[test]
fn nor_an_eighth() {
    run(7000..7038);
}
