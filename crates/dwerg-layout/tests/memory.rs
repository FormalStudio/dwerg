//! A desktop that is written down, read again, and gets its windows back.

#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

mod common;

use std::collections::BTreeMap;

use common::{Random, o, output, w, window};
use dwerg_layout::{
    Arrangement, Ask, Change, Command, Count, Desktop, Displays, Dwindle, Edges, Free, Layout, Memory, NewWindow, Node,
    Output, OutputId, Point, Rect, Rules, Scrolling, Side, Size, Spot, Tile, Tiling, WindowId, WindowState,
};

/// What the numbers of windows go up by at a login.
const LOGIN: u32 = 1000;

fn written(desktop: &Desktop) -> Memory {
    let memory = desktop.remember(|_| true);
    serde_json::from_str(&serde_json::to_string(&memory).unwrap()).unwrap()
}

/// The same after a logout and a login with these outputs, before any window is there.
fn login(desktop: &Desktop, outputs: Vec<Output>) -> Desktop {
    let mut next = Desktop::returning(written(desktop)).unwrap();
    next.apply(Command::SetRules(desktop.rules().clone()));
    let changes = next.apply(Command::SetOutputs(outputs.clone()));
    for output in &outputs {
        assert!(changes.contains(&Change::Output(output.id)), "nobody knows of the output yet");
    }
    assert!(!changes.iter().any(|change| matches!(change, Change::Window(_) | Change::Place(_) | Change::Focus(_))));
    assert_eq!((next.all_windows().count(), next.focus()), (0, None));
    next
}

fn back(desktop: &mut Desktop, id: WindowId, size: Size) -> Vec<Change> {
    let window = NewWindow { size, ..window(id.raw() + LOGIN) };
    desktop.apply(Command::ReturnWindow { awaited: id, window })
}

/// All windows come back in this order, each with the size it had.
fn all_back(desktop: &mut Desktop, was: &Desktop, order: &[WindowId]) {
    for id in order {
        let window = was.window(*id).unwrap();
        back(desktop, *id, window.restore.unwrap_or(window.rect).size());
    }
    assert_eq!(desktop.awaited().count(), 0);
}

fn renamed(node: &Node) -> Node {
    match node {
        Node::Window(id) => Node::Window(w(id.raw() + LOGIN)),
        Node::Hole => Node::Hole,
        Node::Split { axis, parts } => {
            Node::Split { axis: *axis, parts: parts.iter().map(|(share, part)| (*share, renamed(part))).collect() }
        }
    }
}

fn all_renamed(arrangement: &Arrangement) -> Arrangement {
    match arrangement {
        Arrangement::Free { groups } => Arrangement::Free { groups: groups.iter().map(renamed).collect() },
        Arrangement::Fill(node) => Arrangement::Fill(renamed(node)),
        Arrangement::Strip(columns) => {
            let mut columns = columns.clone();
            columns.iter_mut().for_each(|column| column.node = renamed(&column.node));
            Arrangement::Strip(columns)
        }
    }
}

/// The same text with its fractions to a millionth, since shares are divided anew.
fn rounded(text: &str) -> String {
    let is_of_number = |c: char| c.is_ascii_digit() || c == '.';
    let mut all = String::new();
    let mut rest = text;
    while let Some(at) = rest.find(is_of_number) {
        let (before, from) = rest.split_at(at);
        let (number, after) = from.split_at(from.find(|c| !is_of_number(c)).unwrap_or(from.len()));
        all.push_str(before);
        match number.parse::<f64>() {
            Ok(value) if number.contains('.') => all.push_str(&format!("{value:.6}")),
            _ => all.push_str(number),
        }
        rest = after;
    }
    all + rest
}

/// Everything a user sees of a desktop, with the numbers that its windows have after a login.
fn seen(desktop: &Desktop, by: u32) -> String {
    use std::fmt::Write;
    let id = |id: WindowId| id.raw() + by;
    let mut all = String::new();
    for output in desktop.outputs() {
        writeln!(all, "output {:?}, workspace {:?}", output.id, desktop.active_workspace(output.id)).unwrap();
        for workspace in desktop.workspaces(output.id) {
            let layout = desktop.layout(workspace.id).unwrap().name();
            writeln!(
                all,
                " {:?} {layout} {:?}",
                workspace.id,
                workspace.windows.iter().map(|w| id(*w)).collect::<Vec<_>>()
            )
            .unwrap();
            let order: Vec<_> = desktop.order(workspace.id).iter().map(|w| id(*w)).collect();
            writeln!(all, " order {order:?} view {:?}", desktop.strip(workspace.id).map(|strip| strip.view)).unwrap();
            let arrangement = desktop.arrangement(workspace.id).unwrap();
            let arrangement = if by == 0 { arrangement.clone() } else { all_renamed(arrangement) };
            writeln!(all, " {arrangement:?}").unwrap();
        }
    }
    let windows: BTreeMap<_, _> = desktop.all_windows().map(|window| (id(window.id), window)).collect();
    for (id, window) in windows {
        // The tile that a minimized one had is found anew when it is seen again.
        let (rect, restore) = match window.state.minimized {
            true => (window.restore.unwrap_or(window.rect), None),
            false => (window.rect, window.restore),
        };
        writeln!(all, "{id} {rect:?} {restore:?} {:?} {:?}", window.given, window.state).unwrap();
    }
    writeln!(all, "focus {:?} on {:?}", desktop.focus().map(id), desktop.output_in_use()).unwrap();
    rounded(&all)
}

fn tiled(layout: &'static dyn Layout) -> Rules {
    Rules {
        displays: Displays::Separate,
        tiling: Tiling { layout, gap: 8., outer_gap: 8., ..Tiling::default() },
        ..Rules::default()
    }
}

/// Ten windows on two outputs, two workspaces of each.
fn ten(rules: Rules) -> Desktop {
    let mut desktop = common::desktop(2, rules);
    for id in 1..=10 {
        let on = o(1 + id % 2);
        let row: Vec<_> = desktop.workspaces(on).map(|w| w.id).collect();
        let workspace = Some(row[(id as usize / 4).min(row.len() - 1)]);
        let place = desktop.is_free(row[0]).then(|| Point::new(f64::from(1920 * (id % 2) + 40 * id), 100.));
        let size = Size::new(500. + f64::from(id), 400.);
        desktop.apply(Command::AddWindow(NewWindow { workspace, place, size, ..window(id) }));
    }
    desktop
}

#[test]
fn ten_windows_come_back_in_any_order_to_what_they_left() {
    for layout in [&Free as &dyn Layout, &Dwindle, &Scrolling] {
        let desktop = ten(tiled(layout));
        for seed in 0..20 {
            let mut ids: Vec<_> = desktop.all_windows().map(|window| window.id).collect();
            let mut random = Random(seed);
            for at in (1..ids.len()).rev() {
                ids.swap(at, random.below(at as u32 + 1) as usize);
            }
            let mut next = login(&desktop, vec![output(1), output(2)]);
            all_back(&mut next, &desktop, &ids);
            assert_eq!(seen(&next, 0), seen(&desktop, LOGIN), "{} in the order {ids:?}", layout.name());
        }
    }
}

#[test]
fn a_window_whose_output_is_gone_has_its_home_and_returns_with_it() {
    for layout in [&Free as &dyn Layout, &Dwindle, &Scrolling] {
        let desktop = ten(tiled(layout));
        let ids: Vec<_> = desktop.all_windows().map(|window| window.id).collect();
        let mut next = login(&desktop, vec![output(1)]);
        all_back(&mut next, &desktop, &ids);
        assert_eq!(next.all_windows().count(), 10);
        next.apply(Command::SetOutputs(vec![output(1), output(2)]));
        let on = |desktop: &Desktop, id: WindowId| {
            let window = desktop.window(id).unwrap();
            let output = desktop.outputs().find(|o| desktop.workspaces(o.id).any(|w| w.id == window.workspace));
            (output.unwrap().id, window.workspace, window.rect)
        };
        for id in ids {
            assert_eq!(on(&next, w(id.raw() + LOGIN)), on(&desktop, id), "{} of {}", id.raw(), layout.name());
        }
    }
}

#[test]
fn a_home_that_was_away_at_the_logout_is_still_one() {
    let mut desktop = ten(tiled(&Free));
    let was = seen(&desktop, LOGIN);
    let ids: Vec<_> = desktop.all_windows().map(|window| window.id).collect();
    desktop.apply(Command::SetOutputs(vec![output(1)]));
    assert!(written(&desktop).outputs().contains(&o(2)), "its number has to stay the same");
    let mut next = login(&desktop, vec![output(1)]);
    all_back(&mut next, &desktop, &ids);
    next.apply(Command::SetOutputs(vec![output(1), output(2)]));
    let places = |all: &str| all.lines().filter(|line| line.starts_with("10")).map(str::to_owned).collect::<Vec<_>>();
    assert_eq!(places(&seen(&next, 0)), places(&was));
}

#[test]
fn only_a_window_that_is_waited_for_is_let_go_of() {
    let desktop = ten(tiled(&Dwindle));
    let mut next = login(&desktop, vec![output(1), output(2)]);
    back(&mut next, w(2), Size::new(500., 400.));
    let there: Vec<_> = next.windows().map(|window| window.id).collect();
    let was = seen(&next, 0);
    for id in &there {
        assert_eq!(next.apply(Command::LetGo(*id)), []);
    }
    assert_eq!((there.len(), next.awaited().count(), seen(&next, 0)), (1, 9, was));
}

#[test]
fn a_window_that_never_comes_leaves_nothing() {
    let desktop = ten(tiled(&Dwindle));
    let mut next = login(&desktop, vec![output(1), output(2)]);
    back(&mut next, w(2), Size::new(500., 400.));
    let late: Vec<_> = next.awaited().map(|window| window.id).collect();
    assert_eq!(late.len(), 9);
    for id in late {
        next.apply(Command::LetGo(id));
    }
    assert_eq!((next.awaited().count(), next.all_windows().count(), next.windows().count()), (0, 1, 1));
    let mut closed = desktop.clone();
    let others: Vec<_> = desktop.all_windows().map(|window| window.id).filter(|id| *id != w(2)).collect();
    others.into_iter().for_each(|id| drop(closed.apply(Command::RemoveWindow(id))));
    for on in [o(1), o(2)] {
        let count = |desktop: &Desktop| desktop.workspaces(on).count();
        assert_eq!(count(&next), count(&closed), "a workspace was kept for somebody on {on:?}");
    }
    let window = next.window(w(2 + LOGIN)).unwrap();
    let room = next.work_area(o(1)).unwrap();
    assert_eq!((window.rect.width, window.rect.height), (room.width - 16., room.height - 16.));
    // Late, and so as any other.
    back(&mut next, w(4), Size::new(500., 400.));
    assert_eq!(next.all_windows().count(), 2);
}

#[test]
fn a_new_window_has_the_focus_over_those_that_come_back() {
    let desktop = ten(tiled(&Free));
    let mut next = login(&desktop, vec![output(1), output(2)]);
    next.apply(Command::AddWindow(window(5000)));
    let ids: Vec<_> = desktop.all_windows().map(|window| window.id).collect();
    all_back(&mut next, &desktop, &ids);
    assert_eq!(next.focus(), Some(w(5000)));
    assert_eq!(next.used().last().map(|window| window.id), Some(w(5000)));
}

#[test]
fn it_goes_on_without_any_output_at_first() {
    let desktop = ten(tiled(&Dwindle));
    let mut next = Desktop::returning(written(&desktop)).unwrap();
    next.apply(Command::SetRules(desktop.rules().clone()));
    let ids: Vec<_> = desktop.all_windows().map(|window| window.id).collect();
    for id in &ids[..5] {
        back(&mut next, *id, Size::new(500., 400.));
    }
    assert_eq!((next.outputs().count(), next.all_windows().count()), (0, 5));
    next.apply(Command::SetOutputs(vec![output(1), output(2)]));
    all_back(&mut next, &desktop, &ids[5..]);
    for id in ids {
        assert_eq!(next.window(w(id.raw() + LOGIN)).unwrap().rect, desktop.window(id).unwrap().rect, "{id:?}");
    }
}

#[test]
fn what_is_written_twice_is_the_same() {
    let desktop = ten(tiled(&Scrolling));
    let first = written(&desktop);
    let waiting = login(&desktop, vec![output(1), output(2)]);
    assert_eq!(written(&waiting), first, "a login that ends before any window came loses nothing");
    assert_eq!(written(&Desktop::returning(first.clone()).unwrap()), first);
}

#[test]
fn outputs_can_have_other_numbers() {
    let desktop = ten(tiled(&Dwindle));
    let mut memory = written(&desktop);
    memory.renumber(|id| if id == o(1) { o(2) } else { o(1) });
    let mut next = Desktop::returning(memory).unwrap();
    next.apply(Command::SetRules(desktop.rules().clone()));
    let [left, right] = [output(1), output(2)];
    next.apply(Command::SetOutputs(vec![Output { id: o(2), ..left }, Output { id: o(1), ..right }]));
    let ids: Vec<_> = desktop.all_windows().map(|window| window.id).collect();
    all_back(&mut next, &desktop, &ids);
    for id in ids {
        assert_eq!(next.window(w(id.raw() + LOGIN)).unwrap().rect, desktop.window(id).unwrap().rect, "{id:?}");
    }
}

#[test]
fn a_dialog_and_one_that_is_not_kept_are_not_waited_for() {
    let mut desktop = common::desktop(1, Rules::default());
    desktop.apply(Command::AddWindow(window(1)));
    desktop.apply(Command::AddWindow(NewWindow { parent: Some(w(1)), ..window(2) }));
    desktop.apply(Command::AddWindow(window(3)));
    assert_eq!(desktop.remember(|id| id != w(3)).windows().collect::<Vec<_>>(), [w(1)]);
}

#[test]
fn a_memory_that_contradicts_itself_is_not_taken() {
    let desktop = ten(tiled(&Dwindle));
    let good = serde_json::to_value(desktop.remember(|_| true)).unwrap();
    let is_taken = |value: &serde_json::Value| {
        serde_json::from_value::<Memory>(value.clone()).ok().and_then(Desktop::returning).is_some()
    };
    assert!(is_taken(&good));
    for (at, value) in [
        ("/outputs", serde_json::json!([])),
        ("/raised", serde_json::json!([1, 1, 2])),
        ("/history/0", 77.into()),
        ("/windows/0/workspace", 77.into()),
        ("/windows/0/id", 2.into()),
        ("/windows/0/rect/x", serde_json::Value::Null),
        ("/current", 9.into()),
        ("/next_workspace", 1.into()),
        ("/opened", u32::MAX.into()),
        ("/outputs/0/1", 77.into()),
        ("/laid/0/1/now/arrangement/Fill", serde_json::json!([{ "split": ["Vertical", [0.5, 0.5]] }, "hole"])),
    ] {
        let mut bad = good.clone();
        *bad.pointer_mut(at).unwrap_or_else(|| panic!("no {at} in {good}")) = value;
        assert!(!is_taken(&bad), "{at}");
    }
}

/// Also not the size that one which is maximized goes back to, or that it has on an output that is away.
#[test]
fn no_window_comes_back_larger_than_its_output() {
    let mut desktop = common::desktop(2, tiled(&Free));
    desktop.apply(Command::AddWindow(NewWindow { output: Some(o(1)), ..window(1) }));
    let state = WindowState { maximized: true, ..WindowState::default() };
    desktop.apply(Command::AddWindow(NewWindow { output: Some(o(1)), state, ..window(2) }));
    desktop.apply(Command::AddWindow(NewWindow { output: Some(o(2)), ..window(3) }));
    desktop.apply(Command::SetOutputs(vec![output(1)]));
    let mut saved = serde_json::to_value(desktop.remember(|_| true)).unwrap();
    let huge = serde_json::json!({ "x": i32::MIN, "y": i32::MIN, "width": i32::MAX, "height": i32::MAX });
    let mut away = 0;
    for window in saved["windows"].as_array_mut().unwrap() {
        window["rect"] = huge.clone();
        if !window["given"].is_null() {
            window["given"]["place"] = huge.clone();
            away += 1;
        }
    }
    assert_eq!(away, 1);
    let mut next = Desktop::returning(serde_json::from_value(saved.clone()).unwrap()).unwrap();
    next.apply(Command::SetOutputs(vec![output(1), output(2)]));
    assert_eq!(next.awaited().count(), 3);
    for window in next.awaited() {
        let own = window.restore.unwrap_or(window.rect);
        assert!(own.width <= 1920. && own.height <= 1080., "{own:?}");
    }
    saved["outputs"][0][0]["rect"]["width"] = i32::MAX.into();
    assert!(Desktop::returning(serde_json::from_value(saved).unwrap()).is_none());
}

/// Many windows in one tree are deeper than a reader of files goes.
#[test]
fn a_deep_tree_is_read() {
    let mut desktop = common::desktop(1, tiled(&Dwindle));
    let huge = Output { rect: Rect::new(0., 0., 60_000., 60_000.), ..output(1) };
    desktop.apply(Command::SetOutputs(vec![huge.clone()]));
    for id in 1..=80 {
        desktop.apply(Command::AddWindow(window(id)));
    }
    let ids: Vec<_> = desktop.all_windows().map(|window| window.id).collect();
    let mut next = login(&desktop, vec![huge]);
    all_back(&mut next, &desktop, &ids);
    assert_eq!(seen(&next, 0), seen(&desktop, LOGIN));
}

fn command(random: &mut Random, desktop: &Desktop, new: u32) -> Command {
    let all: Vec<_> = desktop.all_windows().map(|window| window.id).collect();
    let id = random.pick(&all).unwrap_or(w(new));
    let outputs: Vec<OutputId> = desktop.outputs().map(|output| output.id).collect();
    let on = random.pick(&outputs).unwrap_or(o(1));
    let row: Vec<_> = desktop.workspaces(on).map(|w| w.id).collect();
    let workspace = random.pick(&row).unwrap();
    let side = random.pick(&[Side::Left, Side::Right, Side::Top, Side::Bottom]).unwrap();
    let mut part = |end: u32| f64::from(random.below(end));
    let rect = Rect::new(part(3400), part(900) + 32., 300. + part(900), 200. + part(600));
    match random.below(16) {
        0..=3 => Command::AddWindow(NewWindow {
            size: rect.size(),
            output: Some(on),
            workspace: random.one_in(3).then_some(workspace),
            state: WindowState { maximized: random.one_in(6), ..WindowState::default() },
            ..window(new)
        }),
        4 => Command::RemoveWindow(id),
        5 => Command::ActivateWindow(id),
        6 => Command::ActivateWorkspace(workspace),
        7 => Command::MoveToWorkspace { window: id, workspace },
        8 => Command::SetRect { window: id, rect },
        9 => Command::Put {
            window: id,
            on: workspace,
            spot: Spot::Edge(random.pick(&[Tile::Left, Tile::TopRight]).unwrap()),
        },
        10 => {
            Command::Ask { window: id, ask: random.pick(&[Ask::Move(side), Ask::Column(side), Ask::NextSize]).unwrap() }
        }
        11 => Command::SetLayout { workspace, layout: random.pick(&[&Free as &dyn Layout, &Dwindle, &Scrolling]) },
        12 => Command::SetFloating { window: id, floats: random.one_in(2) },
        13 => Command::SetState {
            window: id,
            state: WindowState {
                minimized: random.one_in(3),
                fullscreen: random.one_in(4),
                maximized: random.one_in(4),
                ..WindowState::default()
            },
        },
        14 => Command::Pull {
            window: id,
            sides: Edges { right: true, ..Edges::default() },
            to: Point::new(rect.x, rect.y),
        },
        _ => Command::EndPull,
    }
}

/// Whatever was done, all that is seen after the windows are back is what was seen at the logout.
#[test]
fn any_desktop_comes_back() {
    for seed in 0..400 {
        let mut random = Random(seed);
        let rules = Rules {
            count: if random.one_in(3) { Count::Fixed(4) } else { Count::Dynamic },
            displays: random.pick(&[Displays::Primary, Displays::Together, Displays::Separate]).unwrap(),
            ..tiled(random.pick(&[&Free as &dyn Layout, &Dwindle, &Scrolling]).unwrap())
        };
        let mut desktop = common::desktop(2, rules);
        for step in 1..=60 {
            let command = command(&mut random, &desktop, step);
            desktop.apply(command);
        }
        desktop.apply(Command::EndPull);
        let mut ids: Vec<_> = desktop.all_windows().map(|window| window.id).collect();
        for at in (1..ids.len()).rev() {
            ids.swap(at, random.below(at as u32 + 1) as usize);
        }
        let mut next = login(&desktop, vec![output(1), output(2)]);
        all_back(&mut next, &desktop, &ids);
        assert_eq!(seen(&next, 0), seen(&desktop, LOGIN), "seed {seed}, in the order {ids:?}");
        let hidden: Vec<_> = desktop.all_windows().filter(|w| w.state.minimized).map(|window| window.id).collect();
        for id in hidden {
            desktop.apply(Command::ActivateWindow(id));
            next.apply(Command::ActivateWindow(w(id.raw() + LOGIN)));
            assert_eq!(seen(&next, 0), seen(&desktop, LOGIN), "seed {seed}, with {id:?} seen again");
        }
    }
}
