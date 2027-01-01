//! What the window model does, command by command.

#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

mod common;

use std::time::Duration;

use common::{connect, desktop, o, output, row, rules, shape, w, window};
use dwerg_anim::{Curve, Motion, Style, Time, Tracker, TrackerConfig};
use dwerg_layout::{
    Change, Command, Count, Desktop, Displays, Edges, Insets, Level, NewWindow, Output, Picker, Pin, Point, Rect,
    Rules, Size, Spot, Standing, Tile, Tiling, View, WindowId, WindowState,
};

fn open(desktop: &mut Desktop, raw: u32) {
    desktop.apply(Command::AddWindow(window(raw)));
}

fn go(desktop: &mut Desktop, output: u32, index: usize) -> Vec<Change> {
    let workspace = row(desktop, output)[index];
    desktop.apply(Command::ActivateWorkspace(workspace))
}

fn state(desktop: &mut Desktop, raw: u32, state: WindowState) -> Vec<Change> {
    desktop.apply(Command::SetState { window: w(raw), state })
}

fn rect(desktop: &Desktop, raw: u32) -> Rect {
    desktop.window(w(raw)).unwrap().rect
}

#[test]
fn dynamic_workspaces_come_and_go_with_their_windows() {
    let mut desktop = desktop(1, Rules::default());
    assert_eq!(shape(&desktop, 1), "[]|");
    open(&mut desktop, 1);
    assert_eq!(shape(&desktop, 1), "[1]|");
    go(&mut desktop, 1, 1);
    open(&mut desktop, 2);
    assert_eq!(shape(&desktop, 1), "1|[2]|");
    go(&mut desktop, 1, 2);
    open(&mut desktop, 3);
    go(&mut desktop, 1, 1);
    let middle = row(&desktop, 1)[1];
    desktop.apply(Command::RemoveWindow(w(2)));
    // The active one stays while it is empty.
    assert_eq!(shape(&desktop, 1), "1|[]|3|");
    let changes = go(&mut desktop, 1, 2);
    assert_eq!(shape(&desktop, 1), "1|[3]|");
    assert!(changes.contains(&Change::WorkspaceRemoved(middle)));
}

#[test]
fn a_window_can_be_put_between_two_workspaces() {
    let mut desktop = desktop(1, Rules::default());
    open(&mut desktop, 1);
    open(&mut desktop, 2);
    let first = row(&desktop, 1)[0];
    desktop.apply(Command::MoveToNewWorkspace { window: w(1), before: first });
    assert_eq!(shape(&desktop, 1), "1|[2]|");
    desktop.apply(Command::SetRules(rules(Count::Fixed(3), Displays::Primary)));
    assert!(desktop.apply(Command::MoveToNewWorkspace { window: w(2), before: first }).is_empty());
}

#[test]
fn a_fixed_count_stays_and_fewer_workspaces_keep_the_windows() {
    let mut desktop = desktop(1, rules(Count::Fixed(4), Displays::Primary));
    open(&mut desktop, 1);
    go(&mut desktop, 1, 3);
    open(&mut desktop, 2);
    assert_eq!(shape(&desktop, 1), "1|||[2]");
    desktop.apply(Command::SetRules(rules(Count::Fixed(2), Displays::Primary)));
    assert_eq!(shape(&desktop, 1), "1|[2]");
    desktop.apply(Command::SetRules(Rules::default()));
    assert_eq!(shape(&desktop, 1), "1|[2]|");
}

#[test]
fn on_the_primary_output_only_the_others_keep_their_windows() {
    let mut desktop = desktop(2, Rules::default());
    open(&mut desktop, 1);
    desktop.apply(Command::AddWindow(NewWindow { output: Some(o(2)), ..window(2) }));
    go(&mut desktop, 1, 1);
    assert_eq!((shape(&desktop, 1), shape(&desktop, 2)), ("1|[]".into(), "[2]".into()));
    assert_eq!(desktop.focus(), None);
    // Unplugged, its window is on the workspace that is shown, inside of the output.
    connect(&mut desktop, &[1]);
    assert_eq!(shape(&desktop, 1), "1|[2]|");
    assert_eq!(rect(&desktop, 2), Rect::new(560., 256., 800., 600.));
}

#[test]
fn another_primary_output_gets_the_workspaces() {
    let mut desktop = desktop(1, Rules::default());
    open(&mut desktop, 1);
    go(&mut desktop, 1, 1);
    open(&mut desktop, 2);
    connect(&mut desktop, &[1, 2]);
    desktop.apply(Command::SetRules(Rules { primary: Some(o(2)), ..Rules::default() }));
    assert_eq!((shape(&desktop, 1), shape(&desktop, 2)), ("[]".into(), "1|[2]|".into()));
    assert_eq!((desktop.primary_output(), desktop.output_in_use()), (Some(o(2)), Some(o(2))));
    connect(&mut desktop, &[1]);
    assert_eq!(shape(&desktop, 1), "1|[2]|");
}

#[test]
fn together_all_outputs_switch_in_step() {
    let mut desktop = desktop(2, rules(Count::Dynamic, Displays::Together));
    desktop.apply(Command::AddWindow(NewWindow { output: Some(o(2)), ..window(1) }));
    assert_eq!((shape(&desktop, 1), shape(&desktop, 2)), ("[]|".into(), "[1]|".into()));
    go(&mut desktop, 1, 1);
    open(&mut desktop, 2);
    assert_eq!((shape(&desktop, 1), shape(&desktop, 2)), ("|[2]|".into(), "1|[]|".into()));
    for output in [1, 2] {
        let occupied: Vec<_> = row(&desktop, output).into_iter().map(|id| desktop.occupied(id)).collect();
        assert_eq!(occupied, [true, true, false]);
    }
    // The focus goes to the other output with the switch, because that is where the window is.
    go(&mut desktop, 1, 0);
    assert_eq!(desktop.focus(), Some(w(1)));
    assert_eq!(shape(&desktop, 2), "[1]||");
    connect(&mut desktop, &[1]);
    assert_eq!(shape(&desktop, 1), "[1]|2|");
}

/// The owner's setup: nine workspaces, 4 and 8 on the built-in panel, the rest on the monitor.
fn pinned(panel: u32, monitor: u32) -> Rules {
    let pins = [4, 8].map(|workspace| Pin { workspace, output: o(panel) }).to_vec();
    Rules { count: Count::Fixed(9), displays: Displays::Separate, primary: Some(o(monitor)), pins, ..Rules::default() }
}

#[test]
fn pins_are_soft() {
    let mut desktop = desktop(2, pinned(1, 2));
    assert_eq!((row(&desktop, 1).len(), row(&desktop, 2).len()), (2, 7));
    let numbers: Vec<_> = (1..=9).map(|number| desktop.numbered(number).unwrap()).collect();
    assert_eq!(row(&desktop, 1), [numbers[3], numbers[7]]);
    for (raw, number) in [(1, 1), (2, 4), (3, 8), (4, 9)] {
        desktop.apply(Command::ActivateWorkspace(numbers[number - 1]));
        open(&mut desktop, raw);
    }
    // Each output switches by itself, and a number leads to its output.
    assert_eq!((shape(&desktop, 1), shape(&desktop, 2)), ("2|[3]".into(), "1||||||[4]".into()));
    desktop.apply(Command::ActivateWorkspace(numbers[3]));
    assert_eq!((desktop.output_in_use(), desktop.focus()), (Some(o(1)), Some(w(2))));

    // The laptop alone has all nine, in their order.
    connect(&mut desktop, &[1]);
    assert_eq!(row(&desktop, 1), numbers);
    assert_eq!(shape(&desktop, 1), "1|||[2]||||3|4");
    connect(&mut desktop, &[1, 2]);
    assert_eq!((shape(&desktop, 1), shape(&desktop, 2)), ("[2]|3".into(), "1||||||[4]".into()));
    assert_eq!(rect(&desktop, 4).x, 1920. + 560.);
    assert!((1..=9).all(|number| desktop.numbered(number) == Some(numbers[number - 1])));
}

#[test]
fn of_several_pins_the_first_whose_output_is_there_counts() {
    let pins = [3, 2].map(|output| Pin { workspace: 2, output: o(output) }).to_vec();
    let mut desktop = desktop(3, Rules { pins, ..rules(Count::Fixed(2), Displays::Separate) });
    let second = desktop.numbered(2).unwrap();
    for (outputs, on) in [(&[1, 2, 3][..], 3), (&[1, 2], 2), (&[1], 1), (&[1, 3], 3)] {
        connect(&mut desktop, outputs);
        assert!(row(&desktop, on).contains(&second), "{outputs:?}");
    }
}

#[test]
fn a_rule_calls_a_workspace_by_its_key_where_each_number_is_there_once() {
    let mut desktop = desktop(2, pinned(1, 2));
    let called =
        |desktop: &Desktop, output| row(desktop, output).iter().map(|id| desktop.called(*id)).collect::<Vec<_>>();
    assert_eq!(called(&desktop, 1), [Some(4), Some(8)]);
    // One that is only there for an output without any has no number, and says so when it had one.
    let changes = desktop.apply(Command::SetRules(rules(Count::Fixed(3), Displays::Primary)));
    let on = row(&desktop, 2)[0];
    assert!(changes.contains(&Change::Workspace(on)));
    assert_eq!((called(&desktop, 1), called(&desktop, 2)), (vec![Some(1), Some(2), Some(3)], vec![Some(1)]));
    let changes = desktop.apply(Command::SetRules(rules(Count::Fixed(3), Displays::Separate)));
    assert_eq!((called(&desktop, 1), called(&desktop, 2)), (vec![Some(1), Some(2), Some(3)], vec![None]));
    assert!(changes.contains(&Change::Workspace(on)));
}

#[test]
fn an_output_without_a_numbered_workspace_has_one_more() {
    let mut desktop = desktop(2, rules(Count::Fixed(3), Displays::Separate));
    assert_eq!((shape(&desktop, 1), shape(&desktop, 2)), ("[]||".into(), "[]".into()));
    assert_eq!(desktop.numbered(4), None);
    desktop.apply(Command::AddWindow(NewWindow { output: Some(o(2)), ..window(1) }));
    let pins = vec![Pin { workspace: 3, output: o(2) }];
    desktop.apply(Command::SetRules(Rules { pins, ..rules(Count::Fixed(3), Displays::Separate) }));
    assert_eq!((shape(&desktop, 1), shape(&desktop, 2)), ("[]|".into(), "[1]".into()));
}

#[test]
fn windows_wait_while_no_output_is_connected() {
    let mut desktop = Desktop::new();
    open(&mut desktop, 1);
    assert_eq!((desktop.outputs().count(), desktop.output_in_use()), (0, None));
    connect(&mut desktop, &[1]);
    assert_eq!(shape(&desktop, 1), "[1]|");
    go(&mut desktop, 1, 1);
    open(&mut desktop, 2);
    let before = (rect(&desktop, 1), rect(&desktop, 2));
    assert!(connect(&mut desktop, &[]).contains(&Change::OutputRemoved(o(1))));
    desktop.apply(Command::SetOutputs(vec![Output { id: o(2), ..output(1) }]));
    assert_eq!((shape(&desktop, 2), desktop.focus()), ("1|[2]|".into(), Some(w(2))));
    assert_eq!((rect(&desktop, 1), rect(&desktop, 2)), before);
}

#[test]
fn the_focus_goes_back_the_way_it_came() {
    let mut desktop = desktop(1, Rules::default());
    (1..=3).for_each(|raw| open(&mut desktop, raw));
    desktop.apply(Command::ActivateWindow(w(1)));
    let order = |desktop: &Desktop| desktop.windows().map(|w| w.id.raw()).collect::<Vec<_>>();
    assert_eq!(order(&desktop), [2, 3, 1]);
    assert_eq!(desktop.apply(Command::RemoveWindow(w(1))).last(), Some(&Change::Focus(Some(w(3)))));
    state(&mut desktop, 3, WindowState { minimized: true, ..Default::default() });
    assert_eq!((desktop.focus(), order(&desktop)), (Some(w(2)), vec![3, 2]));
    // A window that may not take the focus does not get it, not even as the only one.
    let next = row(&desktop, 1)[1];
    desktop.apply(Command::ActivateWorkspace(next));
    desktop.apply(Command::AddWindow(NewWindow { focus: false, ..window(4) }));
    assert_eq!((desktop.focus(), order(&desktop)), (None, vec![3, 4, 2]));
    // Activating a window goes where it is and shows it.
    desktop.apply(Command::ActivateWindow(w(3)));
    assert!(!desktop.window(w(3)).unwrap().state.minimized);
    assert_eq!((desktop.focus(), shape(&desktop, 1)), (Some(w(3)), "[2 3]|4|".into()));
}

#[test]
fn a_window_in_the_hand_is_on_the_workspace_that_the_user_goes_to() {
    let mut desktop = desktop(1, Rules::default());
    (1..=2).for_each(|raw| open(&mut desktop, raw));
    desktop.apply(Command::AddWindow(NewWindow { parent: Some(w(2)), ..window(3) }));
    go(&mut desktop, 1, 1);
    open(&mut desktop, 4);
    go(&mut desktop, 1, 0);
    desktop.apply(Command::ActivateWindow(w(2)));
    desktop.apply(Command::Hold(Some(w(2))));
    go(&mut desktop, 1, 1);
    let seen = |desktop: &Desktop| (1..=4).filter(|raw| desktop.is_visible(w(*raw))).collect::<Vec<_>>();
    assert_eq!((seen(&desktop), desktop.focus()), (vec![2, 3, 4], Some(w(2))));
    let there = |desktop: &Desktop| desktop.placement(o(1), View::Desktop).windows;
    assert!(there(&desktop).contains(&(w(2), rect(&desktop, 2))));
    // Given back it is where it was, and out of sight.
    let mut back = desktop.clone();
    back.apply(Command::Hold(None));
    assert_eq!((seen(&back), back.focus(), shape(&back, 1)), (vec![4], Some(w(4)), "1 2 3|[4]|".into()));
    let on = row(&desktop, 1)[1];
    desktop.apply(Command::Put { window: w(2), on, spot: Spot::Own });
    assert_eq!((seen(&desktop), desktop.focus()), (vec![2, 3, 4], Some(w(2))));
}

#[test]
fn a_window_that_may_not_take_the_focus_opens_behind_the_one_that_has_it() {
    let mut desktop = desktop(1, Rules::default());
    open(&mut desktop, 1);
    open(&mut desktop, 2);
    desktop.apply(Command::AddWindow(NewWindow { focus: false, ..window(3) }));
    assert_eq!((shape(&desktop, 1), desktop.focus()), ("[1 3 2]|".into(), Some(w(2))));
}

#[test]
fn a_modal_dialog_is_used_in_place_of_its_window_and_stays_in_the_middle_of_it() {
    let mut desktop = desktop(1, Rules::default());
    let [first, dialog, other, second] = [1, 2, 3, 4].map(w);
    desktop.apply(Command::AddWindow(NewWindow { size: Size::new(600., 400.), ..window(1) }));
    let small = NewWindow { parent: Some(first), size: Size::new(200., 100.), ..window(2) };
    desktop.apply(Command::AddWindow(NewWindow { modal: true, ..small.clone() }));
    desktop.apply(Command::AddWindow(window(3)));
    let middle = |desktop: &Desktop, id| desktop.window(id).unwrap().rect.center();
    desktop.apply(Command::ActivateWindow(first));
    assert_eq!(desktop.focus(), Some(dialog));
    // Both go where the window goes, also in the hand.
    let rect = Rect::new(100., 60., 600., 400.);
    desktop.apply(Command::Hold(Some(first)));
    desktop.apply(Command::SetRect { window: first, rect });
    assert_eq!((middle(&desktop, first), middle(&desktop, dialog)), (rect.center(), rect.center()));
    let on = desktop.window(first).unwrap().workspace;
    desktop.apply(Command::Put { window: first, on, spot: Spot::Own });
    desktop.apply(Command::SetSize { window: dialog, size: Size::new(300., 200.) });
    assert_eq!(middle(&desktop, dialog), rect.center());
    desktop.apply(Command::SetRect { window: dialog, rect: Rect::new(0., 0., 300., 200.) });
    assert_eq!(middle(&desktop, dialog), rect.center());

    // A dialog of the dialog comes before that.
    desktop.apply(Command::AddWindow(NewWindow { id: second, parent: Some(dialog), focus: false, ..small }));
    assert_eq!(desktop.focus(), Some(dialog));
    desktop.apply(Command::SetModal { window: second, modal: true });
    assert_eq!(desktop.focus(), Some(second));
    desktop.apply(Command::ActivateWindow(other));
    desktop.apply(Command::Focus(Some(first)));
    assert_eq!(desktop.focus(), Some(second));
    desktop.apply(Command::RemoveWindow(second));
    assert_eq!(desktop.focus(), Some(dialog));

    // One that is not attached goes its own way, and is still answered first.
    desktop.apply(Command::SetRules(Rules { detached: true, ..Rules::default() }));
    desktop.apply(Command::SetRect { window: dialog, rect: Rect::new(20., 40., 300., 200.) });
    assert_eq!(desktop.window(dialog).unwrap().rect, Rect::new(20., 40., 300., 200.));
    desktop.apply(Command::ActivateWindow(first));
    assert_eq!(desktop.focus(), Some(dialog));
    desktop.apply(Command::SetModal { window: dialog, modal: false });
    desktop.apply(Command::ActivateWindow(first));
    assert_eq!(desktop.focus(), Some(first));
}

#[test]
fn a_window_and_its_attached_dialogs_are_one_preview() {
    let mut desktop = desktop(1, Rules::default());
    let sized = |raw, width, height| NewWindow { size: Size::new(width, height), ..window(raw) };
    desktop.apply(Command::AddWindow(sized(1, 300., 200.)));
    desktop.apply(Command::AddWindow(NewWindow { parent: Some(w(1)), modal: true, ..sized(2, 500., 100.) }));
    desktop.apply(Command::AddWindow(NewWindow { parent: Some(w(2)), modal: true, ..sized(3, 100., 400.) }));
    desktop.apply(Command::AddWindow(sized(4, 600., 400.)));
    assert_eq!((desktop.whole_of(w(3)), desktop.whole_of(w(4))), (w(1), w(4)));
    assert_eq!(desktop.extent(w(1)).unwrap().size(), Size::new(500., 400.));

    let placement = desktop.placement(o(1), View::Windows).windows;
    let [first, wide, tall, other] = [1, 2, 3, 4].map(|raw| placement.iter().find(|(id, _)| *id == w(raw)).unwrap().1);
    let scale = first.width / 300.;
    for (rect, size) in [(wide, (500., 100.)), (tall, (100., 400.))] {
        assert!((rect.width - size.0 * scale).abs() < 1e-6 && (rect.height - size.1 * scale).abs() < 1e-6);
        let (a, b) = (rect.center(), first.center());
        assert!((a.x - b.x).abs() < 1e-6 && (a.y - b.y).abs() < 1e-6, "{rect:?} in the middle of {first:?}");
        let apart = rect.x + rect.width <= other.x || other.x + other.width <= rect.x;
        assert!(apart, "{rect:?} {other:?}");
    }

    // On its own it has a preview too.
    desktop.apply(Command::SetRules(Rules { detached: true, ..Rules::default() }));
    assert_eq!((desktop.whole_of(w(3)), desktop.extent(w(1)).unwrap().size()), (w(3), Size::new(300., 200.)));
}

#[test]
fn a_dialog_is_part_of_a_window_that_is_listed_and_on_its_workspace_while_both_are_shown() {
    let mut desktop = desktop(1, Rules::default());
    let small = Size::new(300., 200.);
    desktop.apply(Command::AddWindow(NewWindow { size: small, ..window(1) }));
    let dialog = |of, raw| NewWindow { parent: Some(w(of)), modal: true, size: Size::new(500., 100.), ..window(raw) };
    desktop.apply(Command::AddWindow(dialog(1, 2)));
    let extent = |desktop: &Desktop| desktop.extent(w(1)).unwrap().size();
    assert_eq!((desktop.attached_to(w(2)), extent(&desktop)), (Some(w(1)), Size::new(500., 200.)));
    state(&mut desktop, 2, WindowState { minimized: true, ..WindowState::default() });
    assert_eq!(extent(&desktop), small);

    // It goes to another workspace, and its window stays.
    state(&mut desktop, 2, WindowState { sticky: true, ..WindowState::default() });
    assert_eq!(desktop.attached_to(w(2)), Some(w(1)));
    go(&mut desktop, 1, 1);
    assert_eq!(desktop.window(w(2)).unwrap().workspace, row(&desktop, 1)[1]);
    assert_eq!((desktop.attached_to(w(2)), extent(&desktop)), (None, small));

    desktop.apply(Command::AddWindow(NewWindow { standing: Standing::Drawn, ..window(3) }));
    desktop.apply(Command::AddWindow(dialog(3, 4)));
    assert_eq!(desktop.attached_to(w(4)), None);
}

#[test]
fn a_window_in_the_hand_stays_the_last_used_when_one_opens_where_it_came_from() {
    let mut desktop = desktop(1, Rules::default());
    open(&mut desktop, 1);
    let from = row(&desktop, 1)[0];
    open(&mut desktop, 2);
    desktop.apply(Command::Hold(Some(w(2))));
    go(&mut desktop, 1, 1);
    assert_eq!(desktop.focus(), Some(w(2)));
    desktop.apply(Command::AddWindow(NewWindow { workspace: Some(from), ..window(3) }));
    assert_eq!(desktop.focus(), Some(w(2)));
    assert_eq!(desktop.windows().last().map(|window| window.id), Some(w(2)));
}

#[test]
fn a_window_can_have_the_focus_where_it_lies_and_come_to_the_front_without_it() {
    let mut desktop = desktop(1, Rules::default());
    (1..=3).for_each(|raw| open(&mut desktop, raw));
    assert_eq!(desktop.apply(Command::Focus(Some(w(1)))), [Change::Focus(Some(w(1)))]);
    assert_eq!((shape(&desktop, 1), desktop.focus()), ("[1 2 3]|".into(), Some(w(1))));
    assert_eq!(desktop.apply(Command::Press(w(2))), [Change::Focus(Some(w(2)))]);
    assert_eq!((shape(&desktop, 1), desktop.focus()), ("[1 2 3]|".into(), Some(w(2))));
    desktop.apply(Command::Press(w(1)));
    desktop.apply(Command::Raise(w(2)));
    assert_eq!((shape(&desktop, 1), desktop.focus()), ("[1 3 2]|".into(), Some(w(1))));
    desktop.apply(Command::Focus(None));
    assert_eq!(desktop.focus(), None);
    // The one that was used last is the next one again.
    desktop.apply(Command::RemoveWindow(w(3)));
    go(&mut desktop, 1, 1);
    go(&mut desktop, 1, 0);
    assert_eq!(desktop.focus(), Some(w(1)));
    state(&mut desktop, 2, WindowState { minimized: true, ..Default::default() });
    assert_eq!(desktop.apply(Command::Focus(Some(w(2)))), []);
    desktop.apply(Command::AddWindow(NewWindow { standing: Standing::Drawn, ..window(4) }));
    assert_eq!(desktop.apply(Command::Focus(Some(w(4)))), [], "an app's own notification");
}

#[test]
fn what_came_to_the_front_goes_back_under_what_was_over_it() {
    let mut desktop = desktop(1, Rules::default());
    (1..=4).for_each(|raw| open(&mut desktop, raw));
    desktop.apply(Command::SetParent { window: w(4), parent: Some(w(2)) });
    desktop.apply(Command::Raise(w(3)));
    assert_eq!(shape(&desktop, 1), "[1 2 4 3]|");
    let over = desktop.above(w(4));
    assert_eq!(over, [(w(2), vec![w(3)])], "the whole family");
    let back = |desktop: &mut Desktop, over: Vec<(WindowId, Vec<WindowId>)>| {
        for (window, under) in over {
            desktop.apply(Command::Lower { window, under });
        }
        shape(desktop, 1)
    };
    desktop.apply(Command::Raise(w(4)));
    assert_eq!(shape(&desktop, 1), "[1 3 2 4]|");
    // One that has opened since stays in front.
    open(&mut desktop, 5);
    assert_eq!(back(&mut desktop, over.clone()), "[1 2 4 3 5]|");
    assert_eq!(back(&mut desktop, over), "[1 2 4 3 5]|", "it is there already");
    let lowest = desktop.above(w(1));
    desktop.apply(Command::Raise(w(1)));
    desktop.apply(Command::Raise(w(3)));
    desktop.apply(Command::RemoveWindow(w(2)));
    assert_eq!(back(&mut desktop, lowest), "[1 4 5 3]|", "what is over it now stays there");
}

#[test]
fn a_window_is_covered_by_what_it_would_come_in_front_of() {
    let mut desktop = desktop(1, Rules::default());
    (1..=3).for_each(|raw| open(&mut desktop, raw));
    let rect = |x| Rect::new(x, 100., 200., 200.);
    let put = |desktop: &mut Desktop, raw, x| drop(desktop.apply(Command::SetRect { window: w(raw), rect: rect(x) }));
    (1..=3).zip([100., 500., 300.]).for_each(|(raw, x)| put(&mut desktop, raw, x));
    let covered = |desktop: &Desktop| [1, 2, 3].map(|raw| desktop.is_covered(w(raw)));
    assert_eq!(covered(&desktop), [false; 3], "they lie beside each other");
    put(&mut desktop, 2, 200.);
    assert_eq!(covered(&desktop), [true, true, false]);
    state(&mut desktop, 3, WindowState { minimized: true, ..Default::default() });
    assert_eq!(covered(&desktop), [true, false, false]);
    state(&mut desktop, 2, WindowState { level: Level::Above, ..Default::default() });
    assert_eq!(covered(&desktop), [false; 3], "that one stays over it whatever is raised");
}

/// It can lie over the edge of its output, and the ones there are under it then.
#[test]
fn a_window_that_is_raised_over_those_of_another_output_only_is_told() {
    let mut desktop = desktop(2, Rules::default());
    open(&mut desktop, 1);
    let there = desktop.active_workspace(o(2)).unwrap();
    desktop.apply(Command::ActivateWorkspace(there));
    open(&mut desktop, 2);
    let own = desktop.window(w(1)).unwrap().workspace;
    assert_ne!(own, there);
    assert_eq!(desktop.stacked_with(there, w(1)), [w(1), w(2)]);
    assert_eq!(desktop.apply(Command::Raise(w(1))), [Change::Stacking(own)]);
    assert_eq!(desktop.stacked_with(there, w(1)), [w(2), w(1)]);
    assert_eq!(desktop.apply(Command::Raise(w(1))), []);
}

#[test]
fn a_window_can_open_on_a_workspace_that_is_not_shown() {
    let mut desktop = desktop(2, Rules { count: Count::Fixed(3), ..Rules::default() });
    let second = row(&desktop, 1)[1];
    open(&mut desktop, 1);
    for raw in [2, 3] {
        let new = NewWindow { workspace: Some(second), output: Some(o(2)), ..window(raw) };
        desktop.apply(Command::AddWindow(new));
    }
    assert_eq!((shape(&desktop, 1), desktop.focus()), ("[1]|2 3|".into(), Some(w(1))));
    go(&mut desktop, 1, 1);
    assert_eq!(desktop.focus(), Some(w(3)), "the one in front");
    // Also where the one in front there is a game: nobody is in it.
    go(&mut desktop, 1, 0);
    state(&mut desktop, 3, WindowState { fullscreen: true, ..Default::default() });
    desktop.apply(Command::AddWindow(NewWindow { workspace: Some(second), ..window(4) }));
    assert_eq!(shape(&desktop, 1), "[1]|2 3 4|");
}

#[test]
fn a_new_window_lies_where_there_is_room() {
    let mut desktop = desktop(1, Rules { uncentred: true, ..Rules::default() });
    let mut opens = |raw: u32, size: (f64, f64)| {
        desktop.apply(Command::AddWindow(NewWindow { size: Size::new(size.0, size.1), ..window(raw) }));
        let rect = rect(&desktop, raw);
        (rect.x, rect.y)
    };
    assert_eq!(opens(1, (1200., 600.)), (0., 32.), "in the corner under the panel");
    assert_eq!(opens(2, (1000., 400.)), (0., 632.), "under it");
    assert_eq!(opens(3, (700., 500.)), (1200., 32.), "beside it");
    assert_eq!(opens(4, (800., 600.)), (50., 82.), "there is no room, so it is a step from the corner");
}

#[test]
fn levels_order_the_windows_and_a_fullscreen_one_is_over_them_while_in_use() {
    let mut desktop = desktop(1, Rules::default());
    let level = |level| WindowState { level, ..Default::default() };
    for (raw, level_of) in [(1, Level::OverFullscreen), (2, Level::Above), (3, Level::Normal), (4, Level::Normal)] {
        desktop.apply(Command::AddWindow(NewWindow { state: level(level_of), ..window(raw) }));
    }
    assert_eq!(shape(&desktop, 1), "[3 4 2 1]|");
    desktop.apply(Command::ActivateWindow(w(3)));
    assert_eq!(shape(&desktop, 1), "[4 3 2 1]|");
    state(&mut desktop, 3, WindowState { fullscreen: true, ..Default::default() });
    assert_eq!(shape(&desktop, 1), "[4 2 3 1]|");
    desktop.apply(Command::AddWindow(NewWindow { parent: Some(w(3)), ..window(5) }));
    assert_eq!(shape(&desktop, 1), "[4 2 3 5 1]|");
    let over_panel = |desktop: &Desktop| (1..=5).filter(|raw| desktop.is_over_panel(w(*raw))).collect::<Vec<_>>();
    assert_eq!(over_panel(&desktop), [1, 3, 5]);
    desktop.apply(Command::ActivateWindow(w(4)));
    assert_eq!((shape(&desktop, 1), over_panel(&desktop)), ("[3 5 4 2 1]|".into(), vec![1]));
    assert!(desktop.window(w(3)).unwrap().state.fullscreen);
    desktop.apply(Command::ActivateWindow(w(5)));
    assert_eq!((shape(&desktop, 1), over_panel(&desktop)), ("[4 2 3 5 1]|".into(), vec![1, 3, 5]));
}

#[test]
fn a_dialog_is_at_least_on_the_level_of_its_parent() {
    let mut desktop = desktop(1, Rules::default());
    open(&mut desktop, 1);
    desktop.apply(Command::AddWindow(NewWindow { parent: Some(w(1)), ..window(2) }));
    desktop.apply(Command::AddWindow(NewWindow { parent: Some(w(2)), ..window(3) }));
    let levels = |desktop: &Desktop| [1, 2, 3, 9].map(|raw| desktop.level(w(raw)));
    state(&mut desktop, 2, WindowState { level: Level::Above, ..Default::default() });
    assert_eq!(levels(&desktop), [Level::Normal, Level::Above, Level::Above, Level::Normal]);
    state(&mut desktop, 1, WindowState { level: Level::OverFullscreen, ..Default::default() });
    assert_eq!(levels(&desktop), [Level::OverFullscreen, Level::OverFullscreen, Level::OverFullscreen, Level::Normal]);
}

#[test]
fn dialogs_stay_with_their_parent() {
    let mut desktop = desktop(1, Rules::default());
    open(&mut desktop, 1);
    desktop.apply(Command::AddWindow(NewWindow { parent: Some(w(1)), size: Size::new(400., 200.), ..window(2) }));
    assert_eq!(rect(&desktop, 2), Rect::new(760., 456., 400., 200.));
    open(&mut desktop, 3);
    desktop.apply(Command::ActivateWindow(w(1)));
    assert_eq!(shape(&desktop, 1), "[3 1 2]|");
    let next = row(&desktop, 1)[1];
    desktop.apply(Command::MoveToWorkspace { window: w(2), workspace: next });
    assert_eq!((shape(&desktop, 1), desktop.focus()), ("[3]|1 2|".into(), Some(w(3))));
    // One that opens there does not pull the user along.
    desktop.apply(Command::AddWindow(NewWindow { parent: Some(w(1)), ..window(4) }));
    assert_eq!((shape(&desktop, 1), desktop.focus()), ("[3]|1 2 4|".into(), Some(w(3))));
    desktop.apply(Command::RemoveWindow(w(1)));
    assert_eq!(desktop.window(w(2)).unwrap().parent, None);
}

#[test]
fn a_dialog_that_gets_its_parent_later_goes_to_it() {
    let mut desktop = desktop(1, Rules::default());
    open(&mut desktop, 1);
    go(&mut desktop, 1, 1);
    open(&mut desktop, 2);
    open(&mut desktop, 3);
    let changes = desktop.apply(Command::SetParent { window: w(3), parent: Some(w(1)) });
    assert_eq!((shape(&desktop, 1), desktop.focus()), ("1 3|[2]|".into(), Some(w(2))));
    assert!(changes.contains(&Change::Window(w(3))) && changes.contains(&Change::Focus(Some(w(2)))));
}

#[test]
fn a_window_that_gets_a_parent_brings_its_own_dialogs() {
    let mut desktop = desktop(1, Rules::default());
    open(&mut desktop, 1);
    open(&mut desktop, 2);
    go(&mut desktop, 1, 1);
    open(&mut desktop, 3);
    desktop.apply(Command::AddWindow(NewWindow { parent: Some(w(3)), ..window(4) }));
    desktop.apply(Command::AddWindow(NewWindow { parent: Some(w(4)), ..window(5) }));
    let changes = desktop.apply(Command::SetParent { window: w(3), parent: Some(w(1)) });
    assert_eq!(shape(&desktop, 1), "1 3 4 5 2|[]");
    assert!([3, 4, 5].iter().all(|raw| changes.contains(&Change::Window(w(*raw)))));
}

#[test]
fn a_sticky_window_comes_along_and_makes_no_workspace() {
    let mut desktop = desktop(1, Rules::default());
    open(&mut desktop, 1);
    let sticky = WindowState { sticky: true, ..Default::default() };
    desktop.apply(Command::AddWindow(NewWindow { state: sticky, ..window(2) }));
    go(&mut desktop, 1, 1);
    assert_eq!((shape(&desktop, 1), desktop.focus()), ("1|[2]".into(), Some(w(2))));
    // During a swipe it stays where it is.
    let ids = row(&desktop, 1);
    let place = |workspace| {
        let placement = desktop.placement_at(o(1), View::Desktop, workspace, Picker::Gnome);
        placement.windows.into_iter().map(|(id, rect)| (id.raw(), rect.x)).collect::<Vec<_>>()
    };
    let (at, sticks) = (rect(&desktop, 1).x, rect(&desktop, 2).x);
    assert_eq!(place(ids[0]), [(1, at), (2, sticks)]);
    assert_eq!(place(ids[1]), [(1, at - 2020.), (2, sticks)]);
}

#[test]
fn a_window_in_no_list_is_in_the_picture_and_nowhere_else() {
    let mut desktop = desktop(1, Rules::default());
    open(&mut desktop, 1);
    go(&mut desktop, 1, 1);
    let place = Some(Point::new(1601.5, -7.));
    let changes = desktop.apply(Command::AddWindow(NewWindow { place, standing: Standing::Drawn, ..window(2) }));
    let workspace = row(&desktop, 1)[1];
    assert_eq!(changes, [Change::Window(w(2)), Change::Stacking(workspace)]);
    // To the pixel, also outside of the work area.
    assert_eq!(rect(&desktop, 2), Rect::new(1601.5, -7., 800., 600.));
    assert_eq!(shape(&desktop, 1), "1|[2]");
    assert!(desktop.placement(o(1), View::Desktop).windows.contains(&(w(2), rect(&desktop, 2))));

    assert!(desktop.apply(Command::ActivateWindow(w(2))).is_empty());
    assert_eq!((desktop.focus(), desktop.windows().count(), desktop.all_windows().count()), (None, 1, 2));
    desktop.apply(Command::AddWindow(NewWindow { standing: Standing::Drawn, ..window(3) }));
    assert!(desktop.apply(Command::ActivateWindow(w(2))).is_empty(), "it does not come over the other one");
    desktop.apply(Command::RemoveWindow(w(3)));
    for view in [View::Windows, View::Apps] {
        assert!(desktop.placement(o(1), view).windows.iter().all(|(id, _)| *id != w(2)));
    }
    // It is not lost with a workspace that goes away under it.
    desktop.apply(Command::ActivateWindow(w(1)));
    desktop.apply(Command::SetRules(rules(Count::Fixed(1), Displays::Primary)));
    assert_eq!(shape(&desktop, 1), "[2 1]");
}

/// Like a tool palette that an app keeps out of the dash.
#[test]
fn a_window_in_no_list_can_be_used_where_it_is() {
    let mut desktop = desktop(1, Rules::default());
    open(&mut desktop, 1);
    let palette = |raw| NewWindow { standing: Standing::Unlisted, ..window(raw) };
    let listed = |desktop: &Desktop| desktop.windows().map(|window| window.id).collect::<Vec<_>>();
    // It opens like any other: in use, or under the one that is.
    desktop.apply(Command::AddWindow(palette(2)));
    desktop.apply(Command::AddWindow(NewWindow { focus: false, ..palette(3) }));
    assert_eq!((shape(&desktop, 1), desktop.focus()), ("[1 3 2]|".into(), Some(w(2))));
    assert_eq!(listed(&desktop), [w(1)]);
    desktop.apply(Command::ActivateWindow(w(3)));
    assert_eq!((shape(&desktop, 1), desktop.focus()), ("[1 2 3]|".into(), Some(w(3))));
    assert_eq!(desktop.apply(Command::Focus(Some(w(2)))), [Change::Focus(Some(w(2)))]);
    // It is the next one again when what was used after it goes.
    open(&mut desktop, 4);
    desktop.apply(Command::RemoveWindow(w(4)));
    assert_eq!(desktop.focus(), Some(w(2)));
    for view in [View::Windows, View::Apps] {
        let windows = desktop.placement(o(1), view).windows;
        assert!(windows.iter().all(|(id, _)| *id == w(1)));
    }

    // A fullscreen window is no longer over the panel once it is used.
    state(&mut desktop, 1, WindowState { fullscreen: true, ..WindowState::default() });
    desktop.apply(Command::ActivateWindow(w(1)));
    assert!(desktop.is_over_panel(w(1)));
    desktop.apply(Command::ActivateWindow(w(2)));
    assert!(!desktop.is_over_panel(w(1)));

    // A dialog of it that has to be answered is.
    desktop.apply(Command::AddWindow(NewWindow { parent: Some(w(2)), modal: true, ..palette(5) }));
    desktop.apply(Command::ActivateWindow(w(1)));
    desktop.apply(Command::ActivateWindow(w(2)));
    assert_eq!(desktop.focus(), Some(w(5)));

    // One that was never used is still the next one when it is the last.
    desktop.apply(Command::AddWindow(NewWindow { focus: false, ..palette(6) }));
    for raw in [1, 2, 3, 5] {
        desktop.apply(Command::RemoveWindow(w(raw)));
    }
    assert_eq!(desktop.focus(), Some(w(6)));
}

#[test]
fn a_display_that_comes_shows_the_workspace_that_was_used_last_also_with_a_window_in_no_list() {
    let pins = [2, 3].map(|workspace| Pin { workspace, output: o(2) }).to_vec();
    let mut desktop = desktop(1, Rules { pins, ..rules(Count::Fixed(3), Displays::Separate) });
    let on = row(&desktop, 1);
    for (raw, standing) in [(1, Standing::Listed), (2, Standing::Unlisted)] {
        let workspace = Some(on[raw as usize]);
        desktop.apply(Command::AddWindow(NewWindow { workspace, standing, ..window(raw) }));
        desktop.apply(Command::ActivateWindow(w(raw)));
    }
    desktop.apply(Command::ActivateWorkspace(on[0]));
    connect(&mut desktop, &[1, 2]);
    assert_eq!(desktop.active_workspace(o(2)), Some(on[2]));
}

#[test]
fn a_window_goes_back_to_its_place_from_whatever_it_was() {
    let mut desktop = desktop(1, Rules::default());
    open(&mut desktop, 1);
    let own = rect(&desktop, 1);
    let area = Rect::new(0., 32., 1920., 1048.);
    let on = row(&desktop, 1)[0];
    desktop.apply(Command::Put { window: w(1), on, spot: Spot::Edge(Tile::Right) });
    assert_eq!(rect(&desktop, 1), Rect::new(960., 32., 960., 1048.));
    state(&mut desktop, 1, WindowState { maximized: true, ..Default::default() });
    assert_eq!(rect(&desktop, 1), area);
    state(&mut desktop, 1, WindowState { maximized: true, fullscreen: true, ..Default::default() });
    assert_eq!(rect(&desktop, 1), Rect::new(0., 0., 1920., 1080.));
    assert!(desktop.apply(Command::SetRect { window: w(1), rect: own }).is_empty());
    state(&mut desktop, 1, WindowState { maximized: true, ..Default::default() });
    // It follows its output.
    let small = Output { rect: Rect::new(0., 0., 1000., 700.), ..output(1) };
    desktop.apply(Command::SetOutput(small));
    assert_eq!(rect(&desktop, 1), Rect::new(0., 32., 1000., 668.));
    state(&mut desktop, 1, WindowState::default());
    assert_eq!((rect(&desktop, 1), desktop.tile(w(1))), (Rect::new(500., 32., 500., 668.), Some(Tile::Right)));
    desktop.apply(Command::Put { window: w(1), on, spot: Spot::Own });
    assert_eq!((rect(&desktop, 1), desktop.window(w(1)).unwrap().restore), (Rect::new(200., 100., 800., 600.), None));
}

#[test]
fn the_safe_area_is_kept_with_and_without_a_panel() {
    let mut desktop = desktop(1, Rules::default());
    let notch = |notch, top| {
        let reserved = Insets { top, ..Insets::default() };
        Output { rect: Rect::new(0., 0., 1512., 982.), reserved, notch: Some(notch), ..output(1) }
    };
    for (cut, top, area) in [
        (Rect::new(663., 0., 185., 38.), 0., Rect::new(0., 38., 1512., 944.)),
        (Rect::new(663., 0., 185., 38.), 40., Rect::new(0., 40., 1512., 942.)),
        // Turned to the right.
        (Rect::new(1474., 400., 38., 185.), 32., Rect::new(0., 32., 1474., 950.)),
    ] {
        desktop.apply(Command::SetOutput(notch(cut, top)));
        assert_eq!(desktop.work_area(o(1)), Some(area));
    }
}

#[test]
fn a_window_moved_to_another_output_is_on_the_workspace_shown_there() {
    let mut desktop = desktop(2, rules(Count::Dynamic, Displays::Separate));
    open(&mut desktop, 1);
    let to = Rect::new(2100., 100., 800., 600.);
    let changes = desktop.apply(Command::SetRect { window: w(1), rect: to });
    assert_eq!((shape(&desktop, 1), shape(&desktop, 2)), ("[]|".into(), "[1]|".into()));
    assert!(changes.contains(&Change::Window(w(1))));
    assert_eq!((rect(&desktop, 1), desktop.output_in_use()), (to, Some(o(2))));
    assert_eq!(desktop.apply(Command::SetRect { window: w(1), rect: Rect { x: 2101., ..to } }), [Change::Place(w(1))]);
}

#[test]
fn after_a_swipe_what_is_typed_goes_to_the_new_workspace_at_once() {
    let mut desktop = desktop(1, rules(Count::Fixed(9), Displays::Primary));
    open(&mut desktop, 1);
    go(&mut desktop, 1, 1);
    open(&mut desktop, 2);
    let at = |ms: u64| Time::from_start(Duration::from_millis(ms));
    // A key goes back to the first one, and fingers catch that on its way and turn it round.
    let mut progress = Motion::at(1.);
    go(&mut desktop, 1, 0);
    progress.to(at(0), 0., Style::new(250, Curve::EaseOutCubic));
    assert_eq!(desktop.focus(), Some(w(1)));
    let config = TrackerConfig { stops: (0..=8).map(f64::from).collect(), distance: 400., fling: 600., long: false };
    let mut tracker = Tracker::new(config, at(80), progress.sample(at(80)).value);
    (1..=5).for_each(|i| progress.jump(tracker.update(at(80 + 8 * i), 12.)));
    let release = tracker.release(at(120));
    progress.release(at(120), release);
    go(&mut desktop, 1, release.target as usize);
    assert_eq!((release.target, desktop.focus()), (1., Some(w(2))));
    assert!(!progress.is_settled(at(120)));
}

#[test]
fn a_dialog_elsewhere_is_not_fullscreen_because_its_parent_is() {
    let game = WindowState { fullscreen: true, ..Default::default() };
    // Moved to the other output, where it is a window like any other.
    let mut two = desktop(2, Rules::default());
    two.apply(Command::AddWindow(NewWindow { output: Some(o(2)), state: game, ..window(1) }));
    two.apply(Command::AddWindow(NewWindow { parent: Some(w(1)), ..window(2) }));
    assert!(two.is_over_panel(w(1)) && two.is_over_panel(w(2)));
    two.apply(Command::SetRect { window: w(2), rect: Rect::new(200., 200., 400., 300.) });
    assert_eq!((shape(&two, 1), shape(&two, 2)), ("[2]|".into(), "[1]".into()));
    assert!(two.is_over_panel(w(1)) && !two.is_over_panel(w(2)));

    // On all workspaces, of which the game has one.
    let mut one = desktop(1, Rules::default());
    one.apply(Command::AddWindow(NewWindow { state: game, ..window(1) }));
    let sticky = WindowState { sticky: true, ..Default::default() };
    one.apply(Command::AddWindow(NewWindow { parent: Some(w(1)), state: sticky, ..window(2) }));
    assert!(one.is_over_panel(w(2)));
    go(&mut one, 1, 1);
    assert_eq!(shape(&one, 1), "1|[2]");
    assert!(!one.is_over_panel(w(2)));
}

#[test]
fn a_window_that_opens_without_the_focus_stays_behind_a_game_on_the_other_output() {
    let mut desktop = desktop(2, Rules::default());
    let state = WindowState { fullscreen: true, ..Default::default() };
    desktop.apply(Command::AddWindow(NewWindow { state, ..window(1) }));
    desktop.apply(Command::AddWindow(NewWindow { parent: Some(w(1)), ..window(2) }));
    desktop.apply(Command::AddWindow(NewWindow { output: Some(o(2)), ..window(3) }));
    desktop.apply(Command::AddWindow(NewWindow { focus: false, output: Some(o(1)), ..window(4) }));
    assert_eq!((shape(&desktop, 1), desktop.focus()), ("[4 1 2]|".into(), Some(w(3))));
    assert!(desktop.is_over_panel(w(1)) && desktop.is_over_panel(w(2)) && !desktop.is_over_panel(w(4)));
}

#[test]
fn windows_are_where_they_were_when_their_output_comes_back() {
    let mut desktop = desktop(1, Rules::default());
    let partly_outside = Some(Point::new(-300., 900.));
    desktop.apply(Command::AddWindow(NewWindow { place: partly_outside, ..window(1) }));
    desktop.apply(Command::AddWindow(NewWindow { place: partly_outside, ..window(2) }));
    state(&mut desktop, 2, WindowState { maximized: true, ..Default::default() });
    let before = [1, 2].map(|raw| desktop.window(w(raw)).cloned());
    connect(&mut desktop, &[]);
    assert_eq!(rect(&desktop, 1), Rect::new(-300., 900., 800., 600.));
    desktop.apply(Command::SetOutputs(vec![Output { id: o(2), ..output(1) }]));
    assert_eq!([1, 2].map(|raw| desktop.window(w(raw)).cloned()), before);
}

#[test]
fn a_sticky_window_is_stacked_among_the_windows_a_swipe_goes_to() {
    let mut desktop = desktop(1, Rules::default());
    open(&mut desktop, 1);
    go(&mut desktop, 1, 1);
    open(&mut desktop, 2);
    let ids = row(&desktop, 1);
    let swipe = |desktop: &Desktop, to: usize| -> Vec<u32> {
        let windows = desktop.placement_at(o(1), View::Desktop, ids[to], Picker::Gnome).windows;
        windows.iter().map(|(id, _)| id.raw()).collect()
    };
    go(&mut desktop, 1, 0);
    let sticky = WindowState { sticky: true, level: Level::Above, ..Default::default() };
    desktop.apply(Command::AddWindow(NewWindow { state: sticky, ..window(3) }));
    assert_eq!((swipe(&desktop, 0), swipe(&desktop, 1)), (vec![1, 3, 2], vec![1, 2, 3]));
    // As it will be when the swipe is over.
    let ahead = swipe(&desktop, 1);
    go(&mut desktop, 1, 1);
    assert_eq!(swipe(&desktop, 1), ahead);
}

#[test]
fn a_window_that_grows_by_itself_stays_on_its_output() {
    let mut desktop = desktop(2, Rules::default());
    let place = Some(Point::new(1450., 100.));
    desktop.apply(Command::AddWindow(NewWindow { place, ..window(1) }));
    let grown = Command::SetSize { window: w(1), size: Size::new(1000., 600.) };
    assert_eq!(desktop.apply(grown.clone()), [Change::Place(w(1))]);
    assert_eq!((rect(&desktop, 1), shape(&desktop, 1)), (Rect::new(1450., 100., 1000., 600.), "[1]|".into()));
    assert!(desktop.apply(grown).is_empty());
    // The user's own move by a pixel is another matter.
    let moved = desktop.apply(Command::SetRect { window: w(1), rect: Rect::new(1451., 100., 1000., 600.) });
    assert!(moved.contains(&Change::Window(w(1))));
    assert_eq!((shape(&desktop, 1), shape(&desktop, 2)), ("[]|".into(), "[1]".into()));
    assert!(desktop.apply(Command::SetSize { window: w(9), size: Size::default() }).is_empty());
}

#[test]
fn a_window_with_a_place_takes_no_size_by_itself() {
    let mut desktop = desktop(1, Rules::default());
    open(&mut desktop, 1);
    let own = rect(&desktop, 1);
    let on = row(&desktop, 1)[0];
    for tile in [Tile::Left, Tile::Right] {
        desktop.apply(Command::Put { window: w(1), on, spot: Spot::Edge(tile) });
        assert_eq!((desktop.tile(w(1)), rect(&desktop, 1).size()), (Some(tile), Size::new(960., 1048.)));
        let sides = Edges { left: tile == Tile::Left, right: tile == Tile::Right, top: true, bottom: true };
        assert_eq!((desktop.is_placed(w(1)), desktop.tiled(w(1))), (true, sides));
        assert!(desktop.apply(Command::SetSize { window: w(1), size: Size::new(10., 10.) }).is_empty());
    }
    desktop.apply(Command::Put { window: w(1), on, spot: Spot::Own });
    let whole = WindowState { maximized: true, ..Default::default() };
    let game = WindowState { fullscreen: true, ..Default::default() };
    for (new, size) in
        [(WindowState::default(), None), (whole, Some(Size::new(1920., 1048.))), (game, Some(Size::new(1920., 1080.)))]
    {
        state(&mut desktop, 1, new);
        assert_eq!((desktop.is_placed(w(1)), desktop.tiled(w(1))), (size.is_some(), Edges::default()), "{new:?}");
        // One that opens now gets the same.
        assert_eq!(desktop.first_size(&NewWindow { state: new, ..window(2) }), size, "{new:?}");
        if size.is_some() {
            assert_eq!(Some(rect(&desktop, 1).size()), size);
            assert!(desktop.apply(Command::SetSize { window: w(1), size: Size::new(10., 10.) }).is_empty());
        }
    }
    state(&mut desktop, 1, WindowState::default());
    assert_eq!(rect(&desktop, 1), own);
    assert!(!desktop.is_placed(w(9)) && desktop.tiled(w(9)) == Edges::default());
}

#[test]
fn a_window_is_first_told_the_size_of_the_output_it_opens_on() {
    let mut desktop = desktop(1, Rules::default());
    let small = Output { rect: Rect::new(1920., 0., 1280., 800.), ..output(2) };
    desktop.apply(Command::SetOutputs(vec![output(1), small]));
    let state = WindowState { fullscreen: true, ..Default::default() };
    let size = |new: NewWindow| desktop.first_size(&NewWindow { state, ..new }).unwrap();
    assert_eq!(size(window(1)), Size::new(1920., 1080.));
    assert_eq!(size(NewWindow { output: Some(o(2)), ..window(1) }), Size::new(1280., 800.));
    assert_eq!(size(NewWindow { place: Some(Point::new(2000., 0.)), ..window(1) }), Size::new(1280., 800.));
}

#[test]
fn the_first_output_is_the_primary_one_and_the_same_set_again_changes_nothing() {
    let mut desktop = desktop(2, Rules::default());
    open(&mut desktop, 1);
    go(&mut desktop, 1, 1);
    assert!(connect(&mut desktop, &[1, 2]).is_empty());
    assert!(connect(&mut desktop, &[1, 2, 1]).is_empty());
    assert!(desktop.apply(Command::SetOutput(output(3))).is_empty(), "it is not there");

    let changes = connect(&mut desktop, &[2, 1]);
    assert!([1, 2].iter().all(|raw| changes.contains(&Change::Output(o(*raw)))));
    assert_eq!((desktop.primary_output(), desktop.outputs().map(|o| o.id.raw()).collect()), (Some(o(2)), vec![2, 1]));
    assert_eq!((shape(&desktop, 1), shape(&desktop, 2)), ("[]".into(), "1|[]".into()));

    desktop.apply(Command::SetRules(Rules { primary: Some(o(1)), ..Rules::default() }));
    assert!(connect(&mut desktop, &[1, 2]).is_empty());
    assert_eq!(shape(&desktop, 1), "1|[]");
}

#[test]
fn a_window_goes_straight_to_its_output_however_many_come_and_go() {
    let pins = vec![Pin { workspace: 1, output: o(3) }];
    let mut desktop = desktop(1, Rules { pins, ..rules(Count::Fixed(2), Displays::Separate) });
    desktop.apply(Command::AddWindow(NewWindow { place: Some(Point::new(1000., 400.)), ..window(1) }));
    // Its workspace belongs on the third. On the way there it would not fit on the second, which is the primary one now.
    let small = Output { rect: Rect::new(0., 0., 640., 480.), ..output(2) };
    let changes = desktop.apply(Command::SetOutputs(vec![small, output(3)]));
    assert_eq!((shape(&desktop, 2), shape(&desktop, 3)), ("[]".into(), "[1]".into()));
    assert_eq!(rect(&desktop, 1), Rect::new(3840. + 1000., 400., 800., 600.));
    let of_window = |change: &&Change| matches!(change, Change::Window(_) | Change::Place(_));
    assert_eq!(changes.iter().filter(of_window).count(), 1);
}

#[test]
fn an_output_in_place_of_another_has_all_that_was_there() {
    for displays in [Displays::Primary, Displays::Together, Displays::Separate] {
        let mut desktop = desktop(1, rules(Count::Dynamic, displays));
        open(&mut desktop, 1);
        go(&mut desktop, 1, 1);
        open(&mut desktop, 2);
        let before = row(&desktop, 1);
        connect(&mut desktop, &[2]);
        assert_eq!((shape(&desktop, 2), row(&desktop, 2)), ("1|[2]|".into(), before));
        assert_eq!((desktop.focus(), desktop.output_in_use()), (Some(w(2)), Some(o(2))));
    }
}

#[test]
fn the_workspaces_of_an_output_that_goes_are_behind_those_of_the_one_that_takes_them() {
    let filled = || {
        let mut desktop = desktop(2, rules(Count::Dynamic, Displays::Separate));
        for (raw, on) in [(1, 1), (2, 2)] {
            desktop.apply(Command::AddWindow(NewWindow { output: Some(o(on)), ..window(raw) }));
        }
        desktop
    };
    // The one that stays shows what it showed, unless the user was on the other.
    let mut desktop = filled();
    desktop.apply(Command::ActivateWindow(w(2)));
    connect(&mut desktop, &[1]);
    assert_eq!(shape(&desktop, 1), "1|[2]|");
    let mut desktop = filled();
    desktop.apply(Command::ActivateWindow(w(1)));
    connect(&mut desktop, &[2]);
    assert_eq!(shape(&desktop, 2), "2|[1]|");
    let mut desktop = filled();
    connect(&mut desktop, &[2]);
    assert_eq!(shape(&desktop, 2), "[2]|1|");
}

#[test]
fn an_output_that_is_only_elsewhere_takes_its_windows_along_as_they_are() {
    let mut desktop = desktop(1, Rules::default());
    desktop.apply(Command::AddWindow(NewWindow { place: Some(Point::new(-300., 900.)), ..window(1) }));
    let left = Output { id: o(2), ..output(1) };
    let moved = Output { id: o(1), ..output(2) };
    let changes = desktop.apply(Command::SetOutputs(vec![moved, left]));
    assert_eq!(rect(&desktop, 1), Rect::new(1620., 900., 800., 600.));
    assert!(changes.contains(&Change::Place(w(1))));
}

#[test]
fn new_windows_step_aside_from_those_in_their_place_and_never_leave_the_screen() {
    let mut desktop = desktop(1, Rules::default());
    let size = Size::new(800., 600.);
    let corner = |desktop: &Desktop, raw| (rect(desktop, raw).x, rect(desktop, raw).y);
    let mut corners = Vec::new();
    for raw in 1..=30 {
        desktop.apply(Command::AddWindow(NewWindow { size, ..window(raw) }));
        let area = desktop.work_area(o(1)).unwrap();
        assert_eq!(rect(&desktop, raw).moved_into(area), rect(&desktop, raw));
        corners.push(corner(&desktop, raw));
    }
    let (x, y) = corners[0];
    assert_eq!(corners[1..3], [(x + 50., y + 50.), (x + 100., y + 100.)]);
    let area = desktop.work_area(o(1)).unwrap();
    let first_back = corners.iter().position(|at| *at == (area.x, area.y)).unwrap();
    assert_eq!(corners[first_back + 1], (area.x + 50., area.y + 50.));
    assert!(corners.contains(&(area.x + 50., area.y)));
    let mut different = corners.clone();
    different.sort_by(|a, b| a.partial_cmp(b).unwrap());
    different.dedup();
    assert_eq!(different.len(), 30);
    // One 15 px off is out of the way, and one that is minimized is not in it.
    let mut desktop = common::desktop(1, Rules::default());
    open(&mut desktop, 1);
    let own = rect(&desktop, 1);
    desktop.apply(Command::SetRect { window: w(1), rect: Rect { x: own.x + 15., ..own } });
    open(&mut desktop, 2);
    assert_eq!(rect(&desktop, 2), own);
    state(&mut desktop, 2, WindowState { minimized: true, ..Default::default() });
    open(&mut desktop, 3);
    assert_eq!(rect(&desktop, 3), own);
}

#[test]
fn a_window_almost_as_large_as_the_work_area_opens_maximized() {
    let area = desktop(1, Rules::default()).work_area(o(1)).unwrap();
    let opened = |share: f64, change: &dyn Fn(NewWindow) -> NewWindow| {
        let mut desktop = desktop(1, Rules::default());
        open(&mut desktop, 9);
        let size = Size::new(area.width, (area.height * share).round());
        desktop.apply(Command::AddWindow(change(NewWindow { size, ..window(1) })));
        desktop.window(w(1)).unwrap().clone()
    };
    assert!(!opened(0.79, &|new| new).state.maximized);
    let large = opened(0.82, &|new| new);
    assert!(large.state.maximized && large.rect == area);
    let own = large.restore.unwrap();
    assert!(own.center() == area.center() && (0. ..2.).contains(&(area.width * 0.8_f64.sqrt() - own.width)), "{own:?}");
    assert!(own.height == own.height.floor() && own.height <= area.height * 0.82, "{own:?}");
    let max_size = Some(Size::new(area.width, area.height - 1.));
    assert!(!opened(1., &|new| NewWindow { max_size, ..new }).state.maximized, "it cannot be that large");
    assert!(!opened(1., &|new| NewWindow { parent: Some(w(9)), ..new }).state.maximized, "a dialog is none");
    let place = Some(Point::new(0., 0.));
    assert!(!opened(1., &|new| NewWindow { place, ..new }).state.maximized, "it knows its place");
    let state = WindowState { fullscreen: true, ..WindowState::default() };
    assert!(!opened(1., &|new| NewWindow { state, ..new }).state.maximized, "it was told to be that large");
    let wanted = opened(0.9, &|new| NewWindow { sized: true, ..new });
    assert!(!wanted.state.maximized && wanted.rect.size() == Size::new(area.width, (area.height * 0.9).round()));
}

#[test]
fn a_window_alone_in_a_layout_is_not_maximized_by_the_size_it_was_given() {
    let mut desktop = desktop(1, Rules::default());
    let workspace = desktop.active_workspace(o(1)).unwrap();
    desktop.apply(Command::SetLayout { workspace, layout: Some(&common::layouts::Row) });
    let size = desktop.first_size(&window(1)).unwrap();
    desktop.apply(Command::AddWindow(NewWindow { size, ..window(1) }));
    let area = desktop.work_area(o(1)).unwrap();
    assert!(
        size.width * size.height > 0.8 * area.width * area.height && !desktop.window(w(1)).unwrap().state.maximized
    );
}

/// Where a window is, on one display of that size.
fn at(desktop: &mut Desktop, width: f64, height: f64) -> (f64, f64) {
    desktop.apply(Command::SetOutput(Output { rect: Rect::new(0., 0., width, height), ..output(1) }));
    let rect = desktop.window(w(1)).unwrap().rect;
    (rect.x, rect.y)
}

#[test]
fn a_window_is_back_where_the_user_put_it_after_a_smaller_display() {
    let mut desktop = desktop(1, Rules::default());
    desktop.apply(Command::AddWindow(window(1)));
    let rect = Rect::new(1100., 400., 800., 600.);
    desktop.apply(Command::SetRect { window: w(1), rect });
    assert_eq!(at(&mut desktop, 1280., 800.), (480., 200.));
    // An even smaller one on the way, a state of its own and another size change nothing.
    assert_eq!(at(&mut desktop, 1000., 700.), (200., 100.));
    let state = WindowState { maximized: true, ..WindowState::default() };
    desktop.apply(Command::SetState { window: w(1), state });
    desktop.apply(Command::SetState { window: w(1), state: WindowState::default() });
    desktop.apply(Command::Hold(Some(w(1))));
    desktop.apply(Command::SetRect { window: w(1), rect: Rect { x: 0., ..rect } });
    desktop.apply(Command::Hold(None));
    desktop.apply(Command::SetSize { window: w(1), size: Size::new(700., 500.) });
    assert_eq!(at(&mut desktop, 1920., 1080.), (1100., 400.));
    assert_eq!(desktop.window(w(1)).unwrap().rect.size(), Size::new(700., 500.));
    // Moved there, that is its place.
    at(&mut desktop, 1280., 800.);
    desktop.apply(Command::SetRect { window: w(1), rect: Rect::new(300., 100., 700., 500.) });
    assert_eq!(at(&mut desktop, 1920., 1080.), (300., 100.));
}

#[test]
fn the_same_parent_twice_moves_nothing_the_second_time() {
    let mut desktop = desktop(1, Rules::default());
    (1..=2).for_each(|raw| drop(desktop.apply(Command::AddWindow(window(raw)))));
    let parent = Command::SetParent { window: w(2), parent: Some(w(1)) };
    assert!(!desktop.apply(parent.clone()).is_empty());
    let there = row(&desktop, 1)[1];
    desktop.apply(Command::AddWindow(NewWindow { parent: Some(w(1)), ..window(3) }));
    let stack = |desktop: &Desktop| desktop.workspaces(o(1)).next().unwrap().windows.clone();
    assert_eq!(stack(&desktop), [w(1), w(2), w(3)]);
    assert_eq!(desktop.apply(parent.clone()), []);
    assert_eq!(stack(&desktop), [w(1), w(2), w(3)]);
    desktop.apply(Command::MoveToWorkspace { window: w(2), workspace: there });
    assert_eq!(desktop.apply(parent), []);
}

#[test]
fn every_output_has_room_for_the_dash() {
    let sizes =
        [(1920., 1080.), (1512., 982.), (3440., 1440.), (1080., 1920.), (1600., 900.), (640., 480.), (640., 360.)];
    for ((width, height), largest) in
        sizes.into_iter().flat_map(|size| [None, Some(24), Some(96)].map(|icon| (size, icon)))
    {
        for (top, bottom) in [(0., 0.), (32., 0.), (0., 32.)] {
            let bar = Insets { top, bottom, ..Insets::default() };
            let mut desktop = desktop(1, Rules { dash: largest, ..Rules::default() });
            let rect = |raw: u32| Rect::new(f64::from(raw - 1) * width, 0., width, height);
            let all = [1, 2, 3].map(|raw| Output { rect: rect(raw), reserved: bar, bar, ..output(raw) });
            desktop.apply(Command::SetOutputs(all.to_vec()));
            for view in [View::Windows, View::Apps] {
                let first = desktop.placement(o(1), view).dash;
                assert_eq!(first.y + first.height, height - bar.bottom - 12.);
                assert!(first.height + 12. >= dwerg_layout::dash::room(height, largest), "{height} high: {first:?}");
                for on in [o(2), o(3)] {
                    let placement = desktop.placement(on, view);
                    assert_eq!(placement.dash, first);
                    for (_, workspace) in placement.workspaces {
                        let apart = workspace.y >= bar.top && workspace.y + workspace.height < first.y;
                        assert!(apart && workspace.height > 0., "{width} x {height}: {workspace:?}");
                    }
                }
            }
            assert_eq!(desktop.placement(o(2), View::Desktop).dash, Rect::default());
        }
    }
}

#[test]
fn the_workspaces_beside_one_in_a_column_are_whole_and_clear_of_the_dash_on_every_output() {
    let tiling = Tiling { vertical: vec!["free"], ..Tiling::default() };
    for count in [2, 3] {
        let rules = Rules { tiling: tiling.clone(), ..rules(Count::Fixed(count), Displays::Together) };
        let mut desktop = desktop(2, rules);
        for (width, height) in [(960., 640.), (1920., 1080.), (1080., 1920.), (3440., 1440.), (640., 360.)] {
            let rect = |raw: u32| Rect::new(f64::from(raw - 1) * width, 0., width, height);
            let bar = Insets { top: 32., ..Insets::default() };
            let all = [1, 2].map(|raw| Output { rect: rect(raw), reserved: bar, bar, ..output(raw) });
            desktop.apply(Command::SetOutputs(all.to_vec()));
            for (raw, at) in [1, 2].into_iter().flat_map(|raw| (0..count as usize).map(move |at| (raw, at))) {
                desktop.apply(Command::ActivateWorkspace(row(&desktop, raw)[at]));
                let placement = desktop.placement(o(raw), View::Windows);
                let what = format!("{at} of {count} on {raw}, {width} x {height}: {placement:?}");
                let above = placement.strip.as_ref().map_or(placement.search, |strip| strip.rect);
                let top = bar.top.max(above.y + above.height);
                let cards: Vec<_> = placement.workspaces.iter().map(|(_, card)| *card).collect();
                assert!(cards[at].height > height * 0.17, "{what}");
                for (i, card) in cards.iter().enumerate() {
                    match i.abs_diff(at) {
                        0 => assert!(card.y >= top && card.y + card.height < placement.dash.y, "{what}"),
                        1 => {
                            assert!(card.y >= top && card.y + card.height < placement.dash.y, "{what}");
                            assert!(card.height >= height * 0.025 && card.width >= width * 0.025, "{what}");
                            assert!((card.center().x - cards[at].center().x).abs() < 0.01, "{what}");
                            let apart = (card.center().y - cards[at].center().y).abs();
                            assert!(apart - (card.height + cards[at].height) / 2. >= 20., "{what}");
                        }
                        // The one after that is not half behind the dash.
                        _ => assert!(card.y >= height || card.y + card.height < top, "{what}"),
                    }
                }
            }
        }
    }
}
