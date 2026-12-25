//! What the user does with windows.

mod acts;
mod answers;
mod effects;
mod games;
mod hands;
mod switch;

use std::{collections::BTreeSet, time::Duration};

use dwerg_comp::control::{Command, Touch};
use dwerg_test::{Client, Desk, Role};
use wayland_protocols::xdg::shell::client::xdg_toplevel::ResizeEdge;

use crate::windows::{
    BLUE, GREEN, LEFT, app,
    client::{App, Window},
    ms, shell, window_at,
};

const ESCAPE: u32 = 1;

fn pointer(desk: &Desk, x: f64, y: f64) {
    desk.control(&Command::Pointer { x, y });
}

fn button(desk: &Desk, pressed: bool) {
    desk.control(&Command::Button { code: LEFT, pressed });
}

/// Left, top, width and height of a window by its number.
fn place(desk: &Desk, number: u32) -> [f64; 4] {
    desk.report().places.iter().find(|(id, _)| *id == number).unwrap().1
}

/// Presses on a window, which then asks to be moved.
fn grab(desk: &Desk, app: &mut App, window: &Window, x: f64, y: f64) {
    pointer(desk, x, y);
    button(desk, true);
    app.sync();
    window.toplevel._move(&app.seat, app.serial(&app.pointer));
    app.sync();
}

/// The same for one of its borders.
fn pull(desk: &Desk, app: &mut App, window: &Window, (x, y): (f64, f64), edge: ResizeEdge) {
    pointer(desk, x, y);
    button(desk, true);
    app.sync();
    window.toplevel.resize(&app.seat, app.serial(&app.pointer), edge);
    app.sync();
}

/// The hand goes on with a border, which follows with the frame.
fn drag(desk: &Desk, x: f64, y: f64) {
    pointer(desk, x, y);
    desk.frame();
}

/// Carries a window somewhere and lets go.
fn carry(desk: &Desk, app: &mut App, window: &Window, from: (f64, f64), to: (f64, f64)) {
    grab(desk, app, window, from.0, from.1);
    pointer(desk, (from.0 + to.0) / 2., (from.1 + to.1) / 2.);
    pointer(desk, to.0, to.1);
    button(desk, false);
    app.sync();
}

/// Left, top, width and height of all pixels with so much blue.
fn seen(desk: &Desk, blue: u8) -> [u32; 4] {
    bounds(desk, |own| own == blue)
}

fn bounds(desk: &Desk, is: impl Fn(u8) -> bool) -> [u32; 4] {
    desk.frame();
    let picture = desk.capture(1);
    let pixels = picture.pixels.chunks(4).enumerate().filter(|(_, pixel)| is(pixel[2]));
    let (columns, rows): (BTreeSet<_>, BTreeSet<_>) =
        pixels.map(|(i, _)| (i as u32 % picture.width, i as u32 / picture.width)).unzip();
    let (left, top) = (columns.first().copied().unwrap_or(0), rows.first().copied().unwrap_or(0));
    [left, top, columns.last().map_or(0, |last| last + 1 - left), rows.last().map_or(0, |last| last + 1 - top)]
}

/// The size a window was asked for last.
fn asked(app: &App, window: &Window) -> (i32, i32) {
    let told = app.last(&window.toplevel, "Configure {").unwrap();
    let number = |name: &str| {
        let rest = told.split_once(name).unwrap().1;
        rest.split([',', ' ']).next().unwrap().parse().unwrap()
    };
    (number("width: "), number("height: "))
}

/// Draws a window in the size it was asked for.
fn answer(app: &mut App, window: &Window, color: u32) {
    app.ack(&window.xdg);
    app.paint(&window.surface, asked(app, window), color);
    window.surface.commit();
    app.sync();
}

#[test]
fn a_window_goes_with_the_hand_and_back_with_escape() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (100., 100.), (300, 200), BLUE);
    grab(&desk, &mut app, &window, 150., 120.);
    pointer(&desk, 250., 320.);
    assert_eq!(place(&desk, 1), [200., 300., 300., 200.]);
    // Not over the upper edge, where nobody could take it again.
    pointer(&desk, 250., 5.);
    assert_eq!(place(&desk, 1), [200., 0., 300., 200.]);
    // Nobody hears of the pointer meanwhile.
    app.sync();
    assert!(app.last(&app.pointer, "Leave").is_some());
    app.forget();
    pointer(&desk, 260., 330.);
    app.sync();
    assert!(app.told(&app.pointer).is_empty());
    desk.control(&Command::Key { code: ESCAPE, pressed: true });
    desk.control(&Command::Key { code: ESCAPE, pressed: false });
    assert_eq!(place(&desk, 1), [100., 100., 300., 200.]);
    pointer(&desk, 300., 330.);
    button(&desk, false);
    assert_eq!(place(&desk, 1), [100., 100., 300., 200.]);

    carry(&desk, &mut app, &window, (150., 120.), (450., 420.));
    assert_eq!(place(&desk, 1), [400., 400., 300., 200.]);
    // The app was told nothing of a size.
    assert!(
        app.told(&window.toplevel).iter().all(|told| !told.contains("width: 3")),
        "{:?}",
        app.told(&window.toplevel)
    );
}

#[test]
fn a_hand_on_one_app_carries_nothing_of_another() {
    let desk = Desk::start(&["1280x800"]);
    let (mut one, mut two) = (app(&desk), app(&desk));
    let left = window_at(&desk, &mut one, "one", (100., 100.), (300, 200), BLUE);
    let right = window_at(&desk, &mut two, "two", (600., 100.), (300, 200), GREEN);
    let finger = |x: f64, y: f64| desk.touch(Touch::Down { finger: 1, x, y });
    // The pointer holds the first, and a finger is on the second, which guesses what the pointer's press was.
    pointer(&desk, 150., 120.);
    button(&desk, true);
    finger(650., 120.);
    one.sync();
    two.sync();
    let pressed = one.serial(&one.pointer);
    right.toplevel._move(&two.seat, pressed);
    two.sync();
    pointer(&desk, 250., 220.);
    assert_eq!((place(&desk, 1)[0], place(&desk, 2)[0]), (100., 600.));
    desk.touch(Touch::Up { finger: 1 });
    button(&desk, false);
    // The other way about.
    finger(150., 120.);
    pointer(&desk, 650., 120.);
    button(&desk, true);
    one.sync();
    two.sync();
    let put_down = one.serial(&one.touch);
    right.toplevel._move(&two.seat, put_down);
    two.sync();
    desk.touch(Touch::Move { finger: 1, x: 250., y: 220. });
    assert_eq!((place(&desk, 1)[0], place(&desk, 2)[0]), (100., 600.));
    // Its own it carries.
    left.toplevel._move(&one.seat, put_down);
    one.sync();
    desk.touch(Touch::Move { finger: 1, x: 350., y: 320. });
    assert_eq!((place(&desk, 1)[0], place(&desk, 2)[0]), (300., 600.));
}

#[test]
fn a_window_goes_back_when_a_dialog_or_the_lock_comes() {
    for role in [Role::Dialog, Role::Lock] {
        let desk = Desk::start(&["1280x800"]);
        let mut app = app(&desk);
        let window = window_at(&desk, &mut app, "app", (100., 100.), (300, 200), BLUE);
        grab(&desk, &mut app, &window, 150., 120.);
        pointer(&desk, 250., 320.);
        assert_eq!(place(&desk, 1)[0], 200.);
        let lock = role == Role::Lock;
        let mut other = if lock { App::new(desk.connect_as(Client::Lock).connection.clone()) } else { shell(&desk) };
        let part = other.part(role, "", lock.then_some(0), (1280, 800));
        other.fill(&part, (1280, 800), GREEN);
        if !lock {
            part.role.open();
            part.surface.commit();
            other.sync();
        }
        assert_eq!(place(&desk, 1)[0], 100., "{role:?}");
    }
}

#[test]
fn a_press_from_before_a_dialog_takes_no_window() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (100., 100.), (300, 200), BLUE);
    desk.touch(Touch::Down { finger: 1, x: 150., y: 120. });
    app.sync();
    let press = app.serial(&app.touch);
    let mut shell = shell(&desk);
    let dialog = shell.part(Role::Dialog, "password", None, (200, 100));
    shell.fill(&dialog, (200, 100), GREEN);
    dialog.role.open();
    dialog.surface.commit();
    shell.sync();
    window.toplevel._move(&app.seat, press);
    app.sync();
    desk.touch(Touch::Move { finger: 1, x: 250., y: 320. });
    assert_eq!(place(&desk, 1)[0], 100.);
}

#[test]
fn the_edges_make_halves_and_the_whole_and_a_tile_comes_loose_after_48() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (400., 300.), (300, 200), BLUE);
    carry(&desk, &mut app, &window, (450., 320.), (20., 400.));
    assert_eq!((place(&desk, 1), asked(&app, &window)), ([0., 0., 640., 800.], (640, 800)));
    answer(&mut app, &window, BLUE);
    grab(&desk, &mut app, &window, 320., 10.);
    pointer(&desk, 367., 57.);
    assert_eq!(place(&desk, 1), [0., 0., 640., 800.]);
    // The hand is at half of its width, also when that is less.
    pointer(&desk, 368., 100.);
    assert_eq!(place(&desk, 1), [218., 90., 300., 200.]);
    pointer(&desk, 368., 0.);
    button(&desk, false);
    app.sync();
    assert_eq!((place(&desk, 1), asked(&app, &window)), ([0., 0., 1280., 800.], (1280, 800)));
    answer(&mut app, &window, BLUE);
    // Sideways a maximized window stays.
    grab(&desk, &mut app, &window, 640., 10.);
    pointer(&desk, 940., 57.);
    assert_eq!(place(&desk, 1), [0., 0., 1280., 800.]);
    pointer(&desk, 640., 60.);
    button(&desk, false);
    app.sync();
    assert_eq!((place(&desk, 1), asked(&app, &window)), ([490., 50., 300., 200.], (300, 200)));
}

/// The mark of where a green window goes, which is the only thing with more blue than what is behind the windows.
fn marked(desk: &Desk) -> [u32; 4] {
    bounds(desk, |blue| blue > 0x2c && blue != 0x7e)
}

#[test]
fn a_mark_grows_where_the_window_goes_and_goes_with_the_hand() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (400., 300.), (300, 200), GREEN);
    grab(&desk, &mut app, &window, 450., 320.);
    pointer(&desk, 40., 400.);
    desk.advance(ms(170));
    assert_eq!(marked(&desk), [0; 4], "not at once");
    desk.advance(ms(100));
    let [_, top, width, height] = marked(&desk);
    assert!((1..380).contains(&top) && (300..640).contains(&width) && (200..800).contains(&height), "{top} {width}");
    // The hand moves at the same edge.
    pointer(&desk, 30., 410.);
    desk.advance(ms(180));
    assert_eq!(marked(&desk), [0, 0, 640, 800]);
    let front = desk.capture(1);
    assert_eq!(front.at(100, 450)[..3], [0x2e, 0xc2, 0x7e], "the window is in front of it");
    // At another edge it goes over there.
    pointer(&desk, 1270., 400.);
    desk.advance(ms(450));
    assert_eq!(marked(&desk), [640, 0, 640, 800]);
    // Away from the edges it goes, and where it is.
    pointer(&desk, 640., 400.);
    desk.advance(ms(125));
    assert_eq!(marked(&desk), [640, 0, 640, 800]);
    desk.advance(ms(125));
    assert_eq!(marked(&desk), [0; 4]);
    pointer(&desk, 30., 400.);
    desk.advance(ms(450));
    desk.control(&Command::Key { code: ESCAPE, pressed: true });
    desk.advance(ms(250));
    assert_eq!((marked(&desk), place(&desk, 1)), ([0; 4], [400., 300., 300., 200.]));
}

#[test]
fn with_reduced_motion_a_mark_is_there_in_its_whole_size() {
    let desk = Desk::start(&["1280x800"]);
    desk.control(&Command::Settings { toml: "motion.reduced = true".into() });
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (400., 300.), (300, 200), GREEN);
    grab(&desk, &mut app, &window, 450., 320.);
    pointer(&desk, 40., 400.);
    desk.advance(ms(250));
    assert_eq!(marked(&desk), [0, 0, 640, 800]);
}

#[test]
fn the_upper_edge_makes_the_whole_and_after_a_while_the_upper_half() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (400., 300.), (300, 200), GREEN);
    grab(&desk, &mut app, &window, 450., 320.);
    pointer(&desk, 600., 0.);
    desk.advance(ms(570));
    assert_eq!(marked(&desk), [0, 0, 1280, 800]);
    desk.advance(ms(280));
    assert_eq!(marked(&desk), [0, 0, 1280, 400]);
    button(&desk, false);
    app.sync();
    assert_eq!((place(&desk, 1), asked(&app, &window)), ([0., 0., 1280., 400.], (1280, 400)));
    desk.advance(ms(250));
    assert_eq!(marked(&desk), [0; 4]);
}

#[test]
fn a_border_goes_with_the_hand_and_the_other_side_stays_whatever_size_the_app_takes() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (400., 300.), (300, 200), BLUE);
    pull(&desk, &mut app, &window, (402., 302.), ResizeEdge::TopLeft);
    drag(&desk, 302., 252.);
    app.sync();
    assert_eq!(asked(&app, &window), (400, 250));
    assert!(app.last(&window.toplevel, "Configure {").unwrap().contains("states"), "it hears that it is pulled");
    // One size and no other until it has answered.
    drag(&desk, 202., 202.);
    app.sync();
    assert_eq!(asked(&app, &window), (400, 250));
    // It takes whole steps of 60, as a terminal does.
    app.ack(&window.xdg);
    app.paint(&window.surface, (360, 240), BLUE);
    window.surface.commit();
    app.sync();
    assert_eq!(asked(&app, &window), (500, 300));
    assert_eq!(seen(&desk, 0xe4), [340, 260, 360, 240]);
    button(&desk, false);
    answer(&mut app, &window, BLUE);
    assert_eq!(place(&desk, 1), [200., 200., 500., 300.]);
}

/// Two windows of two apps, side by side.
fn pair(desk: &Desk) -> [(App, Window); 2] {
    let open = |name: &str, color, to: f64| {
        let mut app = app(desk);
        // Beside the first one, which was used last and stays in front.
        let window = window_at(desk, &mut app, name, (800., 300.), (300, 200), color);
        carry(desk, &mut app, &window, (850., 320.), (to, 400.));
        answer(&mut app, &window, color);
        (app, window)
    };
    [open("one", BLUE, 10.), open("two", GREEN, 1270.)]
}

#[test]
fn two_apps_at_a_border_are_always_seen_with_it_at_one_place() {
    let desk = Desk::start(&["1280x800"]);
    let [(mut one, left), (mut two, right)] = pair(&desk);
    assert_eq!((place(&desk, 1), place(&desk, 2)), ([0., 0., 640., 800.], [640., 0., 640., 800.]));
    /// Where the left one ends and where the right one begins.
    fn border(desk: &Desk) -> (u32, u32) {
        let ([left, _, width, _], [right, ..]) = (seen(desk, 0xe4), seen(desk, 0x7e));
        (left + width, right)
    }
    pull(&desk, &mut one, &left, (638., 400.), ResizeEdge::Right);
    drag(&desk, 738., 400.);
    one.sync();
    two.sync();
    assert_eq!((asked(&one, &left).0, asked(&two, &right).0), (740, 540));
    // The first answers, and waits for the other one.
    answer(&mut one, &left, BLUE);
    assert_eq!(border(&desk), (640, 640));
    answer(&mut two, &right, GREEN);
    assert_eq!(border(&desk), (740, 740));

    // The second takes its time, and after 100 ms nobody waits for it: it is stretched.
    drag(&desk, 838., 400.);
    one.sync();
    two.sync();
    answer(&mut one, &left, BLUE);
    desk.advance(ms(50));
    assert_eq!(border(&desk), (740, 740));
    desk.advance(ms(50));
    assert_eq!(border(&desk), (840, 840));
    drag(&desk, 938., 400.);
    one.sync();
    answer(&mut one, &left, BLUE);
    assert_eq!(border(&desk), (940, 940));
    two.sync();
    assert_eq!(asked(&two, &right).0, 440, "one size at a time");
    answer(&mut two, &right, GREEN);
    assert_eq!((asked(&two, &right).0, border(&desk)), (340, (940, 940)));
    button(&desk, false);
    answer(&mut two, &right, GREEN);
    assert_eq!(border(&desk), (940, 940));
    let states = |app: &App, window: &Window| app.last(&window.toplevel, "Configure {").unwrap().to_owned();
    one.sync();
    two.sync();
    let (one, two) = (states(&one, &left), states(&two, &right));
    assert!(!one.contains("3, 0, 0, 0") && !two.contains("3, 0, 0, 0"), "they hear that it is over: {one} {two}");
    assert_eq!((place(&desk, 1), place(&desk, 2)), ([0., 0., 940., 800.], [940., 0., 340., 800.]));
}

#[test]
fn an_app_that_is_gone_or_never_answers_holds_nobody_up() {
    let desk = Desk::start(&["1280x800"]);
    let [(mut one, left), (two, right)] = pair(&desk);
    pull(&desk, &mut one, &left, (638., 400.), ResizeEdge::Right);
    drag(&desk, 738., 400.);
    one.sync();
    answer(&mut one, &left, BLUE);
    drop((two, right));
    // It is alone now, with room beside it.
    desk.advance(Duration::from_millis(20));
    drag(&desk, 838., 400.);
    one.sync();
    assert_eq!(asked(&one, &left).0, 840);
    // And when it goes itself, the hand is empty.
    drop((one, left));
    desk.advance(Duration::from_millis(20));
    drag(&desk, 900., 400.);
    button(&desk, false);
    assert!(desk.report().places.is_empty());
}

/// How often an app hears that it may draw, and that its picture was seen, while a window draws all the time.
fn paced(desk: &Desk, app: &mut App, window: &Window) -> u32 {
    let mut frames = 0;
    let mut callback = window.surface.frame(&app.handle, ());
    window.surface.commit();
    for _ in 0..100 {
        desk.advance(ms(10));
        app.sync();
        if !app.told(&callback).is_empty() {
            frames += 1;
            callback = window.surface.frame(&app.handle, ());
            app.paint(&window.surface, (300, 200), BLUE);
            window.surface.commit();
        }
    }
    frames
}

#[test]
fn a_window_across_two_displays_is_seen_and_used_on_both() {
    let desk = Desk::start(&["1280x800@60", "1280x800@144"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (400., 300.), (300, 200), BLUE);
    let alone = paced(&desk, &mut app, &window);
    let on = |app: &App, what: &str| app.told(&window.surface).iter().filter(|told| told.starts_with(what)).count();
    let part = |desk: &Desk, output: u32| {
        desk.frame();
        desk.capture(output).bounds([0x35, 0x84, 0xe4, 0xff])
    };
    grab(&desk, &mut app, &window, 450., 320.);
    pointer(&desk, 1230., 420.);
    app.sync();
    assert_eq!((part(&desk, 1), part(&desk, 2)), (Some([1180., 400., 100., 200.]), Some([0., 400., 200., 200.])));
    assert_eq!(on(&app, "Enter"), 1, "not while the hand has it");
    button(&desk, false);
    app.sync();
    assert_eq!((on(&app, "Enter"), on(&app, "Leave")), (2, 0));
    // The pointer finds it there, and one display gives it its pace.
    app.forget();
    pointer(&desk, 1300., 450.);
    app.sync();
    assert!(app.last(&app.pointer, "Motion").unwrap().contains("surface_x: 120"), "{:?}", app.told(&app.pointer));
    let frames = paced(&desk, &mut app, &window);
    assert!(frames > 30 && frames.abs_diff(alone) <= 2, "{frames}, and {alone} on one");
    // Under a window of the other display that is used after it, and over it again.
    let above = window_at(&desk, &mut app, "above", (1300., 380.), (100, 300), GREEN);
    desk.frame();
    assert_eq!(desk.capture(2).at(50, 450)[..3], [0x2e, 0xc2, 0x7e]);
    app.forget();
    pointer(&desk, 1200., 450.);
    button(&desk, true);
    button(&desk, false);
    desk.frame();
    assert_eq!(desk.capture(2).at(50, 450)[..3], [0x35, 0x84, 0xe4]);
    drop(above);
    // In the overview it is with the windows of its own.
    desk.control(&Command::Overview { view: 1 });
    desk.advance(ms(1000));
    assert_eq!(part(&desk, 2), None);
    desk.control(&Command::Overview { view: 0 });
    desk.advance(ms(1000));
    assert!(part(&desk, 2).is_some());
    // Fullscreen it is on its own.
    window.toplevel.set_fullscreen(None);
    app.sync();
    answer(&mut app, &window, BLUE);
    assert_eq!((part(&desk, 2), on(&app, "Leave")), (None, 1));
}

#[test]
fn a_window_that_grows_over_the_edge_by_itself_hears_of_its_own_display_only() {
    let desk = Desk::start(&["1280x800", "1280x800"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (900., 300.), (300, 200), BLUE);
    app.paint(&window.surface, (600, 200), BLUE);
    window.surface.commit();
    app.sync();
    desk.frame();
    assert_eq!(desk.capture(2).bounds([0x35, 0x84, 0xe4, 0xff]), Some([0., 300., 220., 200.]));
    app.sync();
    assert_eq!(app.told(&window.surface).iter().filter(|told| told.starts_with("Enter")).count(), 1);
}
