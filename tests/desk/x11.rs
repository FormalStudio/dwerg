//! X11 apps.

pub mod client;
mod clipboard;
mod drag;
pub mod faults;
mod sizes;
pub mod stall;
mod toast;
mod typing;

use std::process::{Child, Command as Program};

use client::{Launcher, Place, X11App, x11_app, x11_app_of};
use dwerg_comp::control::Command;
use dwerg_test::Desk;
use x11rb::protocol::{
    Event,
    xproto::{AtomEnum, ChangeWindowAttributesAux, ConfigureWindowAux, ConnectionExt as _},
};

use crate::windows::{BLUE, GREEN, LEFT, RED, app, ms, rgba, window_at};

const KEY_A: u32 = 30;
const SUPER: u32 = 125;
/// `KEY_2`.
const TWO: u32 = 3;
/// The words of `WM_STATE`.
const ICONIC: u32 = 3;

fn pointer(desk: &Desk, x: f64, y: f64) {
    desk.control(&Command::Pointer { x, y });
}

fn button(desk: &Desk, pressed: bool) {
    desk.control(&Command::Button { code: LEFT, pressed });
}

fn click(desk: &Desk, x: f64, y: f64) {
    pointer(desk, x, y);
    button(desk, true);
    button(desk, false);
    desk.settle();
}

fn key(desk: &Desk, code: u32) {
    for pressed in [true, false] {
        desk.control(&Command::Key { code, pressed });
    }
    desk.settle();
}

/// The number that the layout has for a window.
fn number(desk: &Desk, title: &str) -> Option<u32> {
    desk.report().windows.into_iter().find(|(.., of)| of == title).map(|(id, ..)| id)
}

/// Where a window is on the desktop at rest, once it is there.
fn place(desk: &Desk, title: &str) -> Place {
    let report = desk.until(title, |report| report.windows.iter().any(|(.., of)| of == title));
    let (id, ..) = report.windows.iter().find(|(.., of)| of == title).unwrap();
    let (_, [x, y, width, height]) = report.places.iter().find(|(of, _)| of == id).unwrap();
    (*x as i16, *y as i16, *width as u16, *height as u16)
}

/// Shows a window and waits for the end of its motion.
fn open(desk: &Desk, app: &X11App, window: u32, title: &str) -> Place {
    app.show(window);
    place(desk, title);
    desk.advance(ms(1000));
    place(desk, title)
}

/// Left, top, width and height of all pixels of a colour.
fn seen(desk: &Desk, color: u32) -> Option<[f64; 4]> {
    desk.frame();
    desk.capture(1).bounds(rgba(color))
}

/// Whether there is something around the window at a place that its app did not draw, and at its corner.
fn is_framed(desk: &Desk, (x, y, width, height): Place) -> (bool, bool) {
    let [bare, framed] = [false, true].map(|on| {
        desk.control(&Command::Settings { toml: format!("windows.round-corners = {on}") });
        desk.frame();
        desk.capture(1)
    });
    let (left, top) = (x as u32, y as u32);
    let differs = |x: u32, y: u32| bare.at(x, y) != framed.at(x, y);
    (differs(left + u32::from(width) / 2, top + u32::from(height) + 1), differs(left, top))
}

#[test]
fn a_window_has_a_frame_and_a_menu_or_a_maximized_one_has_none() {
    let desk = Desk::start(&["1280x800"]);
    let app = x11_app(&desk);
    let place = (300, 200, 400, 300);
    let window = app.window("window", place, BLUE);
    let place = open(&desk, &app, window, "window");
    assert_eq!(is_framed(&desk, place), (true, true));
    app.ask_state(window, true, ["_NET_WM_STATE_MAXIMIZED_VERT", "_NET_WM_STATE_MAXIMIZED_HORZ"]);
    desk.advance(ms(1000));
    let [bare, framed] = [false, true].map(|on| {
        desk.control(&Command::Settings { toml: format!("windows.round-corners = {on}") });
        desk.frame();
        desk.capture(1)
    });
    assert!(bare == framed);
    app.ask_state(window, false, ["_NET_WM_STATE_MAXIMIZED_VERT", "_NET_WM_STATE_MAXIMIZED_HORZ"]);
    app.menu("menu", (350, 250, 200, 150), RED);
    desk.until("the menu is there", |_| desk.capture(1).at(400, 300) == rgba(RED));
    desk.advance(ms(1000));
    assert_eq!(is_framed(&desk, (350, 250, 200, 150)), (false, false));
}

fn floats((x, y, width, height): Place) -> [f64; 4] {
    [x.into(), y.into(), width.into(), height.into()]
}

fn at(x: i32, y: i32) -> ConfigureWindowAux {
    ConfigureWindowAux::new().x(x).y(y)
}

#[test]
fn a_window_opens_where_there_is_room_or_where_its_app_wants_it() {
    let desk = Desk::start(&["800x600"]);
    let app = x11_app(&desk);
    let window = app.window("anywhere", (0, 0, 200, 100), BLUE);
    let is = open(&desk, &app, window, "anywhere");
    assert_eq!((is.2, is.3), (200, 100));
    assert_ne!((is.0, is.1), (0, 0), "it has said nothing of a place");
    assert_eq!((seen(&desk, BLUE), app.place(window)), (Some(floats(is)), is));

    let asks = app.window("asks", (0, 0, 120, 80), GREEN);
    app.configure(asks, &at(31, 400));
    assert_eq!(open(&desk, &app, asks, "asks"), (31, 400, 120, 80));
    let hints = app.window("hints", (500, 57, 120, 80), RED);
    // The user has chosen the place.
    app.numbers(hints, AtomEnum::WM_NORMAL_HINTS.into(), AtomEnum::WM_SIZE_HINTS, &[&[1][..], &[0; 17]].concat());
    assert_eq!(open(&desk, &app, hints, "hints"), (500, 57, 120, 80));
    assert_eq!((seen(&desk, RED), app.place(hints)), (Some([500., 57., 120., 80.]), (500, 57, 120, 80)));

    let sized = app.window("sized", (0, 0, 1, 1), GREEN);
    app.configure(sized, &at(0, 0).width(120).height(80));
    let is = open(&desk, &app, sized, "sized");
    assert_ne!((is.0, is.1), (0, 0), "it has named the place that it had");
    assert_eq!((is.2, is.3), (120, 80));
    let high = app.window("high", (0, 0, 120, 80), GREEN);
    app.configure(high, &at(300, -60));
    assert_eq!(open(&desk, &app, high, "high"), (300, 0, 120, 80), "a hand has to reach its top");
    let covers = app.window("covers", (0, 0, 800, 601), GREEN);
    app.configure(covers, &at(0, -1));
    assert_eq!(open(&desk, &app, covers, "covers"), (0, -1, 800, 601));
}

#[test]
fn a_window_that_nobody_asked_for_opens_without_the_keyboard() {
    let desk = Desk::start(&["800x600"]);
    let app = x11_app(&desk);
    let active = || app.property(app.root, "_NET_ACTIVE_WINDOW");
    let used = app.window("used", (0, 0, 100, 100), BLUE);
    open(&desk, &app, used, "used");
    assert_eq!(active(), [used]);
    for (title, time) in [("silent", 0), ("asked for", 1)] {
        let window = app.window(title, (0, 0, 100, 100), GREEN);
        app.numbers(window, app.atom("_NET_WM_USER_TIME"), AtomEnum::CARDINAL, &[time]);
        open(&desk, &app, window, title);
        assert_eq!(active(), [if time == 0 { used } else { window }], "{title}");
    }
}

/// An app with a process of its own, as all but the windows of one app are. This test is the parent of each.
struct Alone {
    app: X11App,
    process: Child,
}

impl Alone {
    fn start(desk: &Desk) -> Self {
        let (app, process) = x11_app_of(desk, Program::new("sleep").arg("600"));
        Self { app, process }
    }
}

impl Drop for Alone {
    fn drop(&mut self) {
        self.process.kill().ok();
        self.process.wait().ok();
    }
}

/// The window that X11 says is in use.
fn active(app: &X11App) -> Vec<u32> {
    app.property(app.root, "_NET_ACTIVE_WINDOW")
}

/// Shows a window that perhaps nobody sees, and waits until the compositor has it.
fn shows(desk: &Desk, app: &X11App, title: &str) -> u32 {
    let window = app.window(title, (0, 0, 100, 100), GREEN);
    app.show(window);
    desk.until("it is there", |report| report.windows.iter().any(|(.., of)| of == title));
    window
}

/// An X11 app in which the user has clicked, and its window.
fn used(desk: &Desk) -> (Alone, u32) {
    let used = Alone::start(desk);
    let window = uses(desk, &used.app);
    (used, window)
}

/// Opens a window of an app and clicks in it. What is called `other` or is a game opens on a workspace that nobody sees from
/// then on.
fn uses(desk: &Desk, app: &X11App) -> u32 {
    // An app that starts here gives the desk settings of its own.
    let rule = |of: &str| format!("\n[[windows.rule]]\n{of}\nworkspace = 3");
    let (other, game) = (rule("app = 'other'"), rule("app = 'steam_app_*'"));
    let toml = format!("workspaces.count = 3\n[windows]\nround-corners = false{other}{game}");
    desk.control(&Command::Settings { toml });
    let window = app.window("used", (0, 0, 100, 100), BLUE);
    let (x, y, width, height) = open(desk, app, window, "used");
    click(desk, f64::from(x) + f64::from(width) / 2., f64::from(y) + f64::from(height) / 2.);
    assert_eq!(active(app), [window]);
    window
}

/// All X11 apps are one client, and a click in one of them says nothing of the others.
#[test]
fn a_click_in_an_x11_app_takes_nobody_to_the_workspace_of_another() {
    let desk = Desk::start(&["800x600"]);
    let other = Alone::start(&desk);
    let (used, window) = used(&desk);
    shows(&desk, &other.app, "other");
    desk.advance(ms(1000));
    assert_eq!(active(&used.app), [window]);
    assert!(seen(&desk, BLUE).is_some() && seen(&desk, GREEN).is_none());
}

#[test]
fn an_x11_game_waits_for_who_types_in_another_x11_app_and_then_comes_into_view() {
    let desk = Desk::start(&["800x600"]);
    let game = Alone::start(&desk);
    let (used, window) = used(&desk);
    (0..3).for_each(|_| key(&desk, KEY_A));
    let steam = shows(&desk, &game.app, "steam_app_284160");
    game.app.ask(steam, "_NET_ACTIVE_WINDOW", [1, 0, 0, 0, 0]);
    game.app.events();
    assert_eq!(typed(&desk, &used.app), [(window, KEY_A as u8 + 8)], "the next letter is for it as well");
    assert!(!game.app.events().iter().any(|event| matches!(event, Event::KeyPress(_))));
    assert!(seen(&desk, GREEN).is_none(), "its workspace is not in view");
    desk.advance(ms(3000));
    assert_eq!(active(&game.app), [steam]);
    assert!(seen(&desk, GREEN).is_some());
}

#[test]
fn an_x11_game_that_waits_and_asks_for_the_focus_itself_takes_nobody_back_from_an_empty_workspace() {
    for goes in [true, false] {
        let desk = Desk::start(&["800x600"]);
        let game = Alone::start(&desk);
        let (_used, _) = used(&desk);
        (0..3).for_each(|_| key(&desk, KEY_A));
        let steam = shows(&desk, &game.app, "steam_app_284160");
        if goes {
            desk.control(&Command::Key { code: SUPER, pressed: true });
            key(&desk, TWO);
            desk.control(&Command::Key { code: SUPER, pressed: false });
        }
        game.app.ask(steam, "_NET_ACTIVE_WINDOW", [1, 0, 0, 0, 0]);
        game.app.events();
        assert_ne!(active(&game.app), [steam]);
        desk.advance(ms(3000));
        assert_eq!(active(&game.app) == [steam], !goes);
        assert_eq!(seen(&desk, GREEN).is_some(), !goes);
    }
}

/// A launcher that shows its menu with one process and starts the game with another.
#[test]
fn an_x11_game_opens_over_the_fullscreen_menu_of_its_own_launcher_and_not_over_that_of_another() {
    // No rule is for the first, so it opens in sight.
    for title in ["game", "steam_app_284160"] {
        for is_own in [true, false] {
            let desk = Desk::start(&["800x600"]);
            let (mut launcher, mut other) = (Launcher::start(&desk), Launcher::start(&desk));
            let menu = launcher.begins();
            let window = uses(&desk, &menu);
            menu.ask_state(window, true, ["_NET_WM_STATE_FULLSCREEN", ""]);
            desk.advance(ms(1000));
            let game = if is_own { &mut launcher } else { &mut other }.begins();
            let own = shows(&desk, &game, title);
            desk.advance(ms(1000));
            assert_eq!(active(&menu), [if is_own { own } else { window }], "{title}, its own: {is_own}");
            assert_eq!(seen(&desk, GREEN).is_some(), is_own, "{title}");
        }
    }
}

#[test]
fn an_x11_window_does_not_open_over_the_fullscreen_one_of_another_x11_app() {
    let desk = Desk::start(&["800x600"]);
    let (used, window) = used(&desk);
    used.app.ask_state(window, true, ["_NET_WM_STATE_FULLSCREEN", ""]);
    desk.advance(ms(1000));
    // What began before the click would not be in front in any case.
    let other = Alone::start(&desk);
    shows(&desk, &other.app, "unasked");
    desk.advance(ms(1000));
    assert_eq!(active(&used.app), [window]);
    let own = shows(&desk, &used.app, "its own");
    desk.advance(ms(1000));
    assert_eq!(active(&used.app), [own]);
}

/// A commit of Xwayland is held back like that of any app: a large picture is read by a thread, and one that a GPU draws is
/// waited for.
#[test]
fn a_window_whose_picture_takes_time_is_seen_once_that_is_there() {
    let desk = Desk::start(&["800x600"]);
    desk.control(&Command::Apart);
    let app = x11_app(&desk);
    let large = app.window("large", (0, 0, 600, 500), BLUE);
    app.configure(large, &at(20, 20));
    open(&desk, &app, large, "large");
    desk.until("it is seen", |_| seen(&desk, BLUE) == Some([20., 20., 600., 500.]));

    let size = (120, 80);
    desk.control(&Command::Ready { size, ready: false });
    let drawn = app.window("drawn", (0, 0, 120, 80), GREEN);
    app.configure(drawn, &at(650, 500));
    app.show(drawn);
    desk.until("its picture is waited for", |report| report.waiting > 0);
    assert_eq!(seen(&desk, GREEN), None);
    desk.control(&Command::Ready { size, ready: true });
    desk.until("it is seen", |_| seen(&desk, GREEN) == Some([650., 500., 120., 80.]));
}

/// An app that shows a window and only then says what it is to be like is not held to the first of it.
#[test]
fn a_window_that_changes_before_its_first_picture_opens_as_it_is_by_then() {
    let desk = Desk::start(&["800x600"]);
    let app = x11_app(&desk);
    for (title, color) in [("one", BLUE), ("two", GREEN), ("three", RED)] {
        let window = app.window(title, (0, 0, 10, 10), color);
        app.connection.map_window(window).unwrap();
        app.configure(window, &at(100, 200).width(150).height(80));
        place(&desk, title);
        desk.advance(ms(1000));
        desk.until(title, |_| desk.capture(1).bounds(rgba(color)) == Some([100., 200., 150., 80.]));
        assert_eq!(app.place(window), (100, 200, 150, 80));
        app.connection.destroy_window(window).unwrap();
        app.sync();
    }
}

/// Shows a menu on which nothing is drawn until `changes` is done, so that Xwayland has no picture to give.
fn held_menu(desk: &Desk, app: &X11App, title: &str, place: Place, color: u32, changes: impl FnOnce(u32)) -> u32 {
    let menu = app.bare(title, place, color);
    let nothing = ChangeWindowAttributesAux::new().background_pixmap(x11rb::NONE);
    app.connection.change_window_attributes(menu, &nothing).unwrap();
    app.show(menu);
    // Until the desktop has its surface, which nothing tells.
    std::thread::sleep(ms(100));
    desk.settle();
    assert_eq!(desk.report().places.iter().filter(|(_, at)| *at == floats(place)).count(), 0, "it has a picture");
    changes(menu);
    app.sync();
    desk.settle();
    let color = ChangeWindowAttributesAux::new().background_pixel(color & 0xff_ffff);
    app.connection.change_window_attributes(menu, &color).unwrap();
    app.connection.clear_area(false, menu, 0, 0, 0, 0).unwrap();
    app.sync();
    menu
}

#[test]
fn a_menu_that_changes_before_its_first_picture_opens_as_it_is_by_then() {
    let desk = Desk::start(&["800x600"]);
    let app = x11_app(&desk);
    held_menu(&desk, &app, "moved", (10, 10, 150, 80), BLUE, |menu| app.configure(menu, &at(300, 200)));
    desk.until("it has moved", |_| seen(&desk, BLUE) == Some([300., 200., 150., 80.]));
    held_menu(&desk, &app, "larger", (10, 10, 50, 50), GREEN, |menu| {
        app.configure(menu, &at(20, 30).width(90).height(70));
    });
    desk.until("it is larger", |_| seen(&desk, GREEN) == Some([20., 30., 90., 70.]));
    let menu = held_menu(&desk, &app, "with a shadow", (500, 400, 120, 90), RED, |menu| {
        app.numbers(menu, app.atom("_GTK_FRAME_EXTENTS"), AtomEnum::CARDINAL, &[20, 20, 10, 30]);
        app.sync();
    });
    let is_there = |_: &_| seen(&desk, RED) == Some([500., 400., 120., 90.]);
    desk.until("it is where it was", is_there);
    app.numbers(menu, app.atom("_GTK_FRAME_EXTENTS"), AtomEnum::CARDINAL, &[5, 5, 15, 5]);
    app.sync();
    desk.advance(ms(500));
    desk.until("it still is", is_there);
}

/// The size of a window in X11 is that without its border.
#[test]
fn a_menu_with_a_border_is_as_large_as_that() {
    let desk = Desk::start(&["800x600"]);
    let app = x11_app(&desk);
    // Some toolkits say only then that it is one.
    let menu = app.window("menu", (100, 60, 80, 50), BLUE);
    let is_bare = ChangeWindowAttributesAux::new().border_pixel(BLUE & 0xff_ffff).override_redirect(1);
    app.connection.change_window_attributes(menu, &is_bare).unwrap();
    app.configure(menu, &ConfigureWindowAux::new().border_width(3));
    app.show(menu);
    let is = |what, place| desk.until(what, |_| seen(&desk, BLUE) == Some(place));
    is("it opens", [100., 60., 86., 56.]);
    app.configure(menu, &at(200, 90));
    is("it moves", [200., 90., 86., 56.]);
    app.configure(menu, &at(150, 70).width(120).height(90));
    is("it is larger", [150., 70., 126., 96.]);
}

/// Every picture can be older than the size that a window has by then. One of a game that filled the display does not make it
/// fullscreen again.
#[test]
fn a_window_that_changes_around_its_first_pictures_keeps_the_last_size() {
    let desk = Desk::start(&["800x600"]);
    let app = x11_app(&desk);
    for round in 0..16 {
        let (wait, kind) = (ms(round / 4 * 3), round % 4);
        let title = format!("round {round}.exe");
        let place = (20, 20, 50, 50);
        let window = if kind == 0 { app.bare(&title, place, BLUE) } else { app.window(&title, place, BLUE) };
        app.show(window);
        let sizes = if kind < 2 { [(90, 90), (130, 130), (170, 170)] } else { [(90, 90), (50, 50), (90, 90)] };
        for (width, height) in sizes {
            std::thread::sleep(wait);
            app.configure(window, &at(100, 60).width(width).height(height));
            desk.frame();
        }
        if kind == 3 {
            app.configure(window, &at(0, 0).width(800).height(600));
            desk.frame();
        }
        std::thread::sleep(wait);
        app.configure(window, &at(100, 60).width(50).height(50));
        let is_there = |_: &_| seen(&desk, BLUE) == Some([100., 60., 50., 50.]);
        desk.until(&title, is_there);
        desk.advance(ms(1000));
        desk.until(&title, is_there);
        assert_eq!(app.place(window), (100, 60, 50, 50), "{title}");
        app.connection.destroy_window(window).unwrap();
        app.sync();
        desk.until("it is gone", |_| seen(&desk, BLUE).is_none());
    }
}

/// GTK draws its shadow inside of its windows, and names the place of the whole.
#[test]
fn a_window_with_a_shadow_of_its_own_opens_where_it_says() {
    let desk = Desk::start(&["800x600"]);
    let app = x11_app(&desk);
    for (title, early) in [("from the start", true), ("a moment later", false)] {
        let window = app.window(title, if early { (0, 0, 240, 160) } else { (0, 0, 30, 30) }, BLUE);
        app.numbers(window, app.atom("_GTK_FRAME_EXTENTS"), AtomEnum::CARDINAL, &[20, 20, 10, 30]);
        if early {
            app.configure(window, &at(100, 60));
        }
        app.connection.map_window(window).unwrap();
        app.configure(window, &at(100, 60).width(240).height(160));
        place(&desk, title);
        desk.advance(ms(1000));
        desk.settle();
        assert_eq!((app.place(window), place(&desk, title)), ((100, 60, 240, 160), (120, 70, 200, 120)), "{title}");
        app.connection.destroy_window(window).unwrap();
        app.sync();
    }
}

#[test]
fn a_window_is_fullscreen_for_its_size_only_if_it_opens_with_that() {
    let desk = Desk::start(&["800x600"]);
    let app = x11_app(&desk);
    let is_full = |window| app.is(window, "_NET_WM_STATE_FULLSCREEN");
    for title in ["one", "two", "three"] {
        let window = app.window(title, (0, 0, 800, 600), BLUE);
        app.connection.map_window(window).unwrap();
        app.configure(window, &at(100, 60).width(200).height(100));
        place(&desk, title);
        desk.advance(ms(1000));
        desk.until(title, |_| seen(&desk, BLUE) == Some([100., 60., 200., 100.]));
        assert_eq!((app.place(window), is_full(window)), ((100, 60, 200, 100), false));
        app.connection.destroy_window(window).unwrap();
        app.sync();
    }
    let window = app.window("grows", (50, 50, 200, 100), BLUE);
    app.connection.map_window(window).unwrap();
    app.configure(window, &at(0, 0).width(800).height(600));
    place(&desk, "grows");
    desk.until("it is fullscreen", |_| is_full(window));
}

#[test]
fn a_window_has_a_title_bar_unless_its_hints_refuse_it() {
    let desk = Desk::start(&["800x600"]);
    let app = x11_app(&desk);
    let window = app.titled("it", (0, 0, 200, 100), BLUE);
    app.configure(window, &at(100, 60));
    open(&desk, &app, window, "it");
    desk.advance(ms(500));
    let is = |all: Place, own: Place, bar: u32| {
        let [x, y, width, height] = floats(own);
        // With a bar there is a line inside its edge.
        let inside = if bar > 0 { [x + 1., y, width - 2., height - 1.] } else { [x, y, width, height] };
        desk.until("it is seen", |_| {
            desk.advance(ms(16));
            seen(&desk, BLUE) == Some(inside)
        });
        assert_eq!((place(&desk, "it"), app.place(window)), (all, own));
        assert_eq!(app.property(window, "_NET_FRAME_EXTENTS"), [0, 0, bar, 0]);
    };
    is((100, 60, 200, 146), (100, 106, 200, 100), 46);
    // What it asks for is the size of its own part, and the place of the whole.
    app.configure(window, &at(200, 80).width(300).height(150));
    is((200, 80, 300, 196), (200, 126, 300, 150), 46);
    app.decorated(window, false);
    is((200, 80, 300, 196), (200, 80, 300, 196), 0);
    app.decorated(window, true);
    is((200, 80, 300, 196), (200, 126, 300, 150), 46);
}

/// Types a letter, and says which windows heard of what key.
fn typed(desk: &Desk, app: &X11App) -> Vec<(u32, u8)> {
    app.events();
    key(desk, KEY_A);
    let keys = app.events().into_iter().filter_map(|event| match event {
        Event::KeyPress(key) => Some((key.event, key.detail)),
        _ => None,
    });
    keys.collect()
}

#[test]
fn a_window_that_was_alone_and_comes_back_has_the_keyboard_again() {
    let desk = Desk::start(&["800x600"]);
    let app = x11_app(&desk);
    let window = app.window("alone", (0, 0, 200, 200), BLUE);
    let active = || app.property(app.root, "_NET_ACTIVE_WINDOW");
    let code = KEY_A as u8 + 8;
    for _ in 0..2 {
        open(&desk, &app, window, "alone");
        assert_eq!(typed(&desk, &app), [(window, code)]);
        app.connection.unmap_window(window).unwrap();
        app.sync();
        desk.until("it is gone", |report| report.windows.is_empty());
        desk.settle();
        assert_eq!(active(), [0]);
    }
    open(&desk, &app, window, "alone");
    app.ask(window, "WM_CHANGE_STATE", [ICONIC, 0, 0, 0, 0]);
    desk.settle();
    assert_eq!((typed(&desk, &app), active()), (vec![], vec![0]));
}

#[test]
fn the_window_in_use_has_the_keyboard_and_no_other() {
    let desk = Desk::start(&["800x600"]);
    let (app, mut other) = (x11_app(&desk), app(&desk));
    let [one, two] = [("one", 20, BLUE), ("two", 300, GREEN)].map(|(title, x, color)| {
        let window = app.window(title, (0, 0, 200, 200), color);
        app.configure(window, &at(x, 100));
        open(&desk, &app, window, title);
        window
    });
    let _wayland = window_at(&desk, &mut other, "wayland", (550., 100.), (200, 200), RED);
    desk.advance(ms(1000));
    let typed = |x: f64| {
        click(&desk, x, 200.);
        typed(&desk, &app)
    };
    let code = KEY_A as u8 + 8;
    assert_eq!(typed(100.), [(one, code)]);
    assert!(app.is(one, "_NET_WM_STATE_FOCUSED") && !app.is(two, "_NET_WM_STATE_FOCUSED"));
    assert_eq!(app.property(app.root, "_NET_ACTIVE_WINDOW"), [one]);
    assert_eq!(typed(400.), [(two, code)]);
    assert_eq!(typed(650.), [], "a Wayland window is in use");
    let focus = app.connection.get_input_focus().unwrap().reply().unwrap().focus;
    assert!(focus != one && focus != two);
}

#[test]
fn a_window_moves_and_resizes_by_its_app_and_by_the_hand() {
    let desk = Desk::start(&["800x600"]);
    let app = x11_app(&desk);
    let window = app.window("it", (0, 0, 200, 100), BLUE);
    app.configure(window, &at(100, 100));
    open(&desk, &app, window, "it");
    let is = |place: Place| {
        desk.advance(ms(500));
        assert_eq!((self::place(&desk, "it"), app.place(window)), (place, place));
        assert_eq!(seen(&desk, BLUE), Some(floats(place)));
    };
    app.configure(window, &at(150, 120));
    is((150, 120, 200, 100));
    app.configure(window, &at(50, 60).width(300).height(240));
    is((50, 60, 300, 240));

    let drag = |direction: u32, (x, y): (f64, f64), by: (f64, f64)| {
        pointer(&desk, x, y);
        button(&desk, true);
        app.sync();
        app.connection.ungrab_pointer(x11rb::CURRENT_TIME).unwrap();
        app.ask(window, "_NET_WM_MOVERESIZE", [x as u32, y as u32, direction, 1, 1]);
        for part in [0.5, 1.] {
            pointer(&desk, x + by.0 * part, y + by.1 * part);
            desk.advance(ms(50));
        }
        button(&desk, false);
    };
    drag(8, (100., 100.), (200., 70.));
    is((250, 130, 300, 240));
    let wm_state = app.atom("WM_STATE");
    let changes = ChangeWindowAttributesAux::new().event_mask(x11rb::protocol::xproto::EventMask::PROPERTY_CHANGE);
    app.connection.change_window_attributes(window, &changes).unwrap();
    app.events();
    drag(4, (549., 369.), (40., -30.));
    is((250, 130, 340, 210));
    assert!(!app.events().iter().any(|e| matches!(e, Event::PropertyNotify(p) if p.atom == wm_state)));
}

/// A desktop client like Steam restores its last monitor's geometry and draws its own title bar.
#[test]
fn a_restored_x11_window_tiles_and_its_title_bar_can_maximize_and_drag() {
    for source in ["hint", "configure", "size"] {
        restored(source);
    }
}

fn restored(source: &str) {
    let desk = Desk::start(&["1600x1000*2"]);
    let app = x11_app(&desk);
    desk.control(&Command::Settings {
        toml: "tiling.layout = 'scrolling'\ntiling.outer-gap = 8\ntiling.column-width = 0.6666666666666666\n[[windows.rule]]\napp = '*'\ntitle = 'size'\nwidth = 620".into(),
    });
    // A lone scrolling column always fills the display.
    let first = app.window("first", (0, 0, 600, 450), GREEN);
    open(&desk, &app, first, "first");
    let window = app.window(source, (240, 920, 1900, 1150), BLUE);
    if source == "configure" {
        app.configure(window, &at(250, 930));
    }
    app.atoms(window, "_NET_WM_WINDOW_TYPE", &["_NET_WM_WINDOW_TYPE_NORMAL"]);
    let mut hints = [0; 18];
    hints[..7].copy_from_slice(&[u32::from(source == "hint") | 16, 240, 920, 0, 0, 1060, 640]);
    app.numbers(window, AtomEnum::WM_NORMAL_HINTS.into(), AtomEnum::WM_SIZE_HINTS, &hints);
    let tile = open(&desk, &app, window, source);
    assert_eq!((tile.1, tile.3), (8, 484));
    assert!((520..540).contains(&tile.2), "{tile:?}");
    let there = app.place(window);
    assert_eq!(there, (tile.0 * 2, 16, tile.2 * 2, 968));
    app.configure(window, &at(240, 920).width(1900).height(1150));
    desk.advance(ms(500));
    assert_eq!(app.place(window), there);

    let toggle = || {
        let [one, other] = ["_NET_WM_STATE_MAXIMIZED_VERT", "_NET_WM_STATE_MAXIMIZED_HORZ"].map(|name| app.atom(name));
        app.ask(window, "_NET_WM_STATE", [2, one, other, 1, 0]);
        desk.advance(ms(500));
    };
    toggle();
    assert_eq!(app.place(window), (0, 0, 1600, 1000));
    toggle();
    assert_eq!(app.place(window), there);

    pointer(&desk, 400., 24.);
    button(&desk, true);
    app.connection.ungrab_pointer(x11rb::CURRENT_TIME).unwrap();
    app.ask(window, "_NET_WM_MOVERESIZE", [800, 48, 8, 1, 1]);
    pointer(&desk, 450., 94.);
    desk.advance(ms(500));
    let held = place(&desk, source);
    assert_eq!(held.1, 78);
    assert!(held.2 <= 800 && held.3 <= 500, "{source}: {held:?}");
    if source == "size" {
        assert_eq!(held.2, 620);
    }
    button(&desk, false);
}

fn steam_window(desk: &Desk, app: &X11App, scale: u16) -> u32 {
    let window = app.window("Steam", (0, 0, 1100 * scale, 640 * scale), BLUE);
    app.text(window, AtomEnum::WM_CLASS.into(), "steamwebhelper\0steam\0");
    app.atoms(window, "_NET_WM_WINDOW_TYPE", &["_NET_WM_WINDOW_TYPE_NORMAL"]);
    let mut hints = [0; 18];
    hints[0] = 16;
    hints[5] = 1010 * u32::from(scale);
    hints[6] = 600 * u32::from(scale);
    app.numbers(window, AtomEnum::WM_NORMAL_HINTS.into(), AtomEnum::WM_SIZE_HINTS, &hints);
    app.configure(window, &at(40 * i32::from(scale), 50 * i32::from(scale)));
    assert_eq!(open(desk, app, window, "Steam"), (40, 50, 1100, 640));
    window
}

#[test]
fn steam_moves_without_a_client_message_and_keeps_its_controls() {
    let desk = Desk::start(&["2600x1600*2"]);
    let app = x11_app(&desk);
    let window = steam_window(&desk, &app, 2);
    for (x, y) in [(70., 66.), (1090., 66.), (560., 100.)] {
        app.events();
        click(&desk, x, y);
        assert!(app.events().iter().any(|e| matches!(e, Event::ButtonPress(p) if p.event == window)));
    }
    pointer(&desk, 560., 66.);
    button(&desk, true);
    pointer(&desk, 640., 136.);
    desk.advance(ms(100));
    assert_eq!(place(&desk, "Steam"), (120, 120, 1100, 640));
    button(&desk, false);
}

#[test]
fn steam_resize_previews_each_frame_and_sends_only_the_latest_size() {
    let desk = Desk::start(&["1300x800"]);
    let app = x11_app(&desk);
    // x11_app disables the desktop frame, including the border that starts a resize.
    desk.control(&Command::Settings { toml: "windows.round-corners = true".into() });
    let window = steam_window(&desk, &app, 1);
    let shown = |width: u16| {
        let [x, y, w, h] = seen(&desk, BLUE).unwrap();
        // The hairline covers the outermost pixels.
        assert!((x - 40.).abs() <= 2. && (y - 50.).abs() <= 2. && (h - 640.).abs() <= 4.);
        assert!((w - f64::from(width)).abs() <= 4., "got {w}, wanted {width}");
    };
    pointer(&desk, 1143., 250.);
    button(&desk, true);
    for by in [10, 20, 30, 40, 50, 60, 70, 80] {
        pointer(&desk, 1143. + f64::from(by), 250.);
        desk.advance(ms(16));
        shown(1100 + by);
        assert_eq!(app.place(window).2, 1100);
    }
    desk.advance(ms(250));
    assert_eq!(app.place(window).2, 1180);
    pointer(&desk, 1203., 250.);
    desk.advance(ms(16));
    button(&desk, false);
    desk.advance(ms(32));
    assert_eq!(app.place(window), (40, 50, 1160, 640));
    shown(1160);
}

#[test]
fn an_x11_title_bar_keeps_the_button_grab_across_a_key_press() {
    let desk = Desk::start(&["800x600"]);
    let app = x11_app(&desk);
    let window = app.window("own bar", (0, 0, 300, 240), BLUE);
    app.configure(window, &at(50, 60));
    open(&desk, &app, window, "own bar");
    pointer(&desk, 100., 78.);
    button(&desk, true);
    // A client may wait for a threshold before handing the drag to the window manager.
    pointer(&desk, 112., 83.);
    key(&desk, KEY_A);
    app.connection.ungrab_pointer(x11rb::CURRENT_TIME).unwrap();
    app.ask(window, "_NET_WM_MOVERESIZE", [112, 83, 8, 1, 1]);
    pointer(&desk, 180., 110.);
    desk.advance(ms(50));
    button(&desk, false);
    desk.advance(ms(500));
    assert_eq!(place(&desk, "own bar"), (130, 92, 300, 240));
}

#[test]
fn a_window_is_maximised_fullscreen_minimised_and_closed() {
    let desk = Desk::start(&["800x600"]);
    let app = x11_app(&desk);
    let window = app.window("it", (0, 0, 200, 100), BLUE);
    app.atoms(window, "WM_PROTOCOLS", &["WM_DELETE_WINDOW"]);
    let free = open(&desk, &app, window, "it");
    const BOTH: [&str; 2] = ["_NET_WM_STATE_MAXIMIZED_VERT", "_NET_WM_STATE_MAXIMIZED_HORZ"];
    const FULL: [&str; 2] = ["_NET_WM_STATE_FULLSCREEN", ""];
    let all = (0, 0, 800, 600);
    for state in [BOTH, FULL] {
        for (on, place) in [(true, all), (false, free)] {
            app.ask_state(window, on, state);
            desk.advance(ms(1000));
            assert_eq!((self::place(&desk, "it"), app.place(window)), (place, place), "{state:?} {on}");
            assert_eq!((app.is(window, state[0]), seen(&desk, BLUE)), (on, Some(floats(place))), "{state:?} {on}");
        }
    }
    app.ask(window, "WM_CHANGE_STATE", [ICONIC, 0, 0, 0, 0]);
    desk.advance(ms(1000));
    assert_eq!(seen(&desk, BLUE), None);
    assert!(app.is(window, "_NET_WM_STATE_HIDDEN"));
    app.ask(window, "_NET_ACTIVE_WINDOW", [1, 0, 0, 0, 0]);
    desk.advance(ms(1000));
    assert_eq!(seen(&desk, BLUE), Some(floats(free)));
    assert!(!app.is(window, "_NET_WM_STATE_HIDDEN"));

    app.events();
    desk.control(&Command::Settings { toml: "[keys]\nclose = [\"Super+x\"]".into() });
    for pressed in [true, false] {
        for code in [125, 45] {
            desk.control(&Command::Key { code, pressed });
        }
    }
    desk.settle();
    let closes = |event: &Event| matches!(event, Event::ClientMessage(it) if it.data.as_data32()[0] == app.atom("WM_DELETE_WINDOW"));
    assert!(app.events().iter().any(closes), "it was not asked to close");
    app.connection.destroy_window(window).unwrap();
    app.sync();
    desk.advance(ms(1000));
    assert_eq!((number(&desk, "it"), seen(&desk, BLUE)), (None, None));
}

/// What opens a window by itself is told where it is and comes over what is there, a fullscreen window too.
#[test]
fn a_menu_is_where_its_app_puts_it_and_leaves_the_keyboard() {
    let desk = Desk::start(&["800x600"]);
    let app = x11_app(&desk);
    let window = app.window("it", (0, 0, 200, 100), BLUE);
    open(&desk, &app, window, "it");
    app.ask_state(window, true, ["_NET_WM_STATE_FULLSCREEN", ""]);
    desk.advance(ms(1000));
    for corner in [(0, 0, 90, 70), (710, 530, 90, 70), (333, 211, 90, 70)] {
        let menu = app.menu("menu", corner, GREEN);
        desk.until("the menu is there", |_| desk.capture(1).bounds(rgba(GREEN)) == Some(floats(corner)));
        app.events();
        click(&desk, f64::from(corner.0) + 5., f64::from(corner.1) + 5.);
        key(&desk, KEY_A);
        let events = app.events();
        let pressed = events.iter().find_map(|event| match event {
            Event::ButtonPress(press) => Some((press.event, press.event_x, press.event_y, press.root_x, press.root_y)),
            _ => None,
        });
        assert_eq!(pressed, Some((menu, 5, 5, corner.0 + 5, corner.1 + 5)));
        assert!(events.iter().any(|event| matches!(event, Event::KeyPress(key) if key.event == window)));
        app.configure(menu, &at(20, 30));
        assert_eq!(seen(&desk, GREEN), Some([20., 30., 90., 70.]), "it moves itself");
        app.configure(menu, &at(40, 50).width(60));
        desk.until("it has moved with another size", |_| {
            desk.capture(1).bounds(rgba(GREEN)) == Some([40., 50., 60., 70.])
        });
        app.connection.destroy_window(menu).unwrap();
        app.sync();
        desk.until("the menu is gone", |_| desk.capture(1).bounds(rgba(GREEN)).is_none());
    }
}

/// Like a tool palette, or a panel that an app opens from its own icon.
#[test]
fn a_window_that_skips_the_taskbar_is_used_by_a_click_and_in_no_list() {
    let desk = Desk::start(&["800x600"]);
    let app = x11_app(&desk);
    let window = app.window("it", (0, 0, 200, 100), BLUE);
    app.configure(window, &at(50, 60));
    open(&desk, &app, window, "it");
    let skips = |title: &str, x: i32, color: u32| {
        let window = app.window(title, (0, 0, 200, 100), color);
        app.configure(window, &at(x, 300));
        app.atoms(window, "_NET_WM_STATE", &["_NET_WM_STATE_SKIP_TASKBAR"]);
        window
    };
    let palette = skips("palette", 100, GREEN);
    app.configure(palette, &at(100, -50));
    app.show(palette);
    let high = Some([100., 0., 200., 100.]);
    desk.until("the palette is where a hand can reach it", |_| desk.capture(1).bounds(rgba(GREEN)) == high);
    app.configure(palette, &at(100, 300));
    let there = Some([100., 300., 200., 100.]);
    desk.until("the palette is there", |_| desk.capture(1).bounds(rgba(GREEN)) == there);
    let code = KEY_A as u8 + 8;
    assert_eq!(typed(&desk, &app), [(palette, code)], "it opens in use");
    assert_eq!(number(&desk, "palette"), None);
    app.configure(palette, &at(100, -50));
    desk.settle();
    assert_eq!(app.place(palette), (100, 0, 200, 100), "a hand can still reach it");
    app.configure(palette, &at(100, 300));
    desk.settle();
    click(&desk, 100., 100.);
    assert_eq!(typed(&desk, &app), [(window, code)]);
    click(&desk, 150., 350.);
    assert_eq!(typed(&desk, &app), [(palette, code)]);

    desk.control(&Command::Settings { toml: "windows.round-corners = false\n[keys]\nminimise = [\"Super+x\"]".into() });
    let minimise = || {
        for pressed in [true, false] {
            for code in [125, 45] {
                desk.control(&Command::Key { code, pressed });
            }
        }
        desk.advance(ms(1000));
    };
    minimise();
    assert_eq!((seen(&desk, GREEN), typed(&desk, &app)), (there, vec![(palette, code)]));
    app.ask(palette, "WM_CHANGE_STATE", [ICONIC, 0, 0, 0, 0]);
    desk.advance(ms(1000));
    assert_eq!((seen(&desk, GREEN), typed(&desk, &app)), (None, vec![(window, code)]), "its app may do that");
    minimise();
    assert_eq!(seen(&desk, BLUE), None);

    // A dialog of a window that is in the lists is one with it there.
    app.ask(window, "_NET_ACTIVE_WINDOW", [1, 0, 0, 0, 0]);
    let dialog = skips("dialog", 400, RED);
    app.numbers(dialog, AtomEnum::WM_TRANSIENT_FOR.into(), AtomEnum::WINDOW, &[window]);
    app.show(dialog);
    desk.until("the dialog is there", |_| desk.capture(1).bounds(rgba(RED)).is_some());
    assert!(number(&desk, "dialog").is_some());
}

#[test]
fn one_that_skips_the_taskbar_opens_like_any_other_and_waits_while_the_user_types() {
    let desk = Desk::start(&["800x600"]);
    let (app, mut other) = (x11_app(&desk), app(&desk));
    let _wayland = window_at(&desk, &mut other, "wayland", (550., 100.), (200, 200), RED);
    let palette = app.window("palette", (0, 0, 200, 100), GREEN);
    app.atoms(palette, "_NET_WM_STATE", &["_NET_WM_STATE_SKIP_PAGER"]);
    // So many in a row are typing.
    (0..3).for_each(|_| key(&desk, KEY_A));
    app.show(palette);
    let size = || desk.capture(1).bounds(rgba(GREEN)).map(|[.., width, height]| [width, height]);
    desk.until("it is there", |_| size().is_some());
    assert_ne!(size(), Some([200., 100.]), "it is on its way");
    assert_eq!(typed(&desk, &app), []);
    desk.advance(ms(3000));
    assert_eq!((size(), typed(&desk, &app)), (Some([200., 100.]), vec![(palette, KEY_A as u8 + 8)]));
    assert_eq!(number(&desk, "palette"), None);
}

#[test]
fn apps_hear_of_the_displays_and_of_what_is_free() {
    let desk = Desk::start(&["800x600", "640x480"]);
    let app = x11_app(&desk);
    app.sync();
    desk.frame();
    let root = |name: &str| app.property(app.root, name);
    assert_eq!(root("_NET_WORKAREA"), [0, 0, 1440, 600]);
    assert_eq!(root("_GTK_WORKAREAS_D0"), [0, 0, 800, 600, 800, 0, 640, 480]);
    assert_eq!((root("_NET_NUMBER_OF_DESKTOPS"), root("_NET_CURRENT_DESKTOP")), (vec![1], vec![0]));
}
