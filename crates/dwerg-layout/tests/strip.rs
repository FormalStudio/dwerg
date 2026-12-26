//! Where a strip is, what lies in it, and that it comes back to its place.

#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

mod common;

use common::{
    desktop,
    layouts::{Halves, Row},
    o, output, row,
    tiles::*,
    w, window,
};
use dwerg_layout::{
    Arrangement, Change, Column, Command, Desktop, Event, Field, Follow, Free, Layout, NewWindow, Node, Output, Place,
    Rect, Rules, Side, Size, Spot, Standing, Tiling, WindowState,
};

fn view(desktop: &Desktop) -> f64 {
    desktop.strip(first(desktop)).unwrap().view
}

fn scroll(desktop: &mut Desktop, to: f64) {
    let workspace = first(desktop);
    desktop.apply(Command::Scroll { workspace, to });
}

fn columns(desktop: &Desktop) -> Vec<u32> {
    desktop.arrangement(first(desktop)).unwrap().windows().iter().map(|id| id.raw()).collect()
}

/// A strip of one display that is `width` wide.
fn resize(desktop: &mut Desktop, width: f64) {
    desktop.apply(Command::SetOutput(Output { rect: Rect::new(0., 0., width, 1080.), ..output(1) }));
}

#[test]
fn a_dialog_is_beside_its_window_wherever_the_strip_was() {
    let mut desktop = laid(&Row, 1);
    let dialog = NewWindow { parent: Some(w(1)), size: Size::new(400., 300.), ..window(9) };
    desktop.apply(Command::AddWindow(dialog));
    let way = |desktop: &Desktop| x(desktop, 9).0 - (x(desktop, 1).0 + x(desktop, 1).1) / 2.;
    let was = way(&desktop);
    (2..=8).for_each(|raw| open(&mut desktop, raw));
    assert!(x(&desktop, 9).1 < -4000.);
    assert_eq!(way(&desktop), was);
    for layout in [&Free as &'static dyn Layout, &Halves, &Row, &Free] {
        choose(&mut desktop, layout);
        assert_eq!(way(&desktop), was, "{layout:?}");
    }
    assert_eq!(x(&desktop, 9), (760., 1160.));
}

#[test]
fn a_dialog_that_loses_its_window_far_away_comes_into_the_picture() {
    let mut desktop = laid(&Row, 1);
    desktop.apply(Command::AddWindow(NewWindow { parent: Some(w(1)), size: Size::new(400., 300.), ..window(9) }));
    (2..=8).for_each(|raw| open(&mut desktop, raw));
    let mut other = desktop.clone();
    desktop.apply(Command::RemoveWindow(w(1)));
    assert_eq!(x(&desktop, 9), (0., 400.));
    other.apply(Command::SetParent { window: w(9), parent: None });
    assert_eq!(x(&other, 9), (0., 400.));
}

#[test]
fn a_fullscreen_column_that_was_swiped_away_covers_no_panel() {
    let mut desktop = laid(&Row, 3);
    state(&mut desktop, 3, WindowState { fullscreen: true, ..Default::default() });
    let on = first(&desktop);
    assert!(desktop.is_over_panel(w(3)));
    let changes = desktop.apply(Command::Scroll { workspace: on, to: 0. });
    assert!(!desktop.is_over_panel(w(3)) && desktop.focus() != Some(w(3)));
    assert!(changes.contains(&Change::Stacking(on)), "{changes:?}");
    desktop.apply(Command::ActivateWindow(w(3)));
    assert!(desktop.is_over_panel(w(3)));
}

#[test]
fn the_strip_comes_back_after_a_smaller_display() {
    let mut desktop = laid(&Row, 6);
    desktop.apply(Command::ActivateWindow(w(3)));
    scroll(&mut desktop, 960.);
    desktop.apply(Command::ActivateWindow(w(3)));
    let was = (view(&desktop), x(&desktop, 3));
    assert_eq!(was, (960., (960., 1920.)));
    resize(&mut desktop, 1100.);
    assert_eq!(x(&desktop, 3), (550., 1100.));
    resize(&mut desktop, 1920.);
    assert_eq!((view(&desktop), x(&desktop, 3)), was);
    // The user moved it meanwhile, so that is its place.
    resize(&mut desktop, 1100.);
    let to = view(&desktop) + 550.;
    scroll(&mut desktop, to);
    assert_eq!(x(&desktop, 3), (0., 550.));
    resize(&mut desktop, 1920.);
    assert_eq!(x(&desktop, 3), (0., 960.));
}

#[test]
fn the_strip_comes_back_with_a_column_that_was_minimized() {
    let mut desktop = laid(&Row, 6);
    desktop.apply(Command::ActivateWindow(w(3)));
    let was = view(&desktop);
    let back = |desktop: &mut Desktop, raw| {
        minimized(desktop, raw, true);
        desktop.apply(Command::ActivateWindow(w(raw)));
    };
    back(&mut desktop, 3);
    assert_eq!(view(&desktop), was);
    // While its own column is away the others stay where they were, however often they go.
    for raw in [1, 3, 2, 3] {
        desktop.apply(Command::ActivateWindow(w(raw)));
    }
    let was = view(&desktop);
    assert_eq!((x(&desktop, 2), x(&desktop, 3)), ((0., 960.), (960., 1920.)));
    minimized(&mut desktop, 3, true);
    let without = view(&desktop);
    assert_eq!(x(&desktop, 2), (0., 960.));
    minimized(&mut desktop, 1, true);
    minimized(&mut desktop, 1, false);
    assert_eq!(view(&desktop), without);
    desktop.apply(Command::ActivateWindow(w(3)));
    assert_eq!(view(&desktop), was);
}

#[test]
fn the_side_that_is_not_pulled_stays_also_when_another_column_has_the_focus() {
    let mut desktop = laid(&Row, 6);
    desktop.apply(Command::ActivateWindow(w(3)));
    desktop.apply(Command::ActivateWindow(w(4)));
    assert_eq!((x(&desktop, 3), x(&desktop, 4)), ((0., 960.), (960., 1920.)));
    pull(&mut desktop, 3, RIGHT, 700., 0.);
    assert_eq!((x(&desktop, 3), x(&desktop, 4)), ((0., 700.), (700., 1660.)));
    pull(&mut desktop, 3, LEFT, 200., 0.);
    assert_eq!((x(&desktop, 3), x(&desktop, 4)), ((200., 700.), (700., 1660.)));
}

#[test]
fn a_column_in_the_hand_keeps_its_width_on_another_strip() {
    let mut desktop = laid(&Row, 3);
    pull(&mut desktop, 3, RIGHT, 1500., 0.);
    assert_eq!(x(&desktop, 3), (1380., 1920.));
    let there = row(&desktop, 1)[1];
    desktop.apply(Command::Hold(Some(w(3))));
    desktop.apply(Command::Put { window: w(3), on: there, spot: Spot::At(Place::Column(0)) });
    let (left, right) = x(&desktop, 3);
    assert_eq!((desktop.window(w(3)).unwrap().workspace, right - left), (there, 540.));
}

#[test]
fn a_column_goes_where_the_user_points_among_those_there_are_to_see() {
    let mut desktop = laid(&Row, 5);
    minimized(&mut desktop, 2, true);
    put(&mut desktop, 5, Spot::At(Place::Column(1)));
    assert_eq!(columns(&desktop), [1, 2, 5, 3, 4]);
    // To see are 1, 5, 3, 4: in front of 3, which is the third for as long as 1 is still there.
    put(&mut desktop, 1, Spot::At(Place::Column(2)));
    assert_eq!(columns(&desktop), [2, 5, 1, 3, 4]);
    put(&mut desktop, 5, Spot::At(Place::Column(9)));
    assert_eq!(columns(&desktop), [2, 1, 3, 4, 5]);
    // In front of itself is where it is.
    put(&mut desktop, 3, Spot::At(Place::Column(1)));
    assert_eq!(columns(&desktop), [2, 1, 3, 4, 5]);
}

#[test]
fn a_dialog_of_a_dialog_goes_along_when_both_windows_move_at_once() {
    let mut desktop = laid(&Halves, 0);
    open(&mut desktop, 5);
    let small = |raw, parent| NewWindow { parent: Some(w(parent)), size: Size::new(400., 300.), ..window(raw) };
    desktop.apply(Command::AddWindow(NewWindow { floats: Some(false), ..small(4, 5) }));
    desktop.apply(Command::AddWindow(small(3, 4)));
    let way = |desktop: &Desktop| x(desktop, 3).0 - (x(desktop, 4).0 + x(desktop, 4).1) / 2.;
    assert_eq!((placed(&desktop, 5), way(&desktop)), (vec![4, 5], -200.));
    desktop.apply(Command::SetFloating { window: w(4), floats: true });
    assert_eq!((placed(&desktop, 5), x(&desktop, 5), way(&desktop)), (vec![5], (0., 1920.), -200.));
}

/// Columns with these widths, over and over.
#[derive(Debug)]
struct Widths(&'static [f64]);

impl Layout for Widths {
    fn name(&self) -> &str {
        "widths"
    }

    fn next(&self, last: Arrangement, event: &Event, _: &Field) -> Arrangement {
        let mut windows = last.windows();
        if let Event::Opened(id) = *event {
            windows.push(id);
        }
        let column = |(at, id)| Column { width: self.0[at % self.0.len()], by_hand: false, node: Node::Window(id) };
        Arrangement::Strip(windows.into_iter().enumerate().map(column).collect())
    }
}

#[test]
fn a_column_has_its_width_by_itself_and_those_that_share_the_area_fit() {
    const THIRD: f64 = 1. / 3.;
    static ALL: [Widths; 3] =
        [Widths(&[THIRD, 1. - THIRD]), Widths(&[THIRD, THIRD, THIRD]), Widths(&[0.22, 0.28, 0.22, 0.28])];
    let wide = |desktop: &Desktop, raw| x(desktop, raw).1 - x(desktop, raw).0;
    for (layout, width) in ALL.iter().flat_map(|layout| [2560., 1366., 3440., 1920., 1001.].map(|w| (layout, w))) {
        for gap in [0., 5., 7., 8.] {
            let count = layout.0.len() as u32;
            let mut desktop = with(Tiling { layout, gap, outer_gap: gap, ..Tiling::default() }, 0);
            resize(&mut desktop, width);
            (1..=count).for_each(|raw| open(&mut desktop, raw));
            let about = format!("{layout:?} on {width} with {gap}");
            // All of them are in the picture, and less than a pixel for each is open at the end.
            let open_at_end = width - gap - x(&desktop, count).1;
            assert!(
                x(&desktop, 1).0 == gap && (0. ..f64::from(count)).contains(&open_at_end),
                "{about}: {open_at_end}"
            );
            assert_eq!(desktop.strip(first(&desktop)).unwrap().stops, [0.], "{about}");
            let was: Vec<_> = (1..=count).map(|raw| wide(&desktop, raw)).collect();
            (count + 1..=2 * count).for_each(|raw| open(&mut desktop, raw));
            for raw in 1..=2 * count {
                assert_eq!(x(&desktop, raw).0.fract(), 0., "{about}");
                assert!(raw == 2 * count || x(&desktop, raw).1 + gap == x(&desktop, raw + 1).0, "{about}");
                assert_eq!(was[(raw - 1) as usize % was.len()], wide(&desktop, raw), "{about}");
            }
        }
    }
}

#[test]
fn a_narrow_column_stays_as_it_is_when_another_opens() {
    let mut desktop = laid(&Row, 0);
    resize(&mut desktop, 5120.);
    (1..=2).for_each(|raw| open(&mut desktop, raw));
    pull(&mut desktop, 1, RIGHT, 0., 0.);
    let wide = |desktop: &Desktop| x(desktop, 1).1 - x(desktop, 1).0;
    assert_eq!(wide(&desktop), 200.);
    open(&mut desktop, 3);
    assert_eq!(wide(&desktop), 200.);
}

#[test]
fn an_outer_edge_is_where_the_pointer_is_and_the_strip_goes_back_at_the_end() {
    let mut desktop = laid(&Row, 4);
    assert_eq!(x(&desktop, 4), (960., 1920.));
    for to in [1900., 1800., 1700., 1700., 1700.] {
        step(&mut desktop, 4, RIGHT, to, 0.);
        assert_eq!((x(&desktop, 4), x(&desktop, 3)), ((960., to), (0., 960.)));
    }
    let on = first(&desktop);
    assert!(desktop.apply(Command::EndPull).contains(&Change::Place(w(4))));
    assert_eq!((x(&desktop, 4), x(&desktop, 3)), ((1180., 1920.), (220., 1180.)));
    // And that is its place from now on.
    let was = view(&desktop);
    desktop.apply(Command::AddWindow(NewWindow { focus: false, ..window(5) }));
    assert_eq!((view(&desktop), desktop.strip(on).unwrap().columns.len()), (was, 5));

    desktop.apply(Command::ActivateWindow(w(1)));
    for to in [50., 200., 200.] {
        step(&mut desktop, 1, LEFT, to, 0.);
        assert_eq!((x(&desktop, 1), x(&desktop, 2).0), ((to, 960.), 960.));
    }
    desktop.apply(Command::EndPull);
    assert_eq!(x(&desktop, 1), (0., 760.));
}

#[test]
fn a_lone_column_is_as_wide_as_it_was_pulled_whatever_the_steps() {
    for steps in [vec![1500.], vec![1910., 1700., 1500.], (0..=42).map(|i| 1920. - 10. * f64::from(i)).collect()] {
        let mut desktop = laid(&Row, 1);
        steps.iter().for_each(|to| step(&mut desktop, 1, RIGHT, *to, 0.));
        assert_eq!(x(&desktop, 1), (0., 1500.));
        // Past the smallest size and back is as if it had not been there.
        step(&mut desktop, 1, RIGHT, -400., 0.);
        assert_eq!(x(&desktop, 1), (0., 200.));
        step(&mut desktop, 1, RIGHT, 1500., 0.);
        assert_eq!(x(&desktop, 1), (0., 1500.));
        desktop.apply(Command::EndPull);
        assert_eq!(x(&desktop, 1), (210., 1710.));
    }
}

#[test]
fn a_pull_goes_on_when_a_window_opens_meanwhile() {
    let mut desktop = laid(&Row, 4);
    step(&mut desktop, 4, RIGHT, 1700., 0.);
    desktop.apply(Command::AddWindow(NewWindow { focus: false, ..window(5) }));
    assert_eq!((x(&desktop, 4), x(&desktop, 5)), ((960., 1700.), (1700., 2660.)));
    step(&mut desktop, 4, RIGHT, 1600., 0.);
    assert_eq!((x(&desktop, 4), x(&desktop, 5)), ((960., 1600.), (1600., 2560.)));
}

#[test]
fn the_strip_shows_the_column_that_has_the_focus_after_a_dialog_was_minimized() {
    let mut desktop = laid(&Row, 1);
    desktop.apply(Command::AddWindow(NewWindow { parent: Some(w(1)), size: Size::new(400., 300.), ..window(9) }));
    (2..=5).for_each(|raw| open(&mut desktop, raw));
    desktop.apply(Command::ActivateWindow(w(9)));
    assert_eq!(x(&desktop, 1), (0., 960.));
    minimized(&mut desktop, 9, true);
    let focus = desktop.focus().unwrap();
    let (left, right) = x(&desktop, focus.raw());
    assert!(left >= 0. && right <= 1920., "{focus:?} at {left}");
}

#[test]
fn a_dialog_that_nobody_sees_does_not_say_where_the_strip_is() {
    let mut desktop = desktop(2, Rules { tiling: Tiling { layout: &Row, ..Tiling::default() }, ..Rules::default() });
    (1..=5).for_each(|raw| open(&mut desktop, raw));
    desktop.apply(Command::AddWindow(NewWindow { parent: Some(w(1)), size: Size::new(400., 300.), ..window(9) }));
    desktop.apply(Command::AddWindow(NewWindow { output: Some(o(2)), ..window(6) }));
    assert_eq!((desktop.focus(), x(&desktop, 1)), (Some(w(6)), (0., 960.)));
    minimized(&mut desktop, 9, true);
    assert_eq!((desktop.focus(), x(&desktop, 5)), (Some(w(6)), (960., 1920.)));
}

#[test]
fn a_strip_of_windows_in_no_list_stays_where_it_was_pulled() {
    let mut desktop = laid(&Row, 0);
    let add = |raw| Command::AddWindow(NewWindow { standing: Standing::Drawn, floats: Some(false), ..window(raw) });
    (1..=3).for_each(|raw| drop(desktop.apply(add(raw))));
    let first = desktop.strip(first(&desktop)).unwrap().columns[0].windows[0].raw();
    pull(&mut desktop, first, LEFT, -300., 0.);
    assert_eq!(x(&desktop, first), (-300., 960.));
    desktop.apply(add(4));
    assert_eq!(x(&desktop, first), (-300., 960.));
}

#[test]
fn a_column_is_as_wide_as_the_widest_of_its_windows_also_beside_a_maximized_one() {
    let mut desktop = laid(&Row, 1);
    open_large(&mut desktop, 2, 2400., 0.);
    open(&mut desktop, 3);
    put(&mut desktop, 1, Spot::At(Place::Beside(w(2), Side::Top)));
    state(&mut desktop, 1, WindowState { maximized: true, ..WindowState::default() });
    assert_eq!(x(&desktop, 3).0, x(&desktop, 2).1);
}

#[test]
fn a_pressed_column_comes_into_view_when_the_hand_is_up() {
    for follow in [Follow::Least, Follow::Centre] {
        let mut desktop = with(Tiling { layout: &Row, follow, ..Tiling::default() }, 6);
        // The third one is at the right with a part of it out of the picture.
        let right = x(&desktop, 2).1;
        pull(&mut desktop, 2, RIGHT, right + 200., 0.);
        desktop.apply(Command::ActivateWindow(w(2)));
        let left = x(&desktop, 2).0 + view(&desktop);
        scroll(&mut desktop, left);
        let was = (view(&desktop), x(&desktop, 3));
        assert!(was.1.0 < 1920. && was.1.1 > 1920., "{was:?}");
        let mut other = desktop.clone();
        other.apply(Command::ActivateWindow(w(3)));

        desktop.apply(Command::Press(w(3)));
        assert_eq!((desktop.focus(), view(&desktop), x(&desktop, 3)), (Some(w(3)), was.0, was.1));
        // Nor when something else happens meanwhile.
        desktop.apply(Command::AddWindow(NewWindow { focus: false, ..window(9) }));
        desktop.apply(Command::RemoveWindow(w(1)));
        assert_eq!(x(&desktop, 3), was.1);
        desktop.apply(Command::EndPress);
        other.apply(Command::AddWindow(NewWindow { focus: false, ..window(9) }));
        other.apply(Command::RemoveWindow(w(1)));
        assert_eq!(x(&desktop, 3), x(&other, 3), "{follow:?}");
        assert!(x(&desktop, 3).1 <= 1920. && !desktop.is_pressed());
    }
}

#[test]
fn a_key_moves_the_strip_also_while_a_button_is_down() {
    let mut desktop = laid(&Row, 6);
    desktop.apply(Command::Press(w(5)));
    desktop.apply(Command::ActivateWindow(w(1)));
    assert_eq!(x(&desktop, 1).0, 0.);
    desktop.apply(Command::Press(w(2)));
    let to = desktop.strip(first(&desktop)).unwrap().stops[3];
    scroll(&mut desktop, to);
    assert_eq!(view(&desktop), to);
}

#[test]
fn a_column_that_lands_is_held_by_no_hand_any_more() {
    let mut desktop = laid(&Row, 6);
    let workspace = first(&desktop);
    desktop.apply(Command::Press(w(6)));
    desktop.apply(Command::Hold(Some(w(6))));
    desktop.apply(Command::Drift { workspace, to: 0. });
    assert_eq!(view(&desktop), 0.);
    put(&mut desktop, 6, Spot::At(Place::Beside(w(1), Side::Right)));
    let lies = |desktop: &Desktop| (x(desktop, 1), x(desktop, 6));
    assert_eq!(lies(&desktop), ((0., 960.), (960., 1920.)));
    // Something else happens before the button is up.
    desktop.apply(Command::RemoveWindow(w(5)));
    assert_eq!(lies(&desktop), ((0., 960.), (960., 1920.)));
}

#[test]
fn where_a_strip_centres_a_column_it_does_so_with_one_that_lands() {
    let mut desktop = with(Tiling { layout: &Row, follow: Follow::Centre, ..Tiling::default() }, 6);
    desktop.apply(Command::ActivateWindow(w(3)));
    assert_eq!(x(&desktop, 3), (480., 1440.));
    desktop.apply(Command::Hold(Some(w(3))));
    put(&mut desktop, 3, Spot::At(Place::Beside(w(4), Side::Right)));
    assert_eq!((columns(&desktop), x(&desktop, 3)), (vec![1, 2, 4, 3, 5, 6], (480., 1440.)));
}

#[test]
fn a_column_that_was_out_of_the_picture_lands_between_those_that_are_in_it() {
    let mut desktop = laid(&Row, 6);
    let workspace = first(&desktop);
    desktop.apply(Command::ActivateWindow(w(2)));
    desktop.apply(Command::Press(w(2)));
    desktop.apply(Command::Hold(Some(w(2))));
    desktop.apply(Command::Drift { workspace, to: 1920. });
    assert_eq!(x(&desktop, 3), (0., 960.));
    put(&mut desktop, 2, Spot::At(Place::Beside(w(3), Side::Right)));
    assert_eq!((x(&desktop, 3), x(&desktop, 2)), ((0., 960.), (960., 1920.)));
}
