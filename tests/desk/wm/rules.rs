//! What the user's file says of windows.

use dwerg_comp::control::Command;
use dwerg_test::Desk;
use wayland_protocols::xdg::shell::client::xdg_toplevel::XdgToplevel;

use super::{BLUE, GREEN, LEFT, ResizeEdge, answer, app, asked, button, carry, drag, ms, pair, place, pointer, pull};
use crate::windows::{
    click,
    client::{App, Window},
    window_at,
};

const RIGHT: u32 = 273;
const ALT: u32 = 56;
const SUPER: u32 = 125;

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
    (desk.report().windows.last().unwrap().0, in_front(desk, 350, 150))
}

/// Opens a window that says these things of itself before it has a size.
fn opens(app: &mut App, name: &str, says: impl Fn(&XdgToplevel)) -> Window {
    let surface = app.surface();
    let xdg = app.wm.get_xdg_surface(&surface, &app.handle, ());
    let toplevel = xdg.get_toplevel(&app.handle, ());
    toplevel.set_app_id(name.into());
    says(&toplevel);
    surface.commit();
    app.sync();
    app.ack(&xdg);
    let window = Window { surface, xdg, toplevel };
    let (width, height) = asked(app, &window);
    let size = (if width == 0 { 300 } else { width }, if height == 0 { 200 } else { height });
    app.paint(&window.surface, size, BLUE);
    window.surface.commit();
    app.sync();
    window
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
    // Its dialog is where it is, whatever the rules say of that.
    let _dialog = opens(&mut app, "org.example.Player", |toplevel| {
        toplevel.set_title("Film dialog".into());
        toplevel.set_parent(Some(&notes.toplevel));
    });
    assert_eq!(place(&desk, 6), [390., 200., 500., 400.]);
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
    let _green = window_at(&desk, &mut app, "green", (400., 250.), (300, 200), GREEN);
    assert_eq!(in_front(&desk, 600, 400), "green", "one that opens so large is like any other");

    let small = opens(&mut app, "browser", video);
    desk.advance(ms(500));
    click(&desk, 410., 260.);
    assert_eq!((desk.report().windows.last().unwrap().0, in_front(&desk, 600, 400)), (2, "blue"));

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
    let _next = window_at(&desk, &mut app, "green", (400., 250.), (300, 200), GREEN);
    desk.advance(ms(500));
    assert_eq!(in_front(&desk, 600, 400), "green");
}

#[test]
fn a_video_that_gets_large_or_has_a_dialog_is_a_window_like_the_others() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let video = |toplevel: &XdgToplevel| toplevel.set_title("Picture-in-Picture".into());
    let in_front_of_next = |app: &mut App| {
        let next = window_at(&desk, app, "green", (400., 250.), (300, 200), GREEN);
        desk.advance(ms(500));
        let front = in_front(&desk, 600, 400);
        next.toplevel.destroy();
        next.xdg.destroy();
        next.surface.destroy();
        app.sync();
        desk.advance(ms(500));
        front
    };
    let first = opens(&mut app, "browser", video);
    assert_eq!(in_front_of_next(&mut app), "blue");
    app.paint(&first.surface, (1100, 700), BLUE);
    first.surface.commit();
    app.sync();
    assert_eq!(in_front_of_next(&mut app), "green");

    let second = opens(&mut app, "browser", video);
    assert_eq!(in_front_of_next(&mut app), "blue");
    let _dialog = opens(&mut app, "browser", |toplevel| toplevel.set_parent(Some(&second.toplevel)));
    assert_eq!(in_front_of_next(&mut app), "green");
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
    assert_eq!(pulls(638., 738.), (740., 640.));
    settings(&desk, "");
    assert_eq!(pulls(738., 638.), (640., 640.), "they do not become one by themselves");
}
