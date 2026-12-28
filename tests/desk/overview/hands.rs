//! What a hand does and what the shell hears of it: keys, fingers, the pointer on the previews.

use dwerg_comp::control::Touch;

use super::*;
use crate::windows::{app, rgba};

const CLOSED: &str = "Overview { state: Value(Closed) }";
const WINDOWS: &str = "Overview { state: Value(Windows) }";
const APPS: &str = "Overview { state: Value(Apps) }";

fn settled(state: &str) -> String {
    state.replace("Overview", "OverviewSettled")
}

/// Where the last frame of an output has a window.
fn place(desk: &Desk, window: u32) -> Option<[f64; 4]> {
    let report = desk.report();
    let places =
        report.frames.iter().rev().find_map(|frame| frame.places.iter().find(|(id, _)| *id == window).copied());
    places.map(|(_, place)| place)
}

fn middle(place: [f64; 4]) -> (f64, f64) {
    (place[0] + place[2] / 2., place[1] + place[3] / 2.)
}

fn active(desk: &Desk) -> u32 {
    desk.report().windows.last().unwrap().0
}

fn super_and(desk: &Desk, code: u32) {
    key(desk, SUPER, true);
    key(desk, code, true);
    key(desk, code, false);
    key(desk, SUPER, false);
}

#[test]
fn super_opens_goes_on_to_the_apps_and_closes() {
    let desk = Desk::start(&["640x480"]);
    let (mut shell, model) = follower(&desk);
    tap(&desk);
    rest(&desk);
    tap(&desk);
    rest(&desk);
    assert_eq!(told(&mut shell, &model), [WINDOWS.into(), settled(WINDOWS), CLOSED.into(), settled(CLOSED)]);
    shell.forget();
    tap(&desk);
    desk.advance(ms(100));
    tap(&desk);
    rest(&desk);
    tap(&desk);
    rest(&desk);
    let expected = [WINDOWS.into(), APPS.into(), settled(APPS), CLOSED.into(), settled(CLOSED)];
    assert_eq!(told(&mut shell, &model), expected);
    shell.forget();
    // With another key, or a button of the mouse, it is no tap. X is bound to nothing.
    super_and(&desk, 45);
    key(&desk, SUPER, true);
    button(&desk, true);
    button(&desk, false);
    key(&desk, SUPER, false);
    rest(&desk);
    assert!(told(&mut shell, &model).is_empty());
}

#[test]
fn a_swipe_that_turns_half_way_is_told_both_ways_and_settles_once() {
    let desk = Desk::start(&["640x480"]);
    let (mut shell, model) = follower(&desk);
    fingers(&desk);
    desk.swipe_by((0., -200.), ms(160));
    assert_eq!(told(&mut shell, &model), [WINDOWS]);
    desk.swipe_by((0., 100.), ms(80));
    assert_eq!(told(&mut shell, &model), [WINDOWS, CLOSED]);
    desk.swipe_by((0., -40.), ms(64));
    desk.swipe_by((0., 60.), ms(48));
    lift(&desk);
    rest(&desk);
    assert_eq!(told(&mut shell, &model), [WINDOWS, CLOSED, WINDOWS, CLOSED, &settled(CLOSED)]);
}

#[test]
fn fingers_lifted_the_other_way_than_they_went_last_are_told() {
    let desk = Desk::start(&["640x480"]);
    let (mut shell, model) = follower(&desk);
    fingers(&desk);
    desk.swipe_by((0., -270.), ms(400));
    // Back a little, and still: the nearest place is the overview all the same.
    desk.swipe_by((0., 20.), ms(80));
    desk.advance(ms(300));
    lift(&desk);
    rest(&desk);
    assert_eq!(told(&mut shell, &model), [WINDOWS, CLOSED, WINDOWS, &settled(WINDOWS)]);
}

/// The first 16 pixels only say which way, so these are exactly as many back.
#[test]
fn fingers_that_stop_at_a_view_are_not_on_their_way_to_the_next_one() {
    let desk = Desk::start(&["640x480"]);
    let (mut shell, model) = follower(&desk);
    view(&desk, 1);
    rest(&desk);
    shell.sync();
    shell.forget();
    fingers(&desk);
    desk.swipe_by((0., 166.), ms(160));
    desk.swipe_by((0., -150.), ms(160));
    desk.advance(ms(120));
    lift(&desk);
    rest(&desk);
    assert_eq!(told(&mut shell, &model), [CLOSED.into(), WINDOWS.into(), settled(WINDOWS)]);
}

#[test]
fn fingers_go_from_the_windows_to_the_apps_and_never_over_a_view() {
    let desk = Desk::start(&["640x480"]);
    let (mut shell, model) = follower(&desk);
    fingers(&desk);
    desk.swipe_by((0., -2000.), ms(400));
    lift(&desk);
    rest(&desk);
    assert_eq!(told(&mut shell, &model), [WINDOWS.into(), settled(WINDOWS)]);
    shell.forget();
    fingers(&desk);
    desk.swipe_by((0., -200.), ms(80));
    lift(&desk);
    rest(&desk);
    assert_eq!(told(&mut shell, &model), [APPS.into(), settled(APPS)]);
}

#[test]
fn a_shell_that_comes_during_a_motion_hears_its_end() {
    let desk = Desk::start(&["640x480"]);
    view(&desk, 1);
    desk.advance(ms(100));
    let mut shell = shell(&desk);
    let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    shell.sync();
    rest(&desk);
    assert_eq!(told(&mut shell, &model), [WINDOWS.into(), settled(WINDOWS)]);
}

fn fill_second(desk: &Desk, app: &mut App) {
    super_and(desk, TWO);
    rest(desk);
    app.window((240, 160), GREEN);
    rest(desk);
    super_and(desk, 2);
    rest(desk);
}

/// Three windows, and the overview half way open.
fn half_open() -> (Desk, App) {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    for color in [RED, GREEN, BLUE] {
        app.window((500, 400), color);
    }
    rest(&desk);
    view(&desk, 1);
    desk.advance(ms(60));
    (desk, app)
}

#[test]
fn a_click_on_a_preview_that_moves_opens_that_window() {
    let (desk, _app) = half_open();
    let (mut shell, model) = follower(&desk);
    assert_eq!(active(&desk), 3);
    // What is seen of the lowest one beside the others, which are in front of it.
    // Well inside of it, since the picture is one of a moment later than the click.
    let picture = desk.capture(1);
    let is_red = |x: u32, y: u32| [0, 40].iter().all(|by| picture.at(x + by, y + by) == rgba(RED));
    let (x, y) = (0..760).flat_map(|y| (0..1240).map(move |x| (x, y))).find(|(x, y)| is_red(*x, *y)).unwrap();
    point(&desk, f64::from(x + 20), f64::from(y + 20));
    button(&desk, true);
    button(&desk, false);
    assert_eq!(active(&desk), 1);
    rest(&desk);
    assert_eq!(told(&mut shell, &model), [CLOSED.into(), settled(CLOSED)]);
}

#[test]
fn a_preview_gets_no_input_and_its_window_does_again_afterwards() {
    let (desk, mut app) = half_open();
    rest(&desk);
    let (x, y) = middle(place(&desk, 2).unwrap());
    app.sync();
    app.forget();
    point(&desk, x, y);
    desk.wheel(0., 1.);
    desk.touch(Touch::Down { finger: 1, x, y });
    desk.touch(Touch::Cancel);
    app.sync();
    assert!(app.told(&app.pointer.clone()).is_empty(), "{:?}", app.told(&app.pointer.clone()));
    assert!(app.told(&app.touch.clone()).is_empty());
    view(&desk, 0);
    rest(&desk);
    let (x, y) = middle(place(&desk, 3).unwrap());
    point(&desk, x, y);
    app.sync();
    assert!(app.told(&app.pointer.clone()).iter().any(|event| event.contains("Enter")));
}

#[test]
fn a_click_or_a_touch_beside_the_previews_closes() {
    let (desk, _app) = half_open();
    let (mut shell, model) = follower(&desk);
    rest(&desk);
    shell.sync();
    shell.forget();
    point(&desk, 640., 795.);
    button(&desk, true);
    assert!(told(&mut shell, &model).is_empty(), "before it is let go");
    desk.control(&Command::ButtonLost { code: crate::windows::LEFT });
    assert!(told(&mut shell, &model).is_empty(), "the mouse was pulled out");
    button(&desk, true);
    button(&desk, false);
    assert_eq!(told(&mut shell, &model), [CLOSED]);
    rest(&desk);
    view(&desk, 1);
    rest(&desk);
    shell.sync();
    shell.forget();
    desk.touch(Touch::Down { finger: 1, x: 640., y: 795. });
    desk.touch(Touch::Up { finger: 1 });
    assert_eq!(told(&mut shell, &model), [CLOSED]);
}

/// The workspace on the first output that the shell was told of last as the one in front.
fn in_front(shell: &mut App, model: &DwergDesktopV1) -> u32 {
    shell.sync();
    let last =
        shell.told(model).into_iter().rfind(|event| event.starts_with("Workspace {") && event.contains("active: 1"));
    let index = last.unwrap().split("index: ").nth(1).unwrap();
    index.split(',').next().unwrap().parse().unwrap()
}

#[test]
fn a_drag_on_the_wallpaper_switches_and_a_short_one_goes_back() {
    let (desk, mut app) = half_open();
    view(&desk, 0);
    rest(&desk);
    fill_second(&desk, &mut app);
    view(&desk, 1);
    rest(&desk);
    let mut shell = shell(&desk);
    let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    assert_eq!(in_front(&mut shell, &model), 0);
    let drag = |by: f64| {
        // Between the previews, the windows are not hit.
        point(&desk, 1000., 795.);
        button(&desk, true);
        for step in 1..=10 {
            desk.advance(ms(16));
            point(&desk, 1000. + by * f64::from(step) / 10., 795.);
        }
        desk.advance(ms(200));
    };
    drag(-700.);
    assert_eq!(in_front(&mut shell, &model), 0, "before it is let go");
    button(&desk, false);
    assert_eq!(in_front(&mut shell, &model), 1);
    rest(&desk);
    drag(200.);
    button(&desk, false);
    rest(&desk);
    assert_eq!(in_front(&mut shell, &model), 1);
    assert!(!told(&mut shell, &model).iter().any(|event| event.contains("Closed")), "a drag is no click");
}

#[test]
fn dragging_the_wallpaper_follows_the_configured_vertical_axis() {
    let desk = Desk::start(&["1280x800"]);
    desk.control(&Command::Settings { toml: "workspaces.free-direction = \"vertical\"".into() });
    let mut app = app(&desk);
    app.window((500, 400), RED);
    fill_second(&desk, &mut app);
    rest(&desk);
    view(&desk, 1);
    rest(&desk);
    let mut shell = shell(&desk);
    let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    assert_eq!(in_front(&mut shell, &model), 0);
    let drag = |x, y| {
        point(&desk, 1100., 700.);
        button(&desk, true);
        desk.advance(ms(16));
        point(&desk, x, y);
        desk.advance(ms(200));
        button(&desk, false);
        rest(&desk);
    };
    drag(200., 700.);
    assert_eq!(in_front(&mut shell, &model), 0);
    drag(1100., 100.);
    assert_eq!(in_front(&mut shell, &model), 1);
    assert!(!told(&mut shell, &model).iter().any(|event| event.contains("Closed")));
}

#[test]
fn a_click_on_the_workspace_beside_the_one_in_front_switches_to_it() {
    let (desk, _app) = half_open();
    rest(&desk);
    let mut shell = shell(&desk);
    let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    shell.sync();
    point(&desk, 1277., 400.);
    button(&desk, true);
    button(&desk, false);
    assert_eq!(in_front(&mut shell, &model), 1);
    assert!(!told(&mut shell, &model).iter().any(|event| event.contains("Closed")));
}

#[test]
fn super_with_a_number_and_a_swipe_go_to_a_workspace() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    app.window((500, 400), RED);
    let mut shell = shell(&desk);
    let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    super_and(&desk, TWO);
    assert_eq!(in_front(&mut shell, &model), 1);
    rest(&desk);
    let swipe = |by: f64, during: u64| {
        fingers(&desk);
        desk.swipe_by((by, 0.), ms(during));
        lift(&desk);
        rest(&desk);
    };
    swipe(60., 40);
    assert_eq!(in_front(&mut shell, &model), 0, "a short and quick one");
    swipe(-100., 800);
    assert_eq!(in_front(&mut shell, &model), 0, "a short and slow one");
    swipe(-260., 800);
    assert_eq!(in_front(&mut shell, &model), 0, "the dynamic spare stays empty");
    super_and(&desk, TWO);
    assert_eq!(in_front(&mut shell, &model), 1);
    assert!(told(&mut shell, &model).iter().all(|event| event.contains("Settled")), "the overview has not moved");
    swipe(300., 600);
    assert_eq!(in_front(&mut shell, &model), 0);
    view(&desk, 1);
    rest(&desk);
    swipe(-300., 600);
    assert_eq!(in_front(&mut shell, &model), 1, "the dynamic spare is reachable in the overview");
}

#[test]
fn swipes_skip_empty_workspaces_on_the_desktop_and_visit_each_in_the_overview() {
    let desk = Desk::start(&["800x600"]);
    desk.control(&Command::Settings { toml: "workspaces.count = 6".into() });
    let mut app = app(&desk);
    let mut shell = shell(&desk);
    let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    for (number, color) in [(2, RED), (5, BLUE)] {
        super_and(&desk, number + 1);
        rest(&desk);
        app.window((300, 200), color);
        rest(&desk);
    }
    let swipe = |by| {
        fingers(&desk);
        desk.swipe_by((by, 0.), ms(600));
        lift(&desk);
        rest(&desk);
    };
    swipe(300.);
    assert_eq!(in_front(&mut shell, &model), 1);
    swipe(-300.);
    assert_eq!(in_front(&mut shell, &model), 4);
    swipe(-300.);
    assert_eq!(in_front(&mut shell, &model), 4);
    view(&desk, 1);
    rest(&desk);
    for index in [3, 2, 1] {
        swipe(300.);
        assert_eq!(in_front(&mut shell, &model), index);
    }
    for index in [2, 3, 4, 5] {
        swipe(-300.);
        assert_eq!(in_front(&mut shell, &model), index);
    }
    swipe(300.);
    assert_eq!(in_front(&mut shell, &model), 4);
    view(&desk, 0);
    rest(&desk);
    // Page Up, Page Down, Home, End, then an explicit Super+3.
    for (code, index) in [(104, 1), (109, 4), (102, 1), (107, 4), (4, 2)] {
        super_and(&desk, code);
        assert_eq!(slides_to(&desk, &mut shell, &model), index);
    }
    swipe(-300.);
    assert_eq!(in_front(&mut shell, &model), 4);
}

#[test]
fn a_cancelled_swipe_goes_back() {
    let desk = Desk::start(&["640x480"]);
    let (mut shell, model) = follower(&desk);
    fingers(&desk);
    desk.swipe_by((0., -250.), ms(80));
    desk.swipe(Swipe::End { cancelled: true });
    rest(&desk);
    assert_eq!(told(&mut shell, &model), [WINDOWS.into(), CLOSED.into(), settled(CLOSED)]);
}

/// The one in front when everything is at rest.
fn slides_to(desk: &Desk, shell: &mut App, model: &DwergDesktopV1) -> u32 {
    rest(desk);
    in_front(shell, model)
}

/// A red window on the first workspace, none on the second, and what follows them.
fn two_workspaces() -> (Desk, App, App, DwergDesktopV1) {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    app.window((500, 400), RED);
    let mut shell = shell(&desk);
    let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    rest(&desk);
    shell.sync();
    shell.forget();
    (desk, app, shell, model)
}

#[test]
fn a_swipe_during_a_drag_on_the_wallpaper_changes_nothing() {
    let (desk, _app, mut shell, model) = two_workspaces();
    view(&desk, 1);
    rest(&desk);
    point(&desk, 1000., 795.);
    button(&desk, true);
    point(&desk, 960., 795.);
    desk.advance(ms(16));
    let held = desk.capture(1);
    fingers(&desk);
    desk.swipe_by((0., 200.), ms(80));
    desk.swipe_by((200., 0.), ms(80));
    assert!(desk.capture(1) == held, "the pointer has it");
    // Nor when the pointer has let go, until the fingers have as well.
    button(&desk, false);
    rest(&desk);
    let before = desk.capture(1);
    desk.swipe_by((-300., 0.), ms(80));
    button(&desk, true);
    point(&desk, 300., 795.);
    assert!(desk.capture(1) == before);
    button(&desk, false);
    lift(&desk);
    rest(&desk);
    assert!(desk.capture(1) == before);
    // The switch is nobody's now: the workspace that is active is the one that is seen.
    super_and(&desk, TWO);
    assert_eq!(slides_to(&desk, &mut shell, &model), 1);
    view(&desk, 0);
    rest(&desk);
    assert_eq!(desk.capture(1).bounds(rgba(RED)), None);
}

#[test]
fn a_drag_during_a_swipe_of_the_overview_leaves_it_to_the_fingers() {
    let (desk, _app, mut shell, model) = two_workspaces();
    fingers(&desk);
    desk.swipe_by((0., -200.), ms(160));
    point(&desk, 1000., 795.);
    button(&desk, true);
    point(&desk, 500., 795.);
    desk.advance(ms(16));
    button(&desk, false);
    lift(&desk);
    rest(&desk);
    assert_eq!(told(&mut shell, &model), [WINDOWS.into(), settled(WINDOWS)]);
    let [x, _, width, _] = desk.capture(1).bounds(rgba(RED)).unwrap();
    assert!((x + width / 2. - 640.).abs() < 2., "its workspace is still in the middle");
}

#[test]
fn an_overview_that_is_caught_stands_still_until_it_is_let_go() {
    let (desk, _app) = half_open();
    let (mut shell, model) = follower(&desk);
    fingers(&desk);
    desk.swipe_by((0., -20.), ms(16));
    desk.advance(ms(16));
    let caught = desk.capture(1);
    rest(&desk);
    assert!(desk.capture(1) == caught, "it moves under the fingers");
    assert!(told(&mut shell, &model).is_empty(), "it is not there yet");
    lift(&desk);
    rest(&desk);
    let last = told(&mut shell, &model);
    assert_eq!(last.iter().filter(|event| event.contains("Settled")).count(), 1, "{last:?}");
}

#[test]
fn of_two_fingers_on_a_screen_the_first_has_the_switch() {
    let (desk, mut app, mut shell, model) = two_workspaces();
    fill_second(&desk, &mut app);
    view(&desk, 1);
    rest(&desk);
    let to = |finger: u32, x: f64| desk.touch(Touch::Move { finger, x, y: 795. });
    desk.touch(Touch::Down { finger: 1, x: 1000., y: 795. });
    to(1, 900.);
    desk.advance(ms(16));
    let held = desk.capture(1);
    desk.touch(Touch::Down { finger: 2, x: 300., y: 795. });
    to(2, 310.);
    point(&desk, 640., 795.);
    desk.touch(Touch::Up { finger: 2 });
    desk.advance(ms(16));
    assert!(desk.capture(1) == held, "only the first finger moves it, and ends it");
    to(1, 300.);
    desk.advance(ms(200));
    desk.touch(Touch::Up { finger: 1 });
    assert_eq!(slides_to(&desk, &mut shell, &model), 1);
}

#[test]
fn a_swipe_that_goes_nowhere_shows_and_tells_nothing() {
    for still in [false, true] {
        let desk = Desk::start(&["640x480"]);
        desk.control(&Command::Settings { toml: format!("[motion]\nreduced = {still}") });
        let (mut shell, model) = follower(&desk);
        for to in [0, 1] {
            view(&desk, to);
            rest(&desk);
            shell.sync();
            shell.forget();
            let before = desk.capture(1);
            fingers(&desk);
            desk.swipe_by((0., -17.), ms(16));
            if still {
                // A part of the way, which is not enough.
                desk.swipe_by((0., -40.), ms(300));
                desk.advance(ms(300));
            }
            lift(&desk);
            for _ in 0..20 {
                desk.advance(ms(16));
                assert!(desk.capture(1) == before, "from {to}, still: {still}");
            }
            assert!(told(&mut shell, &model).is_empty());
        }
    }
}

#[test]
fn reduced_motion_that_comes_or_goes_under_the_fingers_leaves_nothing_half_way() {
    let still = |desk: &Desk, still: bool| {
        desk.control(&Command::Settings { toml: format!("[motion]\nreduced = {still}") });
    };
    // Up from the desktop or down from the windows, on to the other view or back.
    for (from, up) in [(0, -1.), (1, 1.)] {
        for goes_on in [true, false] {
            for before in [false, true] {
                let what = format!("from {from}, goes on: {goes_on}, reduced before: {before}");
                let desk = Desk::start(&["1280x800"]);
                let mut app = app(&desk);
                app.window((600, 400), RED);
                let (mut shell, model) = follower(&desk);
                let to = if goes_on { 1 - from } else { from };
                view(&desk, to);
                rest(&desk);
                let expected = desk.capture(1);
                view(&desk, from);
                rest(&desk);
                still(&desk, before);
                shell.sync();
                shell.forget();
                fingers(&desk);
                desk.swipe_by((0., up * 100.), ms(160));
                still(&desk, !before);
                let more = if goes_on { 140. } else { -30. };
                desk.swipe_by((0., up * more), ms(160));
                desk.advance(ms(300));
                lift(&desk);
                rest(&desk);
                assert!(desk.capture(1) == expected, "{what}");
                let events = told(&mut shell, &model);
                let settled = events.iter().filter(|event| event.contains("Settled")).count();
                assert_eq!(settled, 1, "{what}: {events:?}");
                assert_eq!(events.last(), Some(&settled_at(to)), "{what}");
            }
        }
    }
}

fn settled_at(view: u32) -> String {
    settled(if view == 0 { CLOSED } else { WINDOWS })
}

#[test]
fn the_wallpaper_covers_both_ends_of_a_vertical_switch() {
    let desk = Desk::start(&["800x600"]);
    desk.control(&Command::Settings { toml: "workspaces.count = 2\nworkspaces.free-direction = 'vertical'".into() });
    let paper = [240, 240, 240, 255];
    super::wallpaper::hang(&desk, "paper.png", (800, 600), |_, _| paper);
    super::wallpaper::becomes(&desk, 1, (400, 300), paper);
    for (dy, y) in [(240., 2), (-240., 597)] {
        if dy < 0. {
            super_and(&desk, TWO);
            rest(&desk);
        }
        fingers(&desk);
        desk.swipe_by((0., dy), ms(200));
        desk.advance(ms(32));
        assert_eq!(desk.capture(1).at(400, y), paper);
        lift(&desk);
        rest(&desk);
    }
}

#[test]
fn a_swipe_on_a_single_workspace_display_follows_the_primary_axis() {
    for (settings, by) in [
        ("", (0., -300.)),
        ("workspaces.free-direction = 'vertical'\nworkspaces.scrolling-direction = 'horizontal'\n", (-300., 0.)),
    ] {
        let desk = Desk::start(&["800x600", "640x480"]);
        desk.control(&Command::Settings {
            toml: format!("{settings}workspaces.count = 2\n[[workspaces.layout]]\nworkspace = 1\nlayout = 'scrolling'"),
        });
        let mut app = app(&desk);
        app.window((300, 200), RED);
        fill_second(&desk, &mut app);
        rest(&desk);
        point(&desk, 1000., 240.);
        assert!(desk.capture(1).bounds(rgba(RED)).is_some());
        fingers(&desk);
        desk.swipe_by(by, ms(200));
        lift(&desk);
        rest(&desk);
        assert!(desk.capture(1).bounds(rgba(RED)).is_none());
    }
}

#[test]
fn leaving_an_empty_dynamic_workspace_retains_its_direction() {
    let desk = Desk::start(&["800x600"]);
    let mut shell = shell(&desk);
    let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    shell.sync();
    model.set_workspace_layout(1, Some("scrolling".into()));
    shell.sync();
    let mut app = app(&desk);
    let first = app.window((300, 240), BLUE);
    rest(&desk);
    super_and(&desk, TWO);
    rest(&desk);
    app.window((600, 400), RED);
    rest(&desk);
    super_and(&desk, 2); // Super+1
    rest(&desk);
    first.toplevel.destroy();
    first.xdg.destroy();
    first.surface.destroy();
    app.sync();
    rest(&desk);
    assert!(desk.capture(1).bounds(rgba(RED)).is_none());
    super_and(&desk, TWO);
    desk.advance(ms(100));
    let [x, y, ..] = desk.capture(1).bounds(rgba(RED)).unwrap();
    rest(&desk);
    let [left, top, ..] = desk.capture(1).bounds(rgba(RED)).unwrap();
    assert!((x - left).abs() < 1. && y > top + 5., "{x} {y} to {left} {top}");
}

#[test]
fn two_super_taps_reach_apps_even_after_the_overview_has_settled() {
    for reduced in [true, false] {
        let desk = Desk::start(&["640x480"]);
        let (mut shell, model) = follower(&desk);
        desk.control(&Command::Settings {
            toml: format!("[motion]\nreduced = {reduced}\n[mouse]\ndouble-click = 550"),
        });
        tap(&desk);
        desk.advance(ms(480));
        assert_eq!(told(&mut shell, &model), [WINDOWS.into(), settled(WINDOWS)]);
        shell.forget();
        tap(&desk);
        rest(&desk);
        assert_eq!(told(&mut shell, &model), [APPS.into(), settled(APPS)]);
        tap(&desk);
        rest(&desk);
        tap(&desk);
        desk.advance(ms(600));
        tap(&desk);
        rest(&desk);
        assert_eq!(told(&mut shell, &model).last(), Some(&settled(CLOSED)));
    }
}

#[test]
fn the_opening_animation_does_not_extend_the_double_tap_interval() {
    let desk = Desk::start(&["640x480"]);
    let (mut shell, model) = follower(&desk);
    desk.control(&Command::Settings { toml: "[mouse]\ndouble-click = 100".into() });
    tap(&desk);
    desk.advance(ms(150));
    tap(&desk);
    rest(&desk);
    assert_eq!(told(&mut shell, &model).last(), Some(&settled(CLOSED)));
}
