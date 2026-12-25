//! What a layout is asked, and one that answers later or stops: a plugin.

#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

mod common;

use std::cell::RefCell;

use common::{
    layouts::{Halves, Row},
    output, row,
    tiles::*,
    w, window,
};
use dwerg_layout::{
    Arrangement, Axis, Change, Command, Desktop, Event, Field, Free, Layout, NewWindow, Node, Output, Rect, Rules,
    Size, Tile, Tiling, WindowId, WindowState, WorkspaceId,
};

thread_local! {
    /// What [`Plugin`] was asked on this thread.
    static ASKED: RefCell<Vec<(WorkspaceId, Option<u32>, Event)>> = const { RefCell::new(Vec::new()) };
}

/// Answers like [`Halves`] until it has something better, and notes what it is asked.
#[derive(Debug)]
struct Plugin(&'static str);

impl Layout for Plugin {
    fn name(&self) -> &str {
        "plugin"
    }

    fn id(&self) -> &str {
        self.0
    }

    fn next(&self, last: Arrangement, event: &Event, field: &Field) -> Arrangement {
        ASKED.with_borrow_mut(|asked| asked.push((field.workspace, field.question, *event)));
        Halves.next(last, event, field)
    }
}

const PLUGIN: &Plugin = &Plugin("one");

/// The last question.
fn question() -> u32 {
    ASKED.take().last().unwrap().1.unwrap()
}

/// Two windows beside each other, the first with a share of the width.
fn beside(share: f64, first: u32, second: u32) -> Arrangement {
    let parts = vec![(share, Node::Window(w(first))), (1. - share, Node::Window(w(second)))];
    Arrangement::Fill(Node::Split { axis: Axis::Horizontal, parts })
}

fn answer(desktop: &mut Desktop, question: u32, arrangement: Arrangement, focus: Option<WindowId>) -> Vec<Change> {
    let workspace = first(desktop);
    desktop.apply(Command::Arrange { workspace, question, arrangement, focus })
}

fn take_over(desktop: &mut Desktop, layout: &'static dyn Layout) -> Vec<Change> {
    let workspace = first(desktop);
    desktop.apply(Command::TakeOver { workspace, layout })
}

#[test]
fn a_late_answer_counts_when_nothing_happened_since_it_was_asked() {
    let mut desktop = laid(PLUGIN, 2);
    let last = question();
    let changes = answer(&mut desktop, last, beside(0.25, 2, 1), Some(w(1)));
    assert_eq!((x(&desktop, 2), x(&desktop, 1), desktop.focus()), ((0., 480.), (480., 1920.), Some(w(1))));
    assert!(changes.contains(&Change::Focus(Some(w(1)))), "{changes:?}");
    // It was answered.
    assert_eq!(answer(&mut desktop, last, beside(0.5, 1, 2), None), []);
    // Another window came, or the user pulled a border.
    open(&mut desktop, 3);
    let last = question();
    assert_eq!(answer(&mut desktop, last - 1, beside(0.5, 1, 2), None), []);
    pull(&mut desktop, 2, RIGHT, 700., 0.);
    assert_eq!(answer(&mut desktop, last, beside(0.5, 1, 2), None), []);
    assert_eq!(x(&desktop, 2), (0., 700.));
}

#[test]
fn a_late_answer_is_made_usable_and_takes_no_focus_from_another_workspace() {
    let mut desktop = laid(PLUGIN, 3);
    let last = question();
    // 3 is left out, and 9 is not there.
    answer(&mut desktop, last, beside(0.5, 9, 1), None);
    assert_eq!((placed(&desktop, 3), x(&desktop, 1)), (vec![1], (0., 1920.)));
    assert!(!desktop.floats(w(3)));
    // The next thing the layout hears of has it take them in again.
    open(&mut desktop, 4);
    assert_eq!(placed(&desktop, 4), [1, 4]);
    desktop.apply(Command::RemoveWindow(w(4)));
    assert_eq!(placed(&desktop, 3), [1, 2, 3]);
    let last = question();
    let other = row(&desktop, 1)[1];
    desktop.apply(Command::ActivateWorkspace(other));
    answer(&mut desktop, last, beside(0.5, 1, 2), Some(w(1)));
    assert_eq!((x(&desktop, 1), desktop.focus()), ((0., 960.), None));
}

#[test]
fn a_question_that_nothing_happened_for_has_no_number() {
    let mut desktop = laid(PLUGIN, 1);
    let on = first(&desktop);
    let last = question();
    assert_eq!(desktop.first_size(&window(2)), Some(Size::new(960., 1048.)));
    assert_eq!(ASKED.take(), [(on, None, Event::Opened(w(2)))]);
    // So the answer to the one before is still in time.
    assert!(!answer(&mut desktop, last, Arrangement::Fill(Node::Hole), None).is_empty());
    let there = row(&desktop, 1)[1];
    desktop.apply(Command::SetLayout { workspace: there, layout: Some(PLUGIN) });
    desktop.apply(Command::ActivateWorkspace(there));
    ASKED.take();
    open(&mut desktop, 2);
    assert!(matches!(ASKED.take()[..], [(on, Some(_), Event::Opened(_))] if on == there));
}

#[test]
fn another_layout_goes_on_with_what_is_on_the_screen() {
    let mut desktop = laid(&Halves, 3);
    let on = first(&desktop);
    // On its shelf the plugin has other shares.
    choose(&mut desktop, PLUGIN);
    choose(&mut desktop, &Halves);
    pull(&mut desktop, 1, RIGHT, 1300., 0.);
    let was: Vec<_> = desktop.all_windows().cloned().collect();
    assert_eq!(take_over(&mut desktop, PLUGIN), [Change::Workspace(on)]);
    assert!(desktop.all_windows().eq(&was) && desktop.layout(on) == Some(PLUGIN));
    // It is asked from now on, and nothing else that happens brings the other one back.
    ASKED.take();
    open(&mut desktop, 4);
    assert_eq!(ASKED.take().len(), 1);
    desktop.apply(Command::RemoveWindow(w(4)));
    assert_eq!((x(&desktop, 1), desktop.layout(on)), ((0., 1300.), Some(PLUGIN as &dyn Layout)));
    // Back in the same way, and nothing moves.
    assert_eq!(take_over(&mut desktop, &Halves), [Change::Workspace(on)]);
    assert_eq!((x(&desktop, 1), desktop.layout(on)), ((0., 1300.), Some(&Halves as &dyn Layout)));
    // Free windows have nothing that a layout could go on with.
    assert_eq!(take_over(&mut desktop, &Free), []);
}

#[test]
fn whoever_took_over_goes_when_the_user_chooses() {
    let mut desktop = laid(&Halves, 2);
    let on = first(&desktop);
    choose(&mut desktop, PLUGIN);
    pull(&mut desktop, 1, RIGHT, 1300., 0.);
    take_over(&mut desktop, &Halves);
    assert_eq!((x(&desktop, 1), desktop.layout(on)), ((0., 1300.), Some(&Halves as &dyn Layout)));
    choose(&mut desktop, &Row);
    assert_eq!((desktop.layout(on), x(&desktop, 1).1 - x(&desktop, 1).0), (Some(&Row as &dyn Layout), 960.));
}

#[test]
fn two_layouts_with_one_name_are_two() {
    static OTHER: Plugin = Plugin("other");
    let mut desktop = laid(PLUGIN, 2);
    let workspace = first(&desktop);
    pull(&mut desktop, 1, RIGHT, 1300., 0.);
    let changes = desktop.apply(Command::SetLayout { workspace, layout: Some(&OTHER) });
    assert!(changes.contains(&Change::Workspace(workspace)), "{changes:?}");
    assert_eq!(x(&desktop, 1), (0., 960.));
}

#[test]
fn a_layout_hears_of_another_area_and_of_other_limits() {
    let mut desktop = laid(PLUGIN, 2);
    let on = first(&desktop);
    let events = || ASKED.take().into_iter().map(|(_, _, event)| event).collect::<Vec<_>>();
    events();
    desktop.apply(Command::SetOutput(Output { rect: Rect::new(0., 0., 1366., 768.), ..output(1) }));
    assert_eq!(events(), [Event::Area { was: Rect::new(0., 32., 1920., 1048.) }]);
    let limits = |raw, width| Command::SetLimits { window: w(raw), min_size: Size::new(width, 0.), max_size: None };
    desktop.apply(limits(2, 300.));
    assert_eq!(events(), [Event::Limits(w(2))]);
    desktop.apply(limits(2, 300.));
    assert_eq!(events(), []);
    // Nothing that has nothing to do with it is asked.
    desktop.apply(Command::ActivateWindow(w(1)));
    pull(&mut desktop, 1, RIGHT, 700., 0.);
    minimized(&mut desktop, 1, true);
    assert_eq!((events(), desktop.layout(on)), (vec![], Some(PLUGIN as &dyn Layout)));
    let left = desktop.tile(w(2));
    assert_eq!(left, None::<Tile>);
}

#[test]
fn an_answer_does_not_count_when_the_layout_was_another_one_meanwhile() {
    let mut desktop = laid(&Row, 2);
    ASKED.take();
    choose(&mut desktop, PLUGIN);
    let last = question();
    choose(&mut desktop, &Row);
    let was: Vec<_> = desktop.all_windows().cloned().collect();
    assert_eq!(answer(&mut desktop, last, beside(0.3, 1, 2), None), []);
    assert!(desktop.all_windows().eq(&was) && desktop.strip(first(&desktop)).is_some());
    choose(&mut desktop, PLUGIN);
    assert_eq!(answer(&mut desktop, last, beside(0.3, 1, 2), None), []);
}

#[test]
fn an_answer_does_not_undo_what_the_user_did_meanwhile() {
    let limits = Command::SetLimits { window: w(2), min_size: Size::new(300., 0.), max_size: None };
    let float = |floats| Command::SetFloating { window: w(1), floats };
    let minimize = |minimized| {
        let state = WindowState { minimized, ..WindowState::default() };
        Command::SetState { window: w(1), state }
    };
    let ways = [
        (Some(float(true)), float(false)),
        (Some(minimize(true)), minimize(false)),
        (None, float(true)),
        (None, limits),
        (None, Command::ActivateWindow(w(2))),
        (None, Command::RemoveWindow(w(1))),
    ];
    for (first, then) in ways {
        let mut desktop = laid(PLUGIN, 2);
        desktop.apply(Command::ActivateWindow(w(1)));
        first.into_iter().for_each(|command| drop(desktop.apply(command)));
        open(&mut desktop, 3);
        let last = question();
        desktop.apply(then.clone());
        assert_eq!(answer(&mut desktop, last, beside(0.3, 2, 3), None), [], "{then:?}");
    }
    // What has nothing to do with it changes nothing.
    let mut desktop = laid(PLUGIN, 2);
    let last = question();
    desktop.apply(Command::AddWindow(NewWindow { floats: Some(true), focus: false, ..window(9) }));
    assert!(!answer(&mut desktop, last, beside(0.3, 1, 2), None).is_empty());
}

#[test]
fn an_answer_takes_no_focus_from_another_display() {
    let tiling = Tiling { layout: PLUGIN, ..Tiling::default() };
    let mut desktop = common::desktop(2, Rules { tiling, ..Rules::default() });
    (1..=2).for_each(|raw| open(&mut desktop, raw));
    let (on, last) = (first(&desktop), question());
    assert_eq!(desktop.window(w(1)).unwrap().workspace, on);
    let there = row(&desktop, 2)[0];
    desktop.apply(Command::ActivateWorkspace(there));
    let (output, focus) = (desktop.output_in_use(), desktop.focus());
    let arrangement = beside(0.3, 1, 2);
    desktop.apply(Command::Arrange { workspace: on, question: last, arrangement, focus: Some(w(1)) });
    assert_eq!((x(&desktop, 1), desktop.output_in_use(), desktop.focus()), ((0., 576.), output, focus));
}

#[test]
fn a_layout_hears_of_limits_that_changed_while_it_was_put_away() {
    let mut desktop = laid(PLUGIN, 2);
    choose(&mut desktop, &Row);
    let limits = |width| Command::SetLimits { window: w(2), min_size: Size::new(width, 0.), max_size: None };
    desktop.apply(limits(300.));
    ASKED.take();
    choose(&mut desktop, PLUGIN);
    let events = || ASKED.take().into_iter().map(|(_, _, event)| event).collect::<Vec<_>>();
    assert_eq!(events(), [Event::Limits(w(2))]);
    choose(&mut desktop, &Row);
    choose(&mut desktop, PLUGIN);
    assert_eq!(events(), []);
}

#[test]
fn a_layout_hears_of_a_window_that_finds_no_room_when_it_comes_back() {
    let mut desktop = laid(PLUGIN, 2);
    minimized(&mut desktop, 1, true);
    ASKED.take();
    minimized(&mut desktop, 1, false);
    assert_eq!(ASKED.take(), []);
    minimized(&mut desktop, 2, true);
    let limits = |raw, width| Command::SetLimits { window: w(raw), min_size: Size::new(width, 0.), max_size: None };
    desktop.apply(limits(1, 1000.));
    desktop.apply(limits(2, 1000.));
    ASKED.take();
    minimized(&mut desktop, 2, false);
    let events: Vec<_> = ASKED.take().into_iter().map(|(_, _, event)| event).collect();
    assert_eq!((placed(&desktop, 2), events), (vec![1], vec![Event::Limits(w(2))]));
    // Once is enough.
    desktop.apply(Command::ActivateWindow(w(1)));
    assert_eq!(ASKED.take(), []);
}

#[test]
fn an_answer_with_free_windows_is_none() {
    let mut desktop = laid(PLUGIN, 2);
    let last = question();
    assert_eq!(answer(&mut desktop, last, Arrangement::default(), Some(w(1))), []);
    assert_eq!(placed(&desktop, 2), [1, 2]);
}
