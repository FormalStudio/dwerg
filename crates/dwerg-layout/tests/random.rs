//! Random commands, and after each one what `Desktop` guarantees.

#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

mod common;

use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
};

use common::{
    Random,
    layouts::{self, Halves, Row, Wild},
    o, output, w, window,
};
use dwerg_layout::{
    Arrangement, Ask, Axis, Change, Command, Count, Desktop, Displays, Dwindle, Edges, Follow, Free, Given, Insets,
    Layout, Level, NewWindow, Node, Output, OutputId, Over, Picker, Pin, Place, Point, Rect, Rules, Scroll, Scrolling,
    Side, Size, Spot, Standing, Tile, Tiling, View, Window, WindowId, WindowState, Workspace, WorkspaceId,
};

const LAYOUTS: [&dyn Layout; 9] = [&Free, &Free, &Halves, &Row, &Dwindle, &Dwindle, &Scrolling, &Scrolling, &Wild];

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
        }
    }

    fn tiling(&mut self) -> Tiling {
        let mut layout = || self.pick(&LAYOUTS).unwrap();
        Tiling {
            layout: layout(),
            displays: vec![(o(1), layout()), (o(3), layout())],
            workspaces: vec![(2, layout())],
            together: !self.one_in(4),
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

/// What a run knows of its desktop without asking it.
#[derive(Clone, Default)]
struct Known {
    rules: Rules,
    windows: BTreeSet<WindowId>,
    held: Option<WindowId>,
    /// Workspaces where somebody left out windows that the layout there would have taken.
    left_out: BTreeSet<WorkspaceId>,
    /// The last question about each, and the desktop and its rules as they were then.
    asked: BTreeMap<WorkspaceId, (u32, Desktop, Rules)>,
    /// Whether the user has a border in the hand.
    pulls: bool,
    /// Whether a hand is down on a window.
    presses: bool,
}

impl Known {
    fn learn(&mut self, before: &Desktop, command: &Command) {
        self.held = match command {
            Command::Hold(id) => id.filter(|id| self.windows.contains(id)),
            Command::Put { window, on, .. } if before.layout(*on).is_some() => self.held.filter(|id| id != window),
            Command::RemoveWindow(id) => self.held.filter(|held| held != id),
            _ => self.held,
        };
        match command {
            Command::SetRules(rules) => self.rules = rules.clone(),
            Command::AddWindow(new) => drop(self.windows.insert(new.id)),
            Command::RemoveWindow(id) => drop(self.windows.remove(id)),
            Command::Pull { .. } => self.pulls = true,
            Command::EndPull => self.pulls = false,
            Command::Press(_) | Command::Drift { .. } => self.presses = true,
            Command::EndPress => self.presses = false,
            Command::Arrange { workspace, .. } | Command::TakeOver { workspace, .. } => {
                self.left_out.insert(*workspace);
            }
            _ => {}
        }
    }
}

/// Numbers from a small range, so that many name something that is gone or was never there.
fn command(random: &mut Random, desktop: &Desktop, asked: &BTreeMap<WorkspaceId, (u32, Desktop, Rules)>) -> Command {
    let id = w(1 + random.below(14));
    let on = o(1 + random.below(4));
    let all: Vec<WorkspaceId> = (1..=4).flat_map(|raw| common::row(desktop, raw)).collect();
    let gone = WorkspaceId::new(1).unwrap();
    let workspace = all.get(random.below(all.len() as u32 + 1) as usize).copied().unwrap_or(gone);
    let parent = (!random.one_in(3)).then(|| w(1 + random.below(14)));
    match random.below(56) {
        0 => Command::SetRules(Rules {
            count: if random.one_in(2) { Count::Dynamic } else { Count::Fixed(random.below(8)) },
            displays: [Displays::Primary, Displays::Together, Displays::Separate][random.below(3) as usize],
            primary: random.one_in(2).then_some(on),
            pins: (0..random.below(4))
                .map(|_| Pin { workspace: random.below(9), output: o(1 + random.below(4)) })
                .collect(),
            tiling: random.tiling(),
            uncentred: random.one_in(2),
            detached: random.one_in(3),
            // Drawn aside, since one draw more would change all that a seed does after it.
            dash: {
                let mut aside = Random(random.0);
                aside.one_in(3).then(|| 24 + aside.below(73))
            },
        }),
        1 | 2 => Command::SetOutputs(random.outputs(desktop)),
        3 => Command::SetOutput(random.output(on)),
        4..=8 => {
            let rect = random.rect();
            Command::AddWindow(NewWindow {
                output: random.one_in(3).then_some(on),
                workspace: random.one_in(4).then_some(workspace),
                place: random.one_in(3).then_some(Point::new(rect.x, rect.y)),
                parent: parent.filter(|_| random.one_in(2)),
                size: rect.size(),
                state: if random.one_in(2) { random.state() } else { WindowState::default() },
                focus: !random.one_in(4),
                modal: random.one_in(3),
                standing: match random.below(8) {
                    0 => Standing::Drawn,
                    1 => Standing::Unlisted,
                    _ => Standing::Listed,
                },
                floats: random.one_in(5).then(|| random.one_in(2)),
                sized: random.one_in(4),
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
        46 => Command::EndPull,
        47 => Command::Press(id),
        48 => Command::EndPress,
        54 | 55 => Command::Drift { workspace, to: random.rect().x },
        36 | 37 => Command::Scroll { workspace, to: random.rect().x },
        38..=40 => Command::Hold(random.one_in(3).then_some(id)),
        22 => {
            let least = random.rect().size();
            let least = if random.one_in(3) { least } else { Size::new(least.width / 5., least.height / 5.) };
            Command::SetLimits { window: id, min_size: least, max_size: Some(Size::new(3000., 3000.)) }
        }
        25 | 41 => Command::TakeOver { workspace, layout: random.pick(&LAYOUTS).unwrap() },
        42..=44 => {
            // To the last question, or to one before it.
            let asked: Vec<_> = asked.iter().map(|(on, (question, ..))| (*on, *question)).collect();
            let (workspace, last) = random.pick(&asked).unwrap_or((workspace, 1));
            let question = last - u32::from(random.one_in(3));
            let (arrangement, focus) = (Arrangement::Fill(layouts::wild(random, 4)), random.one_in(3).then_some(id));
            Command::Arrange { workspace, question, arrangement, focus }
        }
        49 | 50 => Command::Focus((!random.one_in(4)).then_some(id)),
        51 => Command::Raise(id),
        53 => Command::Lower { window: id, under: desktop.above(id).into_iter().flat_map(|(_, over)| over).collect() },
        52 => Command::SetModal { window: id, modal: random.one_in(2) },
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
    let expected: BTreeSet<_> = desktop.all_windows().filter(|w| w.standing.is_listed()).map(|w| w.id).collect();
    assert_eq!((listed.len(), &listed), (desktop.windows().count(), &expected));
    if let Some(focus) = desktop.focus() {
        assert!(desktop.window(focus).unwrap().standing.takes_focus() && is_shown(desktop, focus));
        assert_eq!(desktop.used().last().map(|w| w.id), Some(focus));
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
        let free = is_free(desktop, window.workspace);
        let away = held || !leaf || !free && desktop.floats(window.id) && is_shown(desktop, window.id);
        assert!(cover.is_some() || !away || window.restore.is_none(), "{window:?}");
        let there = cover.is_none() && window.restore.is_some();
        // One without a height or a width is nowhere.
        let nowhere = window.rect.width * window.rect.height == 0.;
        let attached = desktop.attached_to(window.id).is_some();
        let seen = || nowhere || attached || desktop.outputs().any(|output| meets(output.rect, window.rect));
        assert!(window.restore.is_some() || window.over.is_some() || !is_shown(desktop, window.id) || seen());
        let named = desktop.tile(window.id).is_some();
        assert!(named == (free && leaf && there) || !is_shown(desktop, window.id), "{window:?}");
    }
}

fn is_free(desktop: &Desktop, workspace: WorkspaceId) -> bool {
    desktop.layout(workspace).unwrap() == &Free as &dyn Layout
}

fn own(window: &Window) -> Rect {
    window.restore.unwrap_or(window.rect)
}

/// From the middle of a window to the upper left corner of a place.
fn way(window: &Window, place: Rect) -> Point {
    let middle = window.rect.center();
    Point::new(place.x - middle.x.floor(), place.y - middle.y.floor())
}

/// The least room of a tree with some windows only, found the long way. In a group all others are room that is open.
fn least(desktop: &Desktop, node: &Node, gap: f64, group: bool, windows: &BTreeSet<WindowId>) -> Option<Size> {
    match node {
        Node::Window(id) if windows.contains(id) => {
            let min = desktop.window(*id).unwrap().min_size;
            Some(Size::new(min.width.max(200.).ceil(), min.height.max(120.).ceil()))
        }
        Node::Window(_) | Node::Hole => group.then_some(Size::default()),
        Node::Split { axis, parts } => {
            let least = |part: &(f64, Node)| least(desktop, &part.1, gap, group, windows);
            let all: Vec<_> = parts.iter().filter_map(least).collect();
            let sum = |of: fn(&Size) -> f64| all.iter().map(of).sum::<f64>() + gap * (all.len().max(1) - 1) as f64;
            let most = |of: fn(&Size) -> f64| all.iter().map(of).fold(0., f64::max);
            let size = match axis {
                Axis::Horizontal => Size::new(sum(|size| size.width), most(|size| size.height)),
                Axis::Vertical => Size::new(most(|size| size.width), sum(|size| size.height)),
            };
            (!all.is_empty()).then_some(size)
        }
    }
}

/// The windows of a workspace's arrangement that have room: from the one opened first, each that fits beside those before
/// it that do.
fn with_room(desktop: &Desktop, rules: &Rules, workspace: WorkspaceId) -> BTreeSet<WindowId> {
    let (gap, area) = (rules.tiling.gap, area(desktop, rules, workspace));
    let arrangement = desktop.arrangement(workspace).unwrap();
    let group = matches!(arrangement, Arrangement::Free { .. });
    let wide = if matches!(arrangement, Arrangement::Strip(_)) { f64::INFINITY } else { area.width };
    let mut all = BTreeSet::new();
    for node in arrangement.nodes() {
        let mut windows = node.windows();
        windows.retain(|id| group || is_shown(desktop, *id) && !desktop.floats(*id));
        windows.sort_by_key(|id| desktop.window(*id).unwrap().opened);
        let mut has = BTreeSet::new();
        for id in windows {
            has.insert(id);
            if !least(desktop, node, gap, group, &has).is_none_or(|l| l.width <= wide && l.height <= area.height) {
                has.remove(&id);
            }
        }
        // Who has none in a column has one of its own.
        let strip = matches!(arrangement, Arrangement::Strip(_));
        let alone =
            |id: &WindowId| strip && desktop.window(*id).unwrap().min_size.height.max(120.).ceil() <= area.height;
        let mut windows = node.windows();
        windows.retain(|id| has.contains(id) || is_shown(desktop, *id) && !desktop.floats(*id) && alone(id));
        all.extend(windows);
    }
    all
}

/// The work area without the outer gap.
fn area(desktop: &Desktop, rules: &Rules, workspace: WorkspaceId) -> Rect {
    let output = desktop.outputs().find(|output| desktop.workspaces(output.id).any(|w| w.id == workspace)).unwrap();
    let outer = rules.tiling.outer_gap;
    output.work_area().inset(Insets { top: outer, right: outer, bottom: outer, left: outer })
}

/// Where a dialog lies by its distance to the window it goes along with.
fn by_distance(desktop: &Desktop, window: &Window) -> Option<Rect> {
    let over = window.over?;
    let middle = way(desktop.window(over.window)?, Rect::default());
    Some(Rect { x: over.at.x - middle.x, y: over.at.y - middle.y, ..own(window) })
}

/// A place of a dialog, or one inside when nothing of it would be seen with the window it goes along with in the
/// picture.
fn beside(desktop: &Desktop, dialog: &Window, place: Rect) -> Rect {
    let over = dialog.over.and_then(|over| desktop.window(over.window));
    let (Some(over), Some(output)) = (over, output_of(desktop, dialog)) else { return place };
    let out = over.rect.x - over.rect.moved_into(output.work_area()).x;
    let shown = Rect { x: place.x - out, ..place };
    let shown = if meets(shown, output.rect) { shown } else { shown.moved_into(output.work_area()) };
    Rect { x: shown.x + out, ..shown }
}

/// Who has a place, and that a dialog lies the same way to its window for as long as that is laid out.
fn hold_places(desktop: &Desktop, rules: &Rules, held: Option<WindowId>) {
    let mut places = BTreeSet::new();
    for workspace in desktop.outputs().flat_map(|output| desktop.workspaces(output.id)).map(|workspace| workspace.id) {
        let free = is_free(desktop, workspace);
        let there = with_room(desktop, rules, workspace);
        let there = there.into_iter().filter(|id| Some(*id) != held && (free || !desktop.floats(*id)));
        places.extend(there);
    }
    for window in desktop.all_windows().filter(|window| is_shown(desktop, window.id)) {
        let covers = Some(window.id) != held && (window.state.fullscreen || window.state.maximized);
        assert_eq!(window.restore.is_some(), covers || places.contains(&window.id), "{window:?}");
        if let Some(parent) = desktop.attached_to(window.id).and_then(|parent| desktop.window(parent)) {
            let (own, over) = (own(window), parent.rect);
            let middle = |start: f64, long: f64, side: f64| (start + (long - side) / 2.).floor();
            let expected = (middle(over.x, over.width, own.width), middle(over.y, over.height, own.height));
            assert_eq!((own.x, own.y), expected, "{window:?} in the middle of {parent:?}");
            continue;
        }
        if Some(window.id) == held || window.over.is_some_and(|over| Some(over.window) == held) {
            continue;
        }
        let laid_out = |over: &&Window| over.workspace == window.workspace && places.contains(&over.id);
        let parent = lineage(desktop, window.id).skip(1).find(laid_out).filter(|parent| {
            let mut between = lineage(desktop, window.id).take_while(|over| over.id != parent.id);
            between.all(|over| !over.state.sticky && over.state.level == Level::Normal)
        });
        assert_eq!(window.over.map(|over| over.window), parent.map(|parent| parent.id), "{window:?}");
        if let Some(place) = by_distance(desktop, window) {
            assert_eq!(own(window), beside(desktop, window, place), "{window:?} of {parent:?}");
        }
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
fn hold_tiles(desktop: &Desktop, known: &Known, workspace: &Workspace) {
    let (rules, held) = (&known.rules, known.held);
    let (layout, arrangement) = (desktop.layout(workspace.id).unwrap(), desktop.arrangement(workspace.id).unwrap());
    let leaves = arrangement.windows();
    let unique: BTreeSet<_> = leaves.iter().copied().collect();
    let here: BTreeSet<_> = workspace.windows.iter().copied().collect();
    assert!(unique.len() == leaves.len() && unique.is_subset(&here), "a leaf twice, or of a window elsewhere");
    let order = desktop.order(workspace.id);
    assert_eq!((order.len(), order.iter().copied().collect::<BTreeSet<_>>()), (here.len(), here.clone()));

    let (gap, area) = (rules.tiling.gap, area(desktop, rules, workspace.id));
    let free = is_free(desktop, workspace.id);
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
                for tile in tiles.iter().filter(|_| free).filter(|tile| group.contains(&tile.id)) {
                    let name = desktop.tile(tile.id).unwrap();
                    hold_name(name, tile.rect, area);
                }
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
            let stays = known.pulls || known.presses;
            let rests = strip.view >= strip.stops[0] && strip.view <= *strip.stops.last().unwrap();
            assert!(rests || stays, "{strip:?}");
            assert!(strip.columns.windows(2).all(|two| two[1].x == two[0].x + two[0].width + gap), "{strip:?}");
            // A dialog is in the picture when its window is. On another workspace than it, it moves no strip.
            let column = |window: &Window| {
                lineage(desktop, window.id)
                    .find_map(|window| strip.column(window.id))
                    .filter(|_| window.workspace == workspace.id && is_shown(desktop, window.id))
            };
            if let Some(column) = desktop.used().filter_map(column).last().filter(|_| !stays) {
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
        // But for one that is a dialog of one that floats or covers them.
        let over = |tile: &&Window| {
            let lies_over = |w: &Window| w.restore.is_none() || desktop.floats(w.id) || Some(w.id) == held || covers(w);
            let floats = lineage(desktop, tile.id).any(lies_over);
            floats || desktop.level(tile.id) > Level::Normal || desktop.is_over_panel(tile.id)
        };
        let at = |id| workspace.windows.iter().position(|other| *other == id).unwrap();
        assert!(tiles.iter().filter(|tile| !over(tile)).all(|tile| at(tile.id) < first));
    }
    // A layout that forgets nobody has them all.
    if !free && layout != &Wild as &dyn Layout && !known.left_out.contains(&workspace.id) {
        assert!(here.iter().all(|id| desktop.floats(*id) || leaves.contains(id)), "one has no leaf");
    }
}

/// A tile is named by the edges it lies at.
fn hold_name(name: Tile, rect: Rect, area: Rect) {
    let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
    let (left, right) = (near(rect.x, area.x), near(rect.x + rect.width, area.x + area.width));
    let (top, bottom) = (near(rect.y, area.y), near(rect.y + rect.height, area.y + area.height));
    let is = |names: [Tile; 3]| names.contains(&name);
    assert!(!is([Tile::Left, Tile::TopLeft, Tile::BottomLeft]) || left || !right, "{name:?} at {rect:?}");
    assert!(!is([Tile::Right, Tile::TopRight, Tile::BottomRight]) || right || !left, "{name:?} at {rect:?}");
    assert!(!is([Tile::Top, Tile::TopLeft, Tile::TopRight]) || top || !bottom, "{name:?} at {rect:?}");
    assert!(!is([Tile::Bottom, Tile::BottomLeft, Tile::BottomRight]) || bottom || !top, "{name:?} at {rect:?}");
    let half = [(top && bottom && !right, Tile::Left), (top && bottom && !left, Tile::Right)];
    assert!(half.iter().all(|(there, half)| !there || !(left || right) || name == *half), "{name:?} at {rect:?}");
}

/// Who is over the panel: the family of the fullscreen window that was used last on its workspace.
fn hold_layers(desktop: &Desktop, workspace: &Workspace) {
    let over: Vec<_> = workspace.windows.iter().copied().filter(|id| desktop.is_over_panel(*id)).collect();
    assert!(workspace.windows.ends_with(&over), "over the panel and under a window that is not");
    let lower = |id: &&WindowId| level(desktop, **id) < Level::OverFullscreen;
    assert!(workspace.windows.iter().filter(|id| !lower(id)).all(|id| over.contains(id)));
    let there =
        |window: &&Window| window.workspace == workspace.id && is_shown(desktop, window.id) && lower(&&window.id);
    let used = desktop.used().filter(there).last();
    let game = used.and_then(|window| {
        lineage(desktop, window.id).find(|window| window.state.fullscreen && window.workspace == workspace.id)
    });
    let is_of = |id: &WindowId| game.is_some_and(|game| lineage(desktop, *id).any(|window| window.id == game.id));
    let family: Vec<_> = over.iter().filter(lower).copied().collect();
    let expected: Vec<_> = workspace.windows.iter().filter(lower).copied().filter(is_of).collect();
    assert_eq!(family, expected, "over the panel on {:?}", workspace.id);
}

fn hold(desktop: &Desktop, known: &Known) {
    let rules = &known.rules;
    hold_windows(desktop, &known.windows, known.held);
    if desktop.outputs().count() > 0 {
        hold_places(desktop, rules, known.held);
    }
    let outputs: Vec<OutputId> = desktop.outputs().map(|output| output.id).collect();
    if outputs.is_empty() {
        assert_eq!((desktop.primary_output(), desktop.output_in_use()), (None, None));
        // What waits is as it has to be as soon as there is an output, whichever.
        let mut connected = desktop.clone();
        connected.apply(Command::SetOutputs(vec![Output { id: o(9), ..output(1) }]));
        hold(&connected, known);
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
            hold_tiles(desktop, known, workspace);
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
        let empty = |i: usize| !row[i].windows.iter().any(|id| desktop.window(*id).unwrap().standing.is_listed());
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
                            desktop.window(*id).unwrap().standing.is_listed()
                                && !lineage(desktop, *id).any(|w| w.state.sticky)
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
    assert_eq!(seen.len(), known.windows.len(), "a window is on no output, or on two workspaces");
    if let (Displays::Separate, Count::Fixed(count)) = (rules.displays, rules.count) {
        let count = count.max(1);
        for number in 1..=count {
            let workspace = desktop.numbered(number as usize).unwrap();
            let on = outputs.iter().find(|output| desktop.workspaces(**output).any(|w| w.id == workspace)).copied();
            let mut own = rules.pins.iter().filter(|pin| pin.workspace == number).map(|pin| pin.output);
            assert_eq!(on, own.find(|output| outputs.contains(output)).or(desktop.primary_output()));
        }
        assert_eq!(desktop.numbered(count as usize + 1), None);
    }
    if let Some(focus) = desktop.focus().and_then(|focus| desktop.window(focus)) {
        let asks = |other: &Window| other.modal && other.standing.takes_focus() && other.parent == Some(focus.id);
        assert!(!desktop.all_windows().any(|other| asks(other) && desktop.is_visible(other.id)), "{focus:?}");
        let active = |output: &OutputId| desktop.active_workspace(*output) == Some(focus.workspace);
        assert!(desktop.stays(focus.id) || outputs.iter().any(active));
    }
}

fn meets(a: Rect, b: Rect) -> bool {
    a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height
}

/// Where a window with its own size is that would lie at a place.
fn on_an_output(desktop: &Desktop, window: &Window, place: Rect, held: Option<WindowId>) -> Rect {
    let there = desktop.outputs().any(|output| meets(place, output.rect));
    let leaf = desktop.arrangement(window.workspace).is_some_and(|arrangement| arrangement.contains(window.id));
    let leaf = leaf && held != Some(window.id) && !is_shown(desktop, window.id);
    let waits = window.restore.is_some() || window.over.is_some() || leaf;
    let Some(own) = output_of(desktop, window).filter(|_| !there && !waits) else { return place };
    place.moved_into(own.work_area())
}

/// A window keeps its size and its place in its output. On another one, or when its own has another size, it is inside,
/// and nothing says that it was anywhere else on the way.
fn stay(before: &Desktop, after: &Desktop, command: &Command, held: Option<WindowId>) {
    let holds = if let Command::Hold(window) = command { *window } else { held };
    for is in after.all_windows() {
        let Some(was) = before.window(is.id) else { continue };
        if before.attached_to(is.id).or(after.attached_to(is.id)).is_some() {
            continue;
        }
        match command {
            Command::SetRect { window, .. } | Command::Put { window, .. } if *window == is.id => continue,
            Command::Hold(_) if held == Some(is.id) => continue,
            _ => {}
        }
        let (old, new) = (own(was), own(is));
        if matches!(command, Command::SetSize { window, .. } if *window == is.id) {
            let there = Rect { x: old.x, y: old.y, ..new };
            let waits = held.is_some_and(|held| held == is.id || is.over.is_some_and(|over| over.window == held));
            let is_seen = after.outputs().count() > 0 && is_shown(after, is.id) && !waits;
            assert_eq!(is.workspace, was.workspace);
            let expected = on_an_output(after, is, beside(after, is, there), holds);
            assert!(new == expected || !is_seen && new.size() == there.size(), "{is:?} at {there:?}");
            continue;
        }
        assert_eq!(old.size(), new.size(), "{:?}", is.id);
        // One that gets another parent lies where it lay to the last one.
        let parted = matches!(command, Command::SetParent { window, .. } if *window == is.id);
        let here = |over: Over| {
            let parent = if parted { before.window(over.window) } else { after.window(over.window) };
            parent.filter(|parent| parted || parent.workspace == is.workspace)
        };
        if let Some(over) = was.over.or(is.over) {
            // It goes along with its window, and `hold` has seen that it does.
            match (was.over, is.over) {
                (Some(was), Some(is)) if was.window == is.window => assert!(parted || was == is),
                // One in the hand is where that has it.
                (Some(_), None) if held == Some(is.id) => {}
                (Some(_), None) => {
                    let place = here(over).map_or(old, |parent| {
                        let middle = way(parent, Rect::default());
                        Rect { x: over.at.x - middle.x, y: over.at.y - middle.y, ..old }
                    });
                    let seen = |output: &Output, place: Rect| {
                        if meets(place, output.rect) { place } else { place.moved_into(output.work_area()) }
                    };
                    let expected = match (output_of(before, was), output_of(after, is)) {
                        // It takes its place along to the output of its new parent, or to another one than its window.
                        (Some(from), Some(to)) if from.rect != to.rect && (parted || here(over).is_none()) => {
                            let at = if parted { seen(&from, place) } else { old };
                            let there =
                                Rect { x: at.x - from.rect.x + to.rect.x, y: at.y - from.rect.y + to.rect.y, ..at };
                            there.moved_into(to.work_area())
                        }
                        (_, Some(to)) => seen(&to, place),
                        _ => continue,
                    };
                    assert_eq!(new, expected, "{is:?}");
                }
                _ => {}
            }
            continue;
        }
        // Where nobody sees them, the windows are as on the output that was the primary one.
        let last = before.primary_output().and_then(|id| before.output(id)).cloned();
        let (from, to) = (output_of(before, was), output_of(after, is));
        let seen = to.is_some();
        if let (Some(from), Some(to)) = (from, to.or(last)) {
            let there = Rect { x: old.x + (to.rect.x - from.rect.x), y: old.y + (to.rect.y - from.rect.y), ..old };
            let same = from.rect == to.rect || (from.id == to.id || !seen) && from.rect.size() == to.rect.size();
            let at = |place: Rect| Rect { x: place.x + to.rect.x, y: place.y + to.rect.y, ..place };
            // Where nobody sees it any more, since the output next to its own is gone, it is put back when that one returns.
            let rects =
                |desktop: &Desktop| desktop.outputs().map(|output| (output.id, output.rect)).collect::<Vec<_>>();
            let changed = rects(before) != rects(after);
            let put = |there: Rect, given: Option<Given>| {
                let new = on_an_output(after, is, there, holds);
                let place = Rect { x: there.x - to.rect.x, y: there.y - to.rect.y, ..there };
                let away = (new != there && changed).then_some(Given { place, output: to.id, size: to.rect.size() });
                (new, given.or(away))
            };
            let back = was.given.filter(|given| {
                let meets = |place| after.outputs().any(|output| meets(place, output.rect));
                same && (given.output, given.size) == (to.id, to.rect.size()) && meets(at(given.place))
            });
            if let Some(given) = back {
                assert_eq!((new, is.given), (at(given.place), None), "{:?}", is.id);
            } else if same {
                assert_eq!((new, is.given), put(there, was.given), "{:?}", is.id);
            } else {
                // Never cut down for good, however many displays it was on.
                let place = Rect { x: old.x - from.rect.x, y: old.y - from.rect.y, ..old };
                let given = was.given.unwrap_or(Given { place, output: from.id, size: from.rect.size() });
                let full = at(given.place);
                let is_back = (given.output, given.size) == (to.id, to.rect.size());
                let there = if is_back { full } else { full.moved_into(to.work_area()) };
                assert_eq!((new, is.given), put(there, (!is_back).then_some(given)), "{:?}", is.id);
            }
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
        let beside = |w: &Window| Window { rect: Rect::default(), restore: None, given: None, over: None, ..w.clone() };
        let beside = |desktop: &Desktop| {
            (desktop.window(id).map(beside), desktop.tiled(id), desktop.tile(id), desktop.attached_to(id))
        };
        let place = was.is_some() && beside(before) == beside(after);
        assert_eq!(changes.contains(&Change::Window(id)), is.is_some() && !place, "{id:?}");
        assert_eq!(changes.contains(&Change::Place(id)), place && was != is, "{id:?}");
        assert_eq!(changes.contains(&Change::WindowRemoved(id)), is.is_none());
    }
    let (mut known, mut restacked, mut across) = (BTreeSet::new(), BTreeSet::new(), Vec::new());
    for raw in 1..=4 {
        let on = o(raw);
        let (was, is) = (before.output(on), after.output(on));
        let is_primary = |desktop: &Desktop| desktop.primary_output() == Some(on);
        let dash = before.rules().dash != after.rules().dash;
        let other = was != is || dash || is_primary(before) != is_primary(after);
        assert_eq!(changes.contains(&Change::Output(on)), is.is_some() && other);
        assert_eq!(changes.contains(&Change::OutputRemoved(on)), was.is_some() && is.is_none());
        let old: Vec<_> = before.workspaces(on).collect();
        for (i, workspace) in after.workspaces(on).enumerate() {
            let same = old.get(i).is_some_and(|w| w.id == workspace.id)
                && before.layout(workspace.id) == after.layout(workspace.id)
                && before.called(workspace.id) == after.called(workspace.id)
                && (before.active_workspace(on) == Some(workspace.id))
                    == (after.active_workspace(on) == Some(workspace.id));
            assert_eq!(changes.contains(&Change::Workspace(workspace.id)), !same);
            let was = (1..=4).flat_map(|raw| before.workspaces(o(raw))).find(|w| w.id == workspace.id);
            if let Some(was) = was {
                known.insert(workspace.id);
                // `hold` has compared the last one with what is on top.
                let place = |desktop: &Desktop, id: &WindowId| {
                    (*id, level(desktop, *id), is_shown(desktop, *id), desktop.is_over_panel(*id))
                };
                let was: Vec<_> = was.windows.iter().map(|id| place(before, id)).collect();
                let is: Vec<_> = workspace.windows.iter().map(|id| place(after, id)).collect();
                if was != is {
                    restacked.insert(workspace.id);
                }
                // A window of another output can lie over these.
                let with = |desktop: &Desktop, id: WindowId| {
                    let mut order = desktop.stacked_with(workspace.id, id);
                    order.retain(|id| before.window(*id).is_some() && after.window(*id).is_some());
                    order
                };
                let shared = after.all_windows().filter(|window| before.window(window.id).is_some());
                let orders = shared.map(|window| (window.id, with(before, window.id), with(after, window.id)));
                across.extend(orders.filter(|(_, was, is)| was != is));
            }
        }
    }
    let stacking: Vec<_> =
        changes.iter().filter_map(|change| if let Change::Stacking(id) = change { Some(*id) } else { None }).collect();
    // Whoever draws them has all of them in order again after anything but a window that only moves.
    let is_more = |change: &Change| !matches!(change, Change::Place(_));
    let is_told = across.is_empty() || changes.iter().any(is_more);
    assert!(is_told, "a window of another output is over others or under them now: {across:?} {changes:?}");
    let told: BTreeSet<_> = stacking.iter().copied().filter(|id| known.contains(id)).collect();
    // One alone may stand for that.
    assert!(told == restacked || restacked.is_empty() && stacking.len() == 1, "{told:?} {restacked:?}");
    let focus = (before.focus() != after.focus()).then_some(Change::Focus(after.focus()));
    assert_eq!(changes.iter().find(|change| matches!(change, Change::Focus(_))), focus.as_ref());
}

/// Where everything is that is shown.
fn picture(desktop: &Desktop) -> Vec<(WindowId, Rect)> {
    let shown = desktop.all_windows().filter(|window| is_shown(desktop, window.id));
    shown.map(|window| (window.id, window.rect)).collect()
}

/// Where a window lies when nothing is laid out.
fn alone(desktop: &Desktop, window: &Window) -> Rect {
    let over = window.over.and_then(|over| {
        let parent = desktop.window(over.window)?;
        let output = output_of(desktop, parent)?;
        let place = match parent.state {
            WindowState { fullscreen: true, .. } => output.rect,
            WindowState { maximized: true, .. } => output.work_area(),
            _ => alone(desktop, parent),
        };
        Some((over.at, place.center()))
    });
    over.map_or(own(window), |(at, middle)| Rect {
        x: at.x + middle.x.floor(),
        y: at.y + middle.y.floor(),
        ..own(window)
    })
}

/// Whether a dialog, or one that it is a dialog of, is so far from its window that it is brought back into the picture,
/// or would be if that one had no tile.
fn is_far(desktop: &Desktop, window: &Window) -> bool {
    let Some(output) = output_of(desktop, window) else { return false };
    let far = |window: &Window| {
        let is_back = by_distance(desktop, window).is_some_and(|place| place != own(window));
        window.parent.is_some() && (is_back || !meets(alone(desktop, window), output.rect))
    };
    lineage(desktop, window.id).any(far)
}

/// Whether an arrangement can be from the layout that has it. One that was taken over or came later can be of another
/// kind, or leave out windows, and a layout that hears of something then makes one of its own.
fn is_own(desktop: &Desktop, on: WorkspaceId) -> bool {
    let row = [&Row as &dyn Layout, &Scrolling].contains(&desktop.layout(on).unwrap());
    let strip = matches!(desktop.arrangement(on).unwrap(), Arrangement::Strip(_));
    is_free(desktop, on)
        || row == strip
            && !matches!(desktop.arrangement(on).unwrap(), Arrangement::Free { .. })
            && desktop.order(on).iter().all(|id| desktop.floats(*id) || desktop.arrangement(on).unwrap().contains(*id))
}

/// A window that is away for a while, a workspace that has another layout for a while, and a display that is another one
/// for a while, leave everything as it was.
fn come_back(desktop: &Desktop, held: Option<WindowId>, seed: u64) {
    let mut desktop = desktop.clone();
    desktop.apply(Command::EndPull);
    desktop.apply(Command::EndPress);
    let desktop = &desktop;
    let mut random = Random(seed ^ desktop.all_windows().count() as u64);
    let tiles: Vec<_> = desktop.all_windows().filter(|w| w.restore.is_some() && is_shown(desktop, w.id)).collect();
    let Some(window) = random.pick(&tiles).filter(|_| held.is_none() && desktop.outputs().count() > 0) else { return };
    // One that answers anything does so each time it is asked.
    let rows = || (1..=4).flat_map(|raw| common::row(desktop, raw));
    if rows().any(|on| desktop.layout(on).unwrap() == &Wild as &dyn Layout) {
        return;
    }
    let (id, workspace, state) = (window.id, window.workspace, window.state);
    let far = RefCell::new(BTreeSet::new());
    let note = |desktop: &Desktop| {
        far.borrow_mut().extend(desktop.all_windows().filter(|window| is_far(desktop, window)).map(|window| window.id));
    };
    note(desktop);
    let near = |desktop: &Desktop| {
        let mut picture = picture(desktop);
        picture.retain(|(id, _)| !far.borrow().contains(id));
        picture
    };
    let after = |commands: Vec<Command>| {
        let mut desktop = desktop.clone();
        for command in commands {
            desktop.apply(command);
            note(&desktop);
        }
        desktop
    };

    let moved = Command::SetRect { window: id, rect: random.rect() };
    let back = after(vec![Command::Hold(Some(id)), moved, Command::Hold(None)]);
    assert_eq!(near(&back), near(desktop), "{id:?} was in the hand");

    // The use goes back to it too, or a strip shows the one that has it.
    let away = Command::SetState { window: id, state: WindowState { minimized: true, ..state } };
    let gone = after(vec![away.clone()]);
    let mut back = vec![away, Command::SetState { window: id, state }];
    back.extend(desktop.focus().map(Command::ActivateWindow));
    let back = after(back);
    // One that finds no room again has its layout asked, which makes one of its own of a taken over arrangement.
    let other = !is_own(desktop, workspace) && back.arrangement(workspace) != desktop.arrangement(workspace);
    // A strip goes to the column that gets the use meanwhile, and has no reason to leave it for one that has none.
    let arrangement = desktop.arrangement(workspace).unwrap();
    let place = |desktop: &Desktop| gone.focus().and_then(|id| desktop.window(id)).map(|window| window.rect);
    let went = !arrangement.contains(id) && place(&gone) != place(desktop);
    // One that centres the column in use does so again as it comes back, also where it had been pushed aside meanwhile.
    let placed = |window: &Window| {
        let strip = desktop.strip(workspace)?;
        lineage(desktop, window.id).map(|window| window.id).find(|id| strip.column(*id).is_some())
    };
    let here = |window: &&Window| window.workspace == workspace && is_shown(desktop, window.id);
    let last = desktop.windows().filter(here).filter_map(placed).last();
    let centres = desktop.rules().tiling.follow == Follow::Centre && last == Some(id);
    let is_centred = |back: &Desktop| {
        let at = |strip: &Scroll| strip.column(id).map(|column| ((column.whole.0 + column.whole.1) / 2.).round());
        let ends = |strip: &Scroll| (strip.stops[0], strip.stops[strip.stops.len() - 1]);
        let rests = |strip: &Scroll| at(strip).is_some_and(|at| strip.view == at.max(ends(strip).0).min(ends(strip).1));
        centres && back.strip(workspace).is_some_and(rests)
    };
    let went = matches!(arrangement, Arrangement::Strip(_)) && (went || is_centred(&back));
    assert!(
        other || went || near(&back) == near(desktop),
        "{id:?} was minimized: {:?} {:?}",
        near(&back),
        near(desktop)
    );

    if is_own(desktop, workspace) && !desktop.floats(id) {
        let floats = |floats| Command::SetFloating { window: id, floats };
        let back = after(vec![floats(true), floats(false)]);
        assert!(is_centred(&back) || near(&back) == near(desktop), "{id:?} floated: {:?}", near(&back));
    }

    let (min_size, max_size) = (window.min_size, window.max_size);
    let large = Command::SetLimits { window: id, min_size: Size::new(9000., 9000.), max_size: None };
    let back = after(vec![large, Command::SetLimits { window: id, min_size, max_size }]);
    if is_own(desktop, workspace) {
        assert!(is_centred(&back) || near(&back) == near(desktop), "{id:?} had no room: {:?}", near(&back));
    }

    let layout = |layout| Command::SetLayout { workspace, layout: Some(layout) };
    let own = desktop.layout(workspace).unwrap();
    let others: Vec<_> = [&Free as &'static dyn Layout, &Halves, &Row, &Dwindle, &Scrolling]
        .into_iter()
        .filter(|other| *other != own)
        .collect();
    let mut row: Vec<_> = others.into_iter().map(layout).collect();
    row.push(layout(own));
    let back = after(row);
    assert_eq!(near(&back), near(desktop), "{workspace:?} had other layouts");

    let output = output_of(desktop, window).unwrap();
    let mut other = random.output(output.id);
    other.rect = Rect { width: other.rect.width * 0.7, ..other.rect };
    let small = after(vec![Command::SetOutput(other)]);
    let mut back = small.clone();
    back.apply(Command::SetOutput(output));
    // A dialog whose window had no room there has another way to it now, and one that is not at home already goes to the
    // place that is nearest to its own, wherever it was since.
    let tiles = |back: &Desktop| {
        let lies = |id: WindowId| {
            let (was, small) = (desktop.window(id).unwrap(), small.window(id).unwrap());
            // Nor does one come back that was seen on the edge of the display beside its own only.
            let is_home = output_of(desktop, was).is_some_and(|output| meets(output.rect, was.rect));
            was.over == small.over && was.given.is_none() && is_home
        };
        let mut picture = picture(back);
        // One that is attached is where its window is.
        picture.retain(|(id, _)| std::iter::successors(Some(*id), |id| desktop.attached_to(*id)).all(lies));
        picture
    };
    if rows().all(|on| is_own(desktop, on)) {
        assert_eq!(tiles(&back), tiles(desktop), "another display and back");
    }

    // Nobody sees them, and they hear nothing of it.
    let outputs: Vec<_> = desktop.outputs().cloned().collect();
    if outputs.len() == 1 {
        let unseen = after(vec![Command::SetOutputs(Vec::new())]);
        assert_eq!(picture(&unseen), picture(desktop), "no display");
        let back = after(vec![Command::SetOutputs(Vec::new()), Command::SetOutputs(outputs)]);
        assert_eq!(picture(&back), picture(desktop), "no display and back");
    }
}

/// An answer counts only while all is as its layout was told.
fn too_late(known: &Known, before: &Desktop, command: &Command, changes: &[Change]) {
    let Command::Arrange { workspace: on, question, .. } = command else { return };
    let Some((last, then, rules)) = known.asked.get(on).filter(|_| before.layout(*on).is_some()) else { return };
    let all = |desktop: &Desktop| {
        let arrangement = desktop.arrangement(*on).cloned();
        let leaves = arrangement.iter().flat_map(Arrangement::windows);
        let of = |id: WindowId| {
            let window = desktop.window(id).unwrap();
            (id, window.min_size, window.max_size, !is_shown(desktop, id) || desktop.floats(id))
        };
        let told: Vec<_> = leaves.map(of).collect();
        (desktop.layout(*on).map(|layout| layout.id().to_owned()), arrangement, told)
    };
    let used = |desktop: &Desktop, rules: &Rules| {
        let there = with_room(desktop, rules, *on);
        let shown = desktop.windows().filter(|window| is_shown(desktop, window.id));
        let of = |window: &Window| lineage(desktop, window.id).map(|w| w.id).find(|id| there.contains(id));
        shown.filter_map(of).last()
    };
    let seen = |desktop: &Desktop| desktop.outputs().count() > 0;
    let other_use = || seen(then) && seen(before) && used(then, rules) != used(before, &known.rules);
    if question != last || all(then) != all(before) || other_use() {
        assert_eq!(changes, [], "too late: {command:?}");
    }
}

/// The same place of the pointer gives the same sizes, whichever way it took.
fn pull_again(before: &Desktop, after: &Desktop, command: &Command) {
    if let Command::Pull { window, sides, to } = *command {
        let mut again = after.clone();
        assert_eq!(again.apply(command.clone()), [], "the pointer stands still");
        let mut other = before.clone();
        for (x, y) in [(-900., -900.), (to.x + 311., to.y + 97.), (9000., 9000.), (to.x, to.y)] {
            other.apply(Command::Pull { window, sides, to: Point::new(x, y) });
        }
        assert_eq!(picture(&other), picture(after), "another way of the pointer");
    }
}

/// What a layout that goes on for another one leaves as it is.
fn take_over(before: &Desktop, after: &Desktop, command: &Command) {
    if let Command::TakeOver { workspace, layout } = command {
        assert_eq!(picture(before), picture(after));
        assert_eq!(before.arrangement(*workspace), after.arrangement(*workspace));
        let same = before
            .layout(*workspace)
            .is_some_and(|was| (was == &Free as &dyn Layout) == (*layout == &Free as &dyn Layout));
        assert!(
            !same || after.layout(*workspace) == Some(*layout) || after.layout(*workspace) == before.layout(*workspace)
        );
    }
}

fn run(seeds: std::ops::Range<u64>) {
    for seed in seeds {
        let mut random = Random(seed);
        let mut desktop = Desktop::new();
        let mut known = Known::default();
        let mut said = Vec::new();
        for _ in 0..150 {
            let command = command(&mut random, &desktop, &known.asked);
            let was_held = known.held;
            known.learn(&desktop, &command);
            said.push(command.clone());
            let before = desktop.clone();
            let check = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let mut desktop = before.clone();
                layouts::asked();
                let changes = desktop.apply(command.clone());
                let asked = layouts::asked();
                hold(&desktop, &known);
                told(&before, &desktop, &changes);
                stay(&before, &desktop, &command, was_held);
                take_over(&before, &desktop, &command);
                too_late(&known, &before, &command, &changes);
                pull_again(&before, &desktop, &command);
                if said.len() % 5 == 0 {
                    come_back(&desktop, known.held, seed);
                }
                if let Command::SetOutputs(all) = &command {
                    assert!(desktop.outputs().eq(all));
                    assert!(!before.outputs().eq(all) || changes.is_empty(), "the same outputs again: {changes:?}");
                }
                (desktop, asked)
            }));
            let asked;
            (desktop, asked) = check.unwrap_or_else(|_| {
                let last = &said[said.len().saturating_sub(6)..];
                panic!("seed {seed}, after {} commands, the last {last:?}", said.len())
            });
            known
                .asked
                .extend(asked.into_iter().map(|(on, question)| (on, (question, desktop.clone(), known.rules.clone()))));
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

/// A dialog that is on every workspace leaves its window behind in a strip.
#[test]
fn a_strip_that_is_not_shown_does_not_go_to_the_window_of_a_dialog_that_went_along() {
    let mut desktop = Desktop::new();
    let strip = Tiling { layout: &Scrolling, ..Tiling::default() };
    desktop.apply(Command::SetRules(Rules { count: Count::Fixed(2), tiling: strip, ..Rules::default() }));
    desktop.apply(Command::SetOutputs(vec![output(1)]));
    let [first, second] = desktop.workspaces(o(1)).map(|w| w.id).collect::<Vec<_>>()[..] else { panic!() };
    let mut known = Known::default();
    let state = WindowState { sticky: true, ..WindowState::default() };
    let dialog = NewWindow { parent: Some(w(1)), focus: false, state, ..window(7) };
    let mut goes = |command: Command| {
        known.learn(&desktop, &command);
        desktop.apply(command);
        hold(&desktop, &known);
        let window = desktop.window(w(7)).map(|window| window.workspace);
        (desktop.focus(), window, desktop.strip(first).unwrap().view)
    };
    (1..=6).for_each(|raw| _ = goes(Command::AddWindow(window(raw))));
    let (_, _, end) = goes(Command::AddWindow(dialog));
    assert!(end > 0.);
    assert_eq!(goes(Command::ActivateWorkspace(second)), (Some(w(7)), Some(second), end));
    assert_eq!(goes(Command::ActivateWorkspace(first)), (Some(w(7)), Some(first), 0.), "its window is in the picture");
}
