//! What the user's file says of windows.

use dwerg_comp::control::{Command, Level, Pinch, Touch};
use dwerg_protocol::client::dwerg_desktop_v1::{DwergDesktopV1, WindowState};
use dwerg_test::Desk;
use wayland_protocols::xdg::shell::client::xdg_toplevel::{ResizeEdge, XdgToplevel};

use super::{
    BLUE, ESCAPE, GREEN, LEFT, answer, app, asked, button, carry, drag, ms, pair, place, pointer, pull,
    switch::{ALT, F9, ONE, SUPER, TAB, TWO, key, tap, used},
};
use crate::windows::{
    click,
    client::{App, Window},
    shell, window_at,
};

const RIGHT: u32 = 273;

pub(super) fn settings(desk: &Desk, toml: &str) {
    desk.control(&Command::Settings { toml: toml.into() });
}

/// Two windows that lie over each other from 300 to 400, the green one in front.
pub(super) fn two(desk: &Desk, app: &mut App) -> [Window; 2] {
    let blue = window_at(desk, app, "blue", (100., 100.), (300, 200), BLUE);
    [blue, window_at(desk, app, "green", (300., 100.), (300, 200), GREEN)]
}

/// The colour of the window that is in front at a place.
pub(super) fn in_front(desk: &Desk, x: u32, y: u32) -> &'static str {
    desk.frame();
    let picture = desk.capture(1);
    if picture.pixels[((y * picture.width + x) * 4 + 2) as usize] == 0xe4 { "blue" } else { "green" }
}

/// The window used last, and the one of [`two`] in front.
pub(super) fn used_and_in_front(desk: &Desk) -> (u32, &'static str) {
    (used(desk), in_front(desk, 350, 150))
}

/// A window that says these things of itself, and knows its first size.
fn begins(app: &mut App, name: &str, says: impl Fn(&XdgToplevel)) -> Window {
    let surface = app.surface();
    let xdg = app.wm.get_xdg_surface(&surface, &app.handle, ());
    let toplevel = xdg.get_toplevel(&app.handle, ());
    toplevel.set_app_id(name.into());
    says(&toplevel);
    surface.commit();
    app.sync();
    app.ack(&xdg);
    Window { surface, xdg, toplevel }
}

/// Its first picture.
fn shows(app: &mut App, window: &Window, size: (i32, i32)) {
    app.paint(&window.surface, size, BLUE);
    window.surface.commit();
    app.sync();
}

/// Opens a window in the size it is asked for, where it is asked for one.
fn opens(app: &mut App, name: &str, says: impl Fn(&XdgToplevel)) -> Window {
    let window = begins(app, name, says);
    let (width, height) = asked(app, &window);
    shows(app, &window, (if width == 0 { 300 } else { width }, if height == 0 { 200 } else { height }));
    window
}

fn centre(desk: &Desk) -> (u32, u32) {
    let [x, y, w, h] = desk.report().places[0].1;
    ((x + w / 2.) as u32, (y + h / 2.) as u32)
}

/// Whether a green window that is used after it lies under the blue one.
fn is_over_the_next(desk: &Desk, app: &mut App) -> bool {
    let (x, y) = centre(desk);
    let next = window_at(desk, app, "green", (x as f64 - 150., y as f64 - 100.), (300, 200), GREEN);
    desk.advance(ms(500));
    let front = in_front(desk, x, y);
    next.toplevel.destroy();
    next.xdg.destroy();
    next.surface.destroy();
    app.sync();
    desk.advance(ms(500));
    front == "blue"
}

/// Whether the blue window is seen on the next workspace as well.
fn is_on_the_next(desk: &Desk) -> bool {
    let goes = |code: u32| {
        key(desk, SUPER, true);
        tap(desk, code);
        key(desk, SUPER, false);
        desk.advance(ms(2000));
    };
    goes(TWO);
    let (x, y) = centre(desk);
    let is_there = in_front(desk, x, y) == "blue";
    goes(ONE);
    is_there
}

fn video(toplevel: &XdgToplevel) {
    toplevel.set_title("Picture-in-Picture".into());
}

/// A window that has taken a state or lost one draws itself in this size.
fn draws(desk: &Desk, app: &mut App, window: &Window, size: (i32, i32)) {
    app.sync();
    app.ack(&window.xdg);
    app.paint(&window.surface, size, BLUE);
    window.surface.commit();
    app.sync();
    desk.advance(ms(500));
}

#[test]
fn the_focus_comes_with_a_pointer_that_rests_and_the_window_in_front_later() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let _windows = two(&desk, &mut app);
    pointer(&desk, 150., 150.);
    desk.advance(ms(1000));
    assert_eq!(used_and_in_front(&desk), (2, "green"), "only a click does it");

    settings(&desk, "windows = { focus = \"sloppy\", raise = 300 }");
    pointer(&desk, 500., 150.);
    desk.advance(ms(100));
    pointer(&desk, 160., 150.);
    desk.advance(ms(20));
    pointer(&desk, 170., 150.);
    desk.advance(ms(20));
    assert_eq!(desk.report().windows.last().unwrap().0, 2, "it is on its way");
    desk.advance(ms(10));
    assert_eq!(used_and_in_front(&desk), (1, "green"));
    desk.advance(ms(300));
    assert_eq!(used_and_in_front(&desk), (1, "blue"));
    // Gone again before that time is over.
    pointer(&desk, 500., 150.);
    desk.advance(ms(100));
    pointer(&desk, 150., 150.);
    desk.advance(ms(250));
    assert_eq!(used_and_in_front(&desk), (1, "blue"));
    app.sync();
    app.forget();
    pointer(&desk, 900., 700.);
    desk.advance(ms(100));
    app.sync();
    assert!(app.told(&app.keyboard).is_empty(), "the bare desktop takes it from nobody");

    settings(&desk, "windows.focus = \"mouse\"");
    pointer(&desk, 150., 150.);
    pointer(&desk, 910., 700.);
    desk.advance(ms(100));
    app.sync();
    assert!(app.last(&app.keyboard, "Leave").is_some());
    pointer(&desk, 500., 150.);
    desk.advance(ms(1000));
    assert_eq!(used_and_in_front(&desk), (2, "blue"));
    click(&desk, 500., 150.);
    assert_eq!(used_and_in_front(&desk), (2, "green"));
}

#[test]
fn no_window_comes_to_the_front_by_a_click_where_the_user_wants_that() {
    let desk = Desk::start(&["1280x800"]);
    settings(&desk, "windows.raise = \"never\"");
    let mut app = app(&desk);
    let _windows = two(&desk, &mut app);
    click(&desk, 150., 150.);
    assert_eq!(used_and_in_front(&desk), (1, "green"));
}

#[test]
fn a_hand_that_holds_something_takes_the_focus_nowhere() {
    let desk = Desk::start(&["1280x800"]);
    settings(&desk, "windows.focus = \"sloppy\"");
    let mut app = app(&desk);
    let _windows = two(&desk, &mut app);
    pointer(&desk, 500., 150.);
    button(&desk, true);
    pointer(&desk, 150., 150.);
    desk.advance(ms(1000));
    assert_eq!(used_and_in_front(&desk), (2, "green"));
    button(&desk, false);
    pointer(&desk, 151., 150.);
    desk.advance(ms(100));
    assert_eq!(used_and_in_front(&desk), (1, "green"), "it goes there when it is free again");
}

#[test]
fn only_a_pointer_that_goes_to_another_window_takes_the_focus_there() {
    let desk = Desk::start(&["1280x800"]);
    settings(&desk, "windows.focus = \"sloppy\"");
    let mut app = app(&desk);
    let rests_at = |x: f64, y: f64| {
        pointer(&desk, x, y);
        desk.advance(ms(100));
        used(&desk)
    };
    let _one = window_at(&desk, &mut app, "one", (100., 100.), (300, 200), BLUE);
    rests_at(150., 150.);
    let _two = window_at(&desk, &mut app, "two", (700., 400.), (300, 200), GREEN);
    assert_eq!(used(&desk), 2);
    assert_eq!(rests_at(151., 150.), 2, "it was in the first window all the time");

    // Pressed on the way, and what that opens is in use.
    pointer(&desk, 750., 450.);
    button(&desk, true);
    desk.advance(ms(100));
    button(&desk, false);
    let _three = window_at(&desk, &mut app, "three", (100., 500.), (300, 200), GREEN);
    assert_eq!((used(&desk), rests_at(751., 450.)), (3, 3));

    // One opens under the pointer, behind the one in use.
    assert_eq!(rests_at(1100., 200.), 3);
    desk.control(&Command::Wish {
        app: "four".into(),
        place: Some((1000., 100.)),
        level: Level::Normal,
        listed: true,
        focus: false,
    });
    let _four = opens(&mut app, "four", |_| {});
    assert_eq!((used(&desk), rests_at(1101., 200.)), (3, 3));
    assert_eq!([rests_at(150., 150.), rests_at(1100., 200.)], [1, 4]);
}

#[test]
fn a_window_comes_to_the_front_that_long_after_it_got_the_focus_last() {
    let desk = Desk::start(&["1280x800"]);
    settings(&desk, "windows = { focus = \"sloppy\", raise = 1000 }");
    let mut app = app(&desk);
    let _windows = two(&desk, &mut app);
    for (x, wait) in [(150., 100), (550., 800), (150., 200)] {
        pointer(&desk, x, 150.);
        desk.advance(ms(wait));
    }
    assert_eq!(used_and_in_front(&desk), (1, "green"));
    desk.advance(ms(900));
    assert_eq!(used_and_in_front(&desk), (1, "blue"));

    // Nor does it when another one is in use by then.
    pointer(&desk, 550., 150.);
    desk.advance(ms(1100));
    pointer(&desk, 150., 150.);
    desk.advance(ms(100));
    assert_eq!(used_and_in_front(&desk), (1, "green"));
    key(&desk, ALT, true);
    tap(&desk, TAB);
    key(&desk, ALT, false);
    desk.advance(ms(2000));
    assert_eq!(used_and_in_front(&desk), (2, "green"));
}

#[test]
fn the_pointer_takes_the_focus_nowhere_while_it_is_for_something_else() {
    let desk = Desk::start(&["1280x800"]);
    settings(&desk, "windows.focus = \"mouse\"");
    let mut app = app(&desk);
    let [_blue, green] = two(&desk, &mut app);
    let crosses = |how: &str| {
        pointer(&desk, 550., 151.);
        pointer(&desk, 150., 150.);
        desk.advance(ms(100));
        assert_eq!(used(&desk), 2, "{how}");
    };
    // Not afterwards either, until it goes to another window.
    let is_over = |how: &str| {
        pointer(&desk, 151., 150.);
        desk.advance(ms(100));
        assert_eq!(used(&desk), 2, "after {how}");
        pointer(&desk, 550., 150.);
        desk.advance(ms(100));
    };

    click(&desk, 550., 150.);
    app.sync();
    let menu = app.bare_popup(Some(&green.xdg), &app.below((50, 50), (10, 10, 50, 10)));
    menu.popup.grab(&app.seat, app.serial(&app.pointer));
    app.show_popup(&menu, (50, 50), GREEN);
    crosses("a menu");
    assert!(app.last(&menu.popup, "PopupDone").is_none());
    menu.popup.destroy();
    menu.xdg.destroy();
    menu.surface.destroy();
    app.sync();
    is_over("a menu");

    key(&desk, ALT, true);
    tap(&desk, TAB);
    crosses("the switcher");
    tap(&desk, ESCAPE);
    key(&desk, ALT, false);
    is_over("the switcher");

    // The overview comes while it is on its way.
    pointer(&desk, 150., 150.);
    desk.control(&Command::Overview { view: 1 });
    desk.advance(ms(1000));
    assert_eq!(used(&desk), 2, "the overview that opens");
    for x in [5, 300, 500, 640, 800] {
        pointer(&desk, x.into(), 400.);
        desk.advance(ms(100));
        assert_eq!(used(&desk), 2, "the overview at {x}");
    }
    desk.control(&Command::Overview { view: 0 });
    desk.advance(ms(1000));
    app.sync();
    app.forget();
    tap(&desk, F9);
    app.sync();
    assert!(app.last(&app.keyboard, "Key { ").is_some(), "the overview took it from the window");
    assert_eq!(used(&desk), 2, "the overview");

    // So does the lock.
    pointer(&desk, 550., 150.);
    desk.advance(ms(100));
    pointer(&desk, 150., 150.);
    desk.control(&Command::Lock(true));
    desk.advance(ms(100));
    desk.control(&Command::Lock(false));
    app.sync();
    app.forget();
    tap(&desk, F9);
    app.sync();
    assert!(app.last(&app.keyboard, "Key { ").is_some(), "the window has it again");
    assert_eq!(used(&desk), 2, "the lock");
}

#[test]
fn another_key_takes_windows_and_the_right_button_their_border() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let _window = window_at(&desk, &mut app, "app", (100., 100.), (300, 200), BLUE);
    let goes = |key: u32, code: u32| {
        let before = place(&desk, 1);
        pointer(&desk, 390., 290.);
        desk.control(&Command::Key { code: key, pressed: true });
        desk.control(&Command::Button { code, pressed: true });
        pointer(&desk, 450., 350.);
        desk.frame();
        let after = place(&desk, 1);
        desk.control(&Command::Key { code: super::ESCAPE, pressed: true });
        desk.control(&Command::Key { code: super::ESCAPE, pressed: false });
        desk.control(&Command::Button { code, pressed: false });
        desk.control(&Command::Key { code: key, pressed: false });
        [after[0] - before[0], after[2] - before[2]]
    };
    assert_eq!([goes(SUPER, LEFT), goes(ALT, LEFT)], [[60., 0.], [0.; 2]]);
    settings(&desk, "windows = { modifier = \"alt\", modifier-resizes = true }");
    assert_eq!([goes(SUPER, LEFT), goes(ALT, LEFT), goes(ALT, RIGHT)], [[0.; 2], [60., 0.], [0., 60.]]);
    settings(&desk, "windows.modifier = \"none\"");
    assert_eq!([goes(SUPER, LEFT), goes(ALT, LEFT)], [[0.; 2]; 2]);
}

#[test]
fn a_new_window_takes_the_focus_always_or_never() {
    for (wanted, used) in [("asked", 1), ("always", 2), ("never", 1)] {
        let desk = Desk::start(&["1280x800"]);
        settings(&desk, &format!("windows.focus-new = {wanted:?}"));
        let mut one = app(&desk);
        let first = opens(&mut one, "one", |_| {});
        assert!(one.last(&one.keyboard, "Enter").is_some(), "{wanted}: nothing else is in use");
        // An app that nobody has used for longer than the one in use.
        let mut two = app(&desk);
        desk.advance(ms(200));
        click(&desk, 640., 400.);
        let _second = opens(&mut two, "two", |_| {});
        assert_eq!(desk.report().windows.last().unwrap().0, used, "{wanted}");
        let _dialog = opens(&mut one, "one", |toplevel| toplevel.set_parent(Some(&first.toplevel)));
        assert_eq!(desk.report().windows.last().unwrap().0, 3, "{wanted}: a dialog");
    }
}

#[test]
fn without_the_middle_a_new_window_lies_where_there_is_room() {
    let desk = Desk::start(&["1280x800"]);
    settings(&desk, "windows.centre-new = false");
    let mut app = app(&desk);
    let _windows = [opens(&mut app, "app", |_| {}), opens(&mut app, "app", |_| {})];
    assert_eq!([place(&desk, 1), place(&desk, 2)], [[0., 0., 300., 200.], [0., 200., 300., 200.]]);
}

#[test]
fn a_window_opens_as_the_rules_of_its_app_have_it() {
    let desk = Desk::start(&["1280x800", "1000x800"]);
    settings(
        &desk,
        r#"
        [[windows.rule]]
        app = "org.example.*"
        width = 500
        height = 400
        [[windows.rule]]
        app = "org.example.Player"
        title = "Film*"
        output = "HEADLESS-2"
        state = "maximised"
        [[windows.rule]]
        app = "org.example.Chat"
        workspace = 9
        width = 900
        height = 700
        "#,
    );
    let mut app = app(&desk);
    let notes = opens(&mut app, "org.example.Notes", |_| {});
    assert_eq!((asked(&app, &notes), place(&desk, 1)), ((500, 400), [390., 200., 500., 400.]));
    let film = opens(&mut app, "org.example.Player", |toplevel| toplevel.set_title("Film: Dunes".into()));
    assert_eq!((asked(&app, &film), place(&desk, 2)), ((1000, 800), [1280., 0., 1000., 800.]));
    let _list = opens(&mut app, "org.example.Player", |toplevel| toplevel.set_title("Library".into()));
    assert_eq!(place(&desk, 3)[2..], [500., 400.]);
    let _other = opens(&mut app, "org.other.App", |_| {});
    assert_eq!(place(&desk, 4)[2..], [300., 200.]);

    // On a workspace that nobody sees: the one in use stays that.
    let _chat = opens(&mut app, "org.example.Chat", |_| {});
    assert_eq!(desk.report().windows.last().unwrap().0, 4);
    assert_eq!(place(&desk, 5), [190., 50., 900., 700.]);
    assert_ne!(in_front(&desk, 200, 100), "blue", "it is on no display");
    // Its dialog is where it is and as large as it wants, whatever the rules say of that.
    let _dialog = opens(&mut app, "org.example.Player", |toplevel| {
        toplevel.set_title("Film dialog".into());
        toplevel.set_parent(Some(&notes.toplevel));
    });
    assert_eq!(place(&desk, 6), [490., 300., 300., 200.]);
}

#[test]
fn a_window_that_a_rule_has_on_top_stays_over_the_one_in_use() {
    let desk = Desk::start(&["1280x800"]);
    settings(&desk, "[[windows.rule]]\napp = \"blue\"\non-top = true");
    let mut app = app(&desk);
    let _green = window_at(&desk, &mut app, "green", (400., 250.), (300, 200), GREEN);
    let _blue = opens(&mut app, "blue", |_| {});
    desk.advance(ms(500));
    assert_eq!(place(&desk, 2), [490., 300., 300., 200.]);
    click(&desk, 410., 260.);
    assert_eq!((desk.report().windows.last().unwrap().0, in_front(&desk, 600, 400)), (1, "blue"));
}

#[test]
fn a_video_in_a_window_of_its_own_stays_over_the_one_in_use_until_it_would_hide_all_the_others() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let video = |toplevel: &XdgToplevel| toplevel.set_title("Picture-in-Picture".into());
    let _large = opens(&mut app, "browser", |toplevel| {
        video(toplevel);
        toplevel.set_maximized();
    });
    let _green = window_at(&desk, &mut app, "green", (900., 540.), (300, 200), GREEN);
    assert_eq!(in_front(&desk, 1100, 650), "green", "one that opens so large is like any other");

    let small = opens(&mut app, "browser", video);
    desk.advance(ms(500));
    click(&desk, 925., 560.);
    assert_eq!((desk.report().windows.last().unwrap().0, in_front(&desk, 1100, 650)), (2, "blue"));

    // Another title does not keep it there.
    small.toplevel.set_title("Something else".into());
    small.toplevel.set_maximized();
    app.sync();
    let size = asked(&app, &small);
    app.ack(&small.xdg);
    app.paint(&small.surface, size, BLUE);
    small.surface.commit();
    app.sync();
    desk.advance(ms(500));
    let _next = window_at(&desk, &mut app, "green", (900., 540.), (300, 200), GREEN);
    desk.advance(ms(500));
    assert_eq!(in_front(&desk, 1100, 650), "green");
}

#[test]
fn a_video_is_like_the_others_for_as_long_as_it_is_large_or_has_a_dialog() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let first = opens(&mut app, "browser", video);
    let is_kept = |app: &mut App, how: &str| {
        let is = is_over_the_next(&desk, app);
        assert_eq!(is_on_the_next(&desk), is, "{how}");
        is
    };
    assert!(is_kept(&mut app, "it opens"));
    draws(&desk, &mut app, &first, (1100, 700));
    assert!(!is_kept(&mut app, "large"));
    draws(&desk, &mut app, &first, (1000, 690));
    assert!(!is_kept(&mut app, "less, and large all the same"));
    draws(&desk, &mut app, &first, (700, 500));
    assert!(is_kept(&mut app, "small again"));

    for fullscreen in [false, true] {
        let to = |on: bool| match (fullscreen, on) {
            (false, true) => first.toplevel.set_maximized(),
            (false, false) => first.toplevel.unset_maximized(),
            (true, true) => first.toplevel.set_fullscreen(None),
            (true, false) => first.toplevel.unset_fullscreen(),
        };
        to(true);
        app.sync();
        answer(&mut app, &first, BLUE);
        desk.advance(ms(500));
        assert!(!is_kept(&mut app, &format!("fullscreen: {fullscreen}")));
        to(false);
        draws(&desk, &mut app, &first, (700, 500));
        assert!(is_kept(&mut app, "back again"), "fullscreen: {fullscreen}");
    }

    let dialog = opens(&mut app, "browser", |toplevel| toplevel.set_parent(Some(&first.toplevel)));
    assert!(!is_kept(&mut app, "a dialog"));
    dialog.toplevel.set_parent(None);
    app.sync();
    assert!(is_kept(&mut app, "it is none any more"));
    dialog.toplevel.set_parent(Some(&first.toplevel));
    app.sync();
    assert!(!is_kept(&mut app, "it is one again"));
    dialog.toplevel.destroy();
    app.sync();
    assert!(is_kept(&mut app, "the dialog is gone"));
}

#[test]
fn a_video_is_what_the_user_makes_of_it() {
    let desk = Desk::start(&["1280x800"]);
    let mut shell = shell(&desk);
    let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    let mut app = app(&desk);
    let window = opens(&mut app, "browser", video);
    let there = |app: &mut App| (is_over_the_next(&desk, app), is_on_the_next(&desk));
    let small_again = |app: &mut App| {
        window.toplevel.set_fullscreen(None);
        app.sync();
        answer(app, &window, BLUE);
        desk.advance(ms(500));
        window.toplevel.unset_fullscreen();
        draws(&desk, app, &window, (300, 200));
    };
    let mut says = |state: WindowState, on: u32| {
        model.set_window_state(1, state, on);
        shell.sync();
    };
    assert_eq!(there(&mut app), (true, true));
    says(WindowState::Above, 0);
    assert_eq!(there(&mut app), (false, true));
    small_again(&mut app);
    assert_eq!(there(&mut app), (false, true), "it stays the user's");
    says(WindowState::Sticky, 0);
    small_again(&mut app);
    assert_eq!(there(&mut app), (false, false));
    // And a large one is on top when the user has it there.
    says(WindowState::Above, 1);
    draws(&desk, &mut app, &window, (1100, 700));
    assert_eq!(there(&mut app), (true, false));
}

#[test]
fn a_video_that_goes_to_a_display_where_it_is_large_does_not_stay_over_the_others_there() {
    let desk = Desk::start(&["1280x800", "640x480"]);
    let (mut shell, model) = model(&desk);
    let mut app = app(&desk);
    let window = begins(&mut app, "browser", video);
    shows(&mut app, &window, (600, 400));
    let mut kept = |app: &mut App| {
        app.sync();
        shell.sync();
        let told = shell.last(&model, "Window { window: 1,").unwrap();
        ["Above", "Sticky"].map(|state| told.contains(state))
    };
    assert_eq!(kept(&mut app), [true; 2]);
    window.toplevel.set_fullscreen(Some(&app.outputs[1]));
    app.sync();
    answer(&mut app, &window, BLUE);
    assert_eq!(kept(&mut app), [false; 2]);
    window.toplevel.unset_fullscreen();
    draws(&desk, &mut app, &window, (600, 400));
    assert_eq!(kept(&mut app), [false; 2], "it covers most of this one");
    window.toplevel.set_fullscreen(Some(&app.outputs[0]));
    app.sync();
    answer(&mut app, &window, BLUE);
    window.toplevel.unset_fullscreen();
    draws(&desk, &mut app, &window, (600, 400));
    assert_eq!(kept(&mut app), [true; 2], "back where it is small");
}

#[test]
fn a_video_keeps_its_shape_and_corner_when_pulled_by_one_side() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let window = opens(&mut app, "browser", video);
    desk.advance(ms(500));
    let [left, top, width, height] = place(&desk, 1);
    pull(&desk, &mut app, &window, (left + 2., top + height / 2.), ResizeEdge::Left);
    for wider in [120., 180.] {
        drag(&desk, left + 2. - wider, top + height / 2.);
        app.sync();
        assert_eq!(asked(&app, &window), ((width + wider) as i32, (height + wider / 1.5) as i32));
        answer(&mut app, &window, BLUE);
        desk.advance(ms(100));
    }
    button(&desk, false);
    app.sync();
    assert_eq!(place(&desk, 1), [left - 180., top - 120., 480., 320.]);
}

#[test]
fn a_player_moves_by_its_body_and_returns_from_both_edges() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let _window = opens(&mut app, "browser", video);
    desk.advance(ms(500));
    assert_eq!(place(&desk, 1), [964., 584., 300., 200.]);
    click(&desk, 1100., 670.);
    app.sync();
    assert!(app.last(&app.pointer, "Button {").unwrap().contains("Released"));
    pointer(&desk, 1000., 740.);
    button(&desk, true);
    pointer(&desk, 1230., 740.);
    app.sync();
    assert_eq!(place(&desk, 1), [964., 584., 300., 200.]);
    assert!(app.last(&app.pointer, "Button {").unwrap().contains("Pressed"));
    button(&desk, false);
    let move_to = |x, y| {
        let (a, b) = centre(&desk);
        pointer(&desk, a.into(), b.into());
        button(&desk, true);
        pointer(&desk, x, y);
        desk.advance(ms(300));
        button(&desk, false);
        desk.advance(ms(650));
    };
    move_to(350., 280.);
    assert_eq!(place(&desk, 1), [16., 16., 300., 200.]);
    for (edge, tab, centre) in [(0., 16., 166), (1279., 1264., 1114)] {
        move_to(edge, 240.);
        assert_ne!(in_front(&desk, centre, 116), "blue");
        click(&desk, tab, 240.);
        desk.advance(ms(650));
        assert_eq!(in_front(&desk, centre, 116), "blue");
    }
}

#[test]
fn a_flick_hides_the_player_and_returns_the_keyboard_to_the_app() {
    let desk = Desk::start(&["1280x800", "1280x800"]);
    let mut app = app(&desk);
    settings(
        &desk,
        r#"
        workspaces.displays = "separate"
        windows.focus = "sloppy"
        [[windows.rule]]
        app = "chat"
        output = "HEADLESS-2"
        [[windows.rule]]
        app = "notes"
        output = "HEADLESS-1"
        [[windows.rule]]
        app = "browser"
        output = "HEADLESS-1"
    "#,
    );
    let _other = opens(&mut app, "other", |_| {});
    let _chat = opens(&mut app, "chat", |_| {});
    let notes = opens(&mut app, "notes", |_| {});
    let _window = opens(&mut app, "browser", video);
    desk.advance(ms(500));
    assert!(place(&desk, 2)[0] >= 1280.);
    pointer(&desk, 1150., 680.);
    button(&desk, true);
    for step in 0..27 {
        desk.advance(ms(16));
        pointer(&desk, 1130. - f64::from(step) * 40., 680.);
    }
    button(&desk, false);
    desk.advance(ms(650));
    assert_ne!(in_front(&desk, 166, 684), "blue");
    pointer(&desk, 16., 680.);
    desk.advance(ms(100));
    assert_eq!(used(&desk), 3);
    notes.toplevel.destroy();
    notes.xdg.destroy();
    notes.surface.destroy();
    app.sync();
    desk.advance(ms(100));
    assert_eq!(used(&desk), 1);
    desk.control(&Command::Touch(Touch::Down { finger: 1, x: 16., y: 680. }));
    desk.control(&Command::Touch(Touch::Up { finger: 1 }));
    desk.advance(ms(650));
    assert_eq!(in_front(&desk, 166, 684), "blue");
}

#[test]
fn a_player_stays_over_fullscreen_and_does_not_hide_between_displays() {
    let desk = Desk::start(&["1280x800", "1280x800"]);
    let mut app = app(&desk);
    let _window = opens(&mut app, "browser", video);
    let game = begins(&mut app, "game", |top| top.set_fullscreen(None));
    app.paint(&game.surface, (1280, 800), GREEN);
    game.surface.commit();
    app.sync();
    desk.advance(ms(500));
    assert_eq!(in_front(&desk, 1100, 650), "blue");
    pointer(&desk, 1100., 650.);
    button(&desk, true);
    drag(&desk, 1279., 650.);
    button(&desk, false);
    desk.advance(ms(650));
    assert_eq!(in_front(&desk, 1100, 650), "blue");
    pointer(&desk, 1100., 650.);
    button(&desk, true);
    drag(&desk, 1500., 650.);
    desk.advance(ms(300));
    button(&desk, false);
    desk.advance(ms(650));
    assert_eq!(place(&desk, 1), [1296., 584., 300., 200.]);
}

#[test]
fn fingers_move_a_player_and_both_kinds_of_pinch_resize_it() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let window = opens(&mut app, "browser", video);
    desk.advance(ms(500));
    let touch = |event| desk.control(&Command::Touch(event));
    touch(Touch::Down { finger: 1, x: 1100., y: 650. });
    touch(Touch::Move { finger: 1, x: 350., y: 300. });
    desk.advance(ms(350));
    touch(Touch::Up { finger: 1 });
    desk.advance(ms(650));
    assert_eq!(place(&desk, 1), [16., 16., 300., 200.]);
    pointer(&desk, 170., 100.);
    let pinch = |event| desk.control(&Command::Pinch(event));
    pinch(Pinch::Begin { fingers: 2 });
    pinch(Pinch::Move { scale: 1.5 });
    pinch(Pinch::End { cancelled: false });
    app.sync();
    assert_eq!(asked(&app, &window), (450, 300));
    answer(&mut app, &window, BLUE);
    desk.advance(ms(500));
    assert_eq!(place(&desk, 1), [16., 16., 450., 300.]);
    touch(Touch::Down { finger: 1, x: 100., y: 150. });
    touch(Touch::Down { finger: 2, x: 250., y: 150. });
    touch(Touch::Down { finger: 3, x: 180., y: 140. });
    touch(Touch::Move { finger: 3, x: 700., y: 400. });
    touch(Touch::Up { finger: 3 });
    touch(Touch::Move { finger: 2, x: 200., y: 150. });
    touch(Touch::Up { finger: 2 });
    touch(Touch::Up { finger: 1 });
    app.sync();
    assert_eq!(asked(&app, &window), (300, 200));
    answer(&mut app, &window, BLUE);
    desk.advance(ms(500));
    assert_eq!(place(&desk, 1), [16., 16., 300., 200.]);
}

#[test]
fn cancelling_a_pinch_preserves_even_a_large_initial_player() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let window = begins(&mut app, "browser", video);
    app.paint(&window.surface, (700, 500), BLUE);
    window.surface.commit();
    app.sync();
    desk.advance(ms(500));
    let before = place(&desk, 1);
    pointer(&desk, 900., 500.);
    let pinch = |event| desk.control(&Command::Pinch(event));
    pinch(Pinch::Begin { fingers: 2 });
    pinch(Pinch::Move { scale: 0.5 });
    desk.advance(ms(100));
    app.sync();
    assert_eq!(asked(&app, &window), (350, 250));
    answer(&mut app, &window, BLUE);
    desk.advance(ms(100));
    pinch(Pinch::End { cancelled: true });
    app.sync();
    assert_eq!(asked(&app, &window), (700, 500));
    answer(&mut app, &window, BLUE);
    desk.advance(ms(500));
    assert_eq!(place(&desk, 1), before);
}

#[test]
fn a_video_that_says_it_is_small_covers_nothing_by_that() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let covers = |app: &mut App| {
        desk.advance(ms(500));
        let _green = window_at(&desk, app, "green", (100., 100.), (300, 200), GREEN);
        desk.advance(ms(500));
        in_front(&desk, 200, 200) == "blue"
    };
    let window = app.bare_window();
    window.toplevel.set_app_id("app".into());
    video(&window.toplevel);
    app.sync();
    window.xdg.set_window_geometry(500, 300, 200, 150);
    app.paint(&window.surface, (1280, 800), BLUE);
    window.surface.commit();
    app.sync();
    assert!(!covers(&mut app));

    // Nor when it does so later, and with a part of it.
    let small = opens(&mut app, "app", video);
    let part = app.surface();
    let below = app.subcompositor.get_subsurface(&part, &small.surface, &app.handle, ());
    below.set_position(-500, -400);
    below.set_desync();
    small.xdg.set_window_geometry(0, 0, 300, 200);
    small.surface.commit();
    app.paint(&part, (1200, 780), BLUE);
    part.commit();
    app.sync();
    assert!(!covers(&mut app));
}

#[test]
fn what_a_rule_says_of_a_video_is_the_rules() {
    for (rule, on_top, everywhere) in [
        ("floating = true", true, true),
        ("on-top = true", true, true),
        ("on-top = false", false, true),
        ("every-workspace = false", true, false),
        ("every-workspace = true", true, true),
    ] {
        let desk = Desk::start(&["1280x800"]);
        settings(&desk, &format!("[[windows.rule]]\napp = \"browser\"\n{rule}"));
        let mut app = app(&desk);
        let window = opens(&mut app, "browser", video);
        assert_eq!((is_over_the_next(&desk, &mut app), is_on_the_next(&desk)), (on_top, everywhere), "{rule}");
        window.toplevel.set_maximized();
        app.sync();
        answer(&mut app, &window, BLUE);
        desk.advance(ms(500));
        let is = (is_over_the_next(&desk, &mut app), is_on_the_next(&desk));
        assert_eq!(is, (rule == "on-top = true", rule == "every-workspace = true"), "large with {rule}");
    }
}

#[test]
fn a_video_is_known_by_its_title_in_every_language() {
    let desk = Desk::start(&["1280x800"]);
    settings(&desk, "[[windows.rule]]\napp = \"radio\"\nevery-workspace = true");
    let mut app = app(&desk);
    for (name, title, on_top, everywhere) in [
        ("browser", "Imagen en imagen", true, true),
        ("browser", "ピクチャーインピクチャー", true, true),
        ("browser", "Picture in picture - Notes", false, false),
        ("radio", "Radio", false, true),
    ] {
        let window = opens(&mut app, name, |toplevel| toplevel.set_title(title.into()));
        desk.advance(ms(500));
        assert_eq!((is_over_the_next(&desk, &mut app), is_on_the_next(&desk)), (on_top, everywhere), "{title}");
        window.toplevel.destroy();
        app.sync();
        desk.advance(ms(500));
    }
}

#[test]
fn one_that_opens_large_and_says_it_is_a_video_has_a_tile_and_keeps_it() {
    let desk = Desk::start(&["1280x800"]);
    settings(&desk, "tiling.layout = \"dwindle\"");
    let mut app = app(&desk);
    let small = opens(&mut app, "browser", video);
    assert_eq!(sizes(&desk, &app, &small, 1), [(300, 200); 2], "it floats");
    let large = app.bare_window();
    video(&large.toplevel);
    app.sync();
    app.paint(&large.surface, (1200, 780), BLUE);
    large.surface.commit();
    app.sync();
    answer(&mut app, &large, BLUE);
    let whole = place(&desk, 2);
    assert!(whole[2] > 1200. && whole[3] > 780., "{whole:?}");
    let other = opens(&mut app, "other", |_| {});
    answer(&mut app, &large, BLUE);
    answer(&mut app, &other, BLUE);
    assert_eq!(place(&desk, 2)[2], 640., "it shares the display");
    desk.advance(ms(500));
    assert_eq!(place(&desk, 2)[2], 640.);
}

/// The size a window was asked for, and the one it has.
fn sizes(desk: &Desk, app: &App, window: &Window, number: u32) -> [(i32, i32); 2] {
    let [_, _, width, height] = place(desk, number);
    [asked(app, window), (width as i32, height as i32)]
}

#[test]
fn a_window_has_the_size_of_its_rule() {
    let desk = Desk::start(&["1280x800"]);
    let rule = |app: &str, more: &str| format!("[[windows.rule]]\napp = {app:?}\n{more}\n");
    settings(
        &desk,
        &[
            rule("large", "width = 1200\nheight = 740"),
            rule("late", "title = \"Film\"\nwidth = 500\nheight = 400"),
            rule("back", "width = 500\nheight = 400\nstate = \"maximised\""),
            rule("own", "width = 500\nheight = 400"),
            rule("wide", "width = 500"),
        ]
        .concat(),
    );
    let mut app = app(&desk);
    let large = opens(&mut app, "large", |_| {});
    assert_eq!(sizes(&desk, &app, &large, 1), [(1200, 740); 2], "it is not maximised by that");

    // Its title comes after its first commit, so it is asked with its first picture.
    let late = app.bare_window();
    late.toplevel.set_app_id("late".into());
    late.toplevel.set_title("Film".into());
    app.sync();
    app.paint(&late.surface, (300, 200), BLUE);
    late.surface.commit();
    app.sync();
    assert_eq!(sizes(&desk, &app, &late, 2), [(500, 400); 2]);

    let back = opens(&mut app, "back", |_| {});
    assert_eq!(sizes(&desk, &app, &back, 3), [(1280, 800); 2]);
    back.toplevel.unset_maximized();
    app.sync();
    assert_eq!(asked(&app, &back), (500, 400));

    // An app that was asked and has another one in mind.
    let own = begins(&mut app, "own", |_| {});
    assert_eq!(asked(&app, &own), (500, 400));
    shows(&mut app, &own, (320, 240));
    assert_eq!(sizes(&desk, &app, &own, 4), [(320, 240); 2]);
    let wide = begins(&mut app, "wide", |_| {});
    assert_eq!(asked(&app, &wide), (500, 0));
    shows(&mut app, &wide, (500, 200));
    assert_eq!(sizes(&desk, &app, &wide, 5), [(500, 200); 2]);
}

#[test]
fn a_dialog_is_as_large_as_it_wants_and_lies_over_its_window() {
    let desk = Desk::start(&["1280x800"]);
    settings(
        &desk,
        "tiling.layout = \"dwindle\"\n[[windows.rule]]\napp = \"files\"\nwidth = 900\nheight = 600\nfloating = false\n\
         [[windows.rule]]\napp = \"player\"\nfloating = true",
    );
    let mut app = app(&desk);
    let main = opens(&mut app, "files", |_| {});
    let dialog = begins(&mut app, "files", |toplevel| toplevel.set_parent(Some(&main.toplevel)));
    assert_eq!(asked(&app, &dialog), (0, 0));
    shows(&mut app, &dialog, (300, 200));
    assert!(place(&desk, 1)[2] > 1200., "a tile");
    assert_eq!(place(&desk, 2)[2..], [300., 200.]);
    let player = begins(&mut app, "player", |_| {});
    assert_eq!(asked(&app, &player), (0, 0));
    shows(&mut app, &player, (300, 200));
    assert_eq!(place(&desk, 3)[2..], [300., 200.]);
}

#[test]
fn the_last_rule_that_names_a_place_has_it() {
    let desk = Desk::start(&["1280x800", "1000x800"]);
    settings(
        &desk,
        r#"
        workspaces.count = 3
        [[windows.rule]]
        app = "*"
        workspace = 2
        [[windows.rule]]
        app = "video"
        output = "Headless 2"
        [[windows.rule]]
        app = "both"
        output = "HEADLESS-2"
        workspace = 1
        [[windows.rule]]
        app = "gone"
        output = "DP-9"
        [[windows.rule]]
        app = "back"
        output = "HEADLESS-2"
        [[windows.rule]]
        app = "back"
        workspace = 1
        "#,
    );
    let mut app = app(&desk);
    let mut left = |name: &str, number: u32| {
        let _window = opens(&mut app, name, |_| {});
        desk.advance(ms(500));
        (place(&desk, number)[0] >= 1280., used(&desk) == number)
    };
    assert_eq!(left("other", 1), (false, true), "alone, so it is the last one used");
    assert_eq!(left("video", 2), (true, true), "a later rule names a display");
    assert_eq!(left("both", 3), (true, true));
    assert_eq!(left("gone", 4), (false, false), "a display that is not there says nothing");
    assert_eq!(left("back", 5), (false, true), "on the first workspace of the primary display");
}

/// The shell's model of the desktop.
pub(super) fn model(desk: &Desk) -> (App, DwergDesktopV1) {
    let mut shell = shell(desk);
    let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    shell.sync();
    (shell, model)
}

#[test]
fn a_window_on_a_workspace_that_nobody_sees_asks_to_be_looked_at() {
    let desk = Desk::start(&["1280x800"]);
    settings(&desk, "workspaces.count = 3\n[[windows.rule]]\napp = \"chat\"\nworkspace = 2");
    let (mut shell, model) = model(&desk);
    let workspaces = shell.told(&model).into_iter().filter(|told| told.starts_with("Workspace {")).count();
    assert_eq!(workspaces, 3);
    let mut app = app(&desk);
    for (name, number, asks) in [("notes", 1, false), ("chat", 2, true)] {
        let _window = opens(&mut app, name, |_| {});
        shell.sync();
        let line = format!("Window {{ window: {number},");
        assert_eq!(shell.last(&model, &line).unwrap().contains("Urgent"), asks, "{name}");
    }
    assert_eq!(used(&desk), 1);
}

#[test]
fn a_window_that_returns_from_the_tray_opens_on_its_assigned_workspace() {
    let desk = Desk::start(&["1280x800"]);
    settings(&desk, "workspaces.count = 3\n[[windows.rule]]\napp = \"chat\"\nworkspace = 2");
    let mut app = app(&desk);
    let chat = opens(&mut app, "chat", |_| {});
    assert!(is_on_the_next(&desk));

    chat.surface.attach(None, 0, 0);
    chat.surface.commit();
    app.sync();
    chat.toplevel.set_app_id("chat".into());
    chat.surface.commit();
    draws(&desk, &mut app, &chat, (300, 200));
    assert!(is_on_the_next(&desk));
}

#[test]
fn size_and_state_rules_count_once_for_each_window() {
    let desk = Desk::start(&["1280x800"]);
    settings(
        &desk,
        "[[windows.rule]]\napp = \"mail\"\nstate = \"minimised\"\nwidth = 700\nheight = 500\non-top = true\n\
         [[windows.rule]]\napp = \"game\"\nstate = \"fullscreen\"",
    );
    let mut app = app(&desk);
    let mail = opens(&mut app, "mail", |_| {});
    desk.advance(ms(500));
    assert_ne!(in_front(&desk, 640, 400), "blue", "it is out of the way");
    mail.surface.attach(None, 0, 0);
    mail.surface.commit();
    app.sync();
    // All that it said of itself is forgotten with its picture.
    mail.toplevel.set_app_id("mail".into());
    mail.surface.commit();
    app.sync();
    assert_eq!(asked(&app, &mail), (0, 0));
    draws(&desk, &mut app, &mail, (300, 200));
    assert_eq!(in_front(&desk, 640, 400), "blue", "it comes back because its app wants it seen");
    assert!(!is_over_the_next(&desk, &mut app));

    let game = opens(&mut app, "game", |_| {});
    assert_eq!(asked(&app, &game), (1280, 800));
}

#[test]
fn the_edges_make_quarters_halves_or_nothing() {
    for (edges, corner, side) in [
        ("quarters", [0., 0., 640., 400.], [0., 0., 640., 800.]),
        ("halves", [0., 0., 640., 800.], [0., 0., 640., 800.]),
        ("off", [-50., 0., 300., 200.], [-50., 380., 300., 200.]),
    ] {
        let desk = Desk::start(&["1280x800"]);
        settings(&desk, &format!("tiling.edges = \"{edges}\""));
        let mut app = app(&desk);
        for (to, there) in [((0., 10.), corner), ((0., 400.), side)] {
            let window = window_at(&desk, &mut app, "app", (400., 300.), (300, 200), BLUE);
            carry(&desk, &mut app, &window, (450., 320.), to);
            assert_eq!(desk.report().places.last().unwrap().1, there, "{edges} at {to:?}");
        }
        let window = window_at(&desk, &mut app, "app", (400., 300.), (300, 200), BLUE);
        carry(&desk, &mut app, &window, (450., 320.), (640., 0.));
        let whole = desk.report().places.last().unwrap().1 == [0., 0., 1280., 800.];
        assert_eq!(whole, edges != "off", "{edges}");
    }
}

#[test]
fn a_border_takes_the_neighbour_along_unless_the_file_says_no() {
    let desk = Desk::start(&["1280x800"]);
    let [(mut one, left), (mut two, _right)] = pair(&desk);
    let width = |number| place(&desk, number)[2];
    let mut pulls = |from: f64, to: f64| {
        pull(&desk, &mut one, &left, (from, 400.), ResizeEdge::Right);
        drag(&desk, to, 400.);
        one.sync();
        two.sync();
        answer(&mut one, &left, BLUE);
        button(&desk, false);
        desk.advance(ms(400));
        (width(1), width(2))
    };
    // The windows that are a pair already are none any more.
    settings(&desk, "tiling.together = false");
    assert_eq!(pulls(634., 734.), (740., 640.));
    settings(&desk, "");
    assert_eq!(pulls(734., 634.), (640., 640.), "they do not become one by themselves");
}
