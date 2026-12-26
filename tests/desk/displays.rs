//! Displays that come and go while somebody works.

mod by_key;
mod comes;
mod gpus;
mod hands;
mod lid;
mod managed;
mod mirror;
mod random;
mod said;
mod shown;
mod tried;
mod turned;

use std::time::Duration;

use dwerg_comp::control::{Command, Swipe};
use dwerg_test::Desk;
use wayland_client::Proxy as _;
use wayland_protocols::wp::pointer_constraints::zv1::client::zwp_pointer_constraints_v1::{
    Lifetime, ZwpPointerConstraintsV1,
};

use crate::windows::{
    app,
    client::{App, Window},
    plain, shell, window_at,
};

const BLUE: u32 = 0xff35_84e4;
const RED: u32 = 0xffe0_1b24;
const SUPER: u32 = 125;
const ALT: u32 = 56;
const F4: u32 = 62;
const A: u32 = 30;
const LEFT: u32 = 272;

fn ms(milliseconds: u64) -> Duration {
    Duration::from_millis(milliseconds)
}

/// Two displays on two GPUs, and an app with a window on the second one, which has the focus. The pointer is on the first.
fn two() -> (Desk, App, Window) {
    let desk = Desk::start(&["1280x800", "1280x800+gpu=1"]);
    plain(&desk);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (100., 300.), (300, 200), BLUE);
    // By hand, so that it belongs to that display.
    desk.control(&Command::Pointer { x: 200., y: 400. });
    desk.control(&Command::Button { code: LEFT, pressed: true });
    app.sync();
    window.toplevel._move(&app.seat, app.serial(&app.pointer));
    app.sync();
    desk.control(&Command::Pointer { x: 900., y: 400. });
    desk.control(&Command::Pointer { x: 1700., y: 400. });
    desk.control(&Command::Button { code: LEFT, pressed: false });
    desk.control(&Command::Pointer { x: 100., y: 100. });
    desk.advance(ms(100));
    app.sync();
    app.forget();
    (desk, app, window)
}

/// Where the first window is on the desktop.
fn place(desk: &Desk) -> [f64; 4] {
    desk.report().places.iter().min_by_key(|(id, _)| *id).unwrap().1
}

/// The number of the display that the first window is on.
fn on(desk: &Desk) -> u32 {
    if place(desk)[0] < 1280. { 1 } else { 2 }
}

fn key(desk: &Desk, code: u32) {
    desk.control(&Command::Key { code, pressed: true });
    desk.control(&Command::Key { code, pressed: false });
}

/// Drops the link of the second display, and does something else a moment later.
fn lose_and(desk: &Desk, then: &Command) {
    desk.control(&Command::Lose { output: 2 });
    desk.advance(ms(100));
    desk.control(then);
}

/// What the app heard of its window's place.
fn heard(app: &mut App, window: &Window) -> Vec<String> {
    app.sync();
    let events = app.order(&[window.surface.id(), window.xdg.id(), window.toplevel.id()]);
    events.into_iter().map(str::to_owned).collect()
}

#[test]
fn a_link_that_drops_for_a_moment_moves_nothing() {
    for wait in [200, 1400] {
        let (desk, mut app, window) = two();
        desk.control(&Command::Lose { output: 2 });
        desk.advance(ms(wait));
        assert_eq!(on(&desk), 2);
        desk.control(&Command::Return { output: 2 });
        desk.advance(ms(3000));
        assert_eq!(on(&desk), 2);
        assert_eq!(heard(&mut app, &window), [""; 0], "after {wait} ms");
        assert_eq!(desk.capture(2).bounds([0x35, 0x84, 0xe4, 0xff]).unwrap()[2], 300.);
    }
}

#[test]
fn what_is_lost_for_longer_is_on_the_other_display_and_goes_back() {
    let (desk, mut app, _window) = two();
    let was = place(&desk);
    desk.control(&Command::Lose { output: 2 });
    desk.advance(ms(1499));
    assert_eq!(on(&desk), 2);
    desk.advance(ms(2));
    assert_eq!(on(&desk), 1);
    desk.control(&Command::Return { output: 2 });
    app.sync();
    assert_eq!((on(&desk), place(&desk)), (2, was));
}

#[test]
fn a_display_that_goes_just_after_the_lock_was_opened_is_waited_for_as_any_other() {
    let (desk, _app, _window) = two();
    desk.control(&Command::Lock(true));
    desk.advance(ms(500));
    desk.control(&Command::Lock(false));
    desk.advance(ms(200));
    desk.control(&Command::Lose { output: 2 });
    desk.advance(ms(1499));
    assert_eq!(on(&desk), 2);
    desk.advance(ms(2));
    assert_eq!(on(&desk), 1);
}

#[test]
fn an_app_on_a_display_that_is_held_goes_on_at_its_rate() {
    let (desk, mut app, window) = two();
    desk.control(&Command::Lose { output: 2 });
    app.sync();
    let mut frames = 0;
    let mut callback = window.surface.frame(&app.handle, ());
    window.surface.commit();
    for _ in 0..250 {
        app.sync();
        desk.advance(ms(4));
        app.sync();
        if !app.told(&callback).is_empty() {
            frames += 1;
            callback = window.surface.frame(&app.handle, ());
            window.surface.commit();
        }
    }
    assert!((58..=60).contains(&frames), "{frames} in a second");
}

#[test]
fn the_wait_ends_with_what_somebody_does_there() {
    type Act = fn(&Desk, &mut App);
    let acts: [(&str, Act); 5] = [
        ("a key", |desk, _| key(desk, A)),
        ("a window that opens", |_, app| drop(app.window((100, 100), BLUE))),
        ("the overview", |desk, _| key(desk, SUPER)),
        ("the pointer", |desk, _| drop(desk.control(&Command::PointerBy { x: 10., y: 0. }))),
        ("a click", |desk, _| drop(desk.control(&Command::Button { code: LEFT, pressed: true }))),
    ];
    for (name, act) in acts {
        let (desk, mut app, _window) = two();
        if ["a window that opens", "the pointer", "a click"].contains(&name) {
            desk.control(&Command::Pointer { x: 1900., y: 350. });
        }
        desk.control(&Command::Lose { output: 2 });
        desk.advance(ms(100));
        assert_eq!(on(&desk), 2, "{name}");
        act(&desk, &mut app);
        app.sync();
        assert_eq!(on(&desk), 1, "{name}");
    }
}

#[test]
fn a_game_that_has_the_pointer_goes_on_without_its_display() {
    let (desk, mut app, window) = two();
    desk.control(&Command::Pointer { x: 1700., y: 400. });
    let constraints: ZwpPointerConstraintsV1 = app.bind();
    let lock = constraints.lock_pointer(&window.surface, &app.pointer, None, Lifetime::Persistent, &app.handle, ());
    app.sync();
    assert!(app.last(&lock, "Locked").is_some());
    desk.control(&Command::Lose { output: 2 });
    desk.advance(ms(100));
    key(&desk, A);
    desk.control(&Command::PointerBy { x: 10., y: 0. });
    assert_eq!(on(&desk), 2, "nothing of it moves for a link that only drops");
    app.sync();
    assert!(app.told(&app.keyboard).iter().any(|event| event.contains(&format!("key: {A}"))));
    desk.control(&Command::Return { output: 2 });
    desk.advance(ms(3000));
    app.sync();
    assert_eq!((on(&desk), app.last(&lock, "Unlocked")), (2, None));
}

#[test]
fn a_workspace_that_is_chosen_on_a_held_display_is_shown_at_once() {
    let (desk, _app, _window) = two();
    let mut shell = shell(&desk);
    let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    shell.sync();
    let of = |output: u32| {
        let is_there =
            |event: &&str| event.starts_with("Workspace {") && event.contains(&format!(" output: {output},"));
        let event = shell.told(&model).into_iter().find(is_there).unwrap().to_owned();
        event.split(['{', ',', ':']).nth(2).unwrap().trim().parse::<u32>().unwrap()
    };
    let [first, second] = [of(1), of(2)];
    desk.control(&Command::Lose { output: 2 });
    desk.advance(ms(100));
    model.activate_workspace(first);
    shell.sync();
    assert_eq!(on(&desk), 2, "that one can be seen");
    model.activate_workspace(second);
    shell.sync();
    assert_eq!(on(&desk), 1);
}

#[test]
fn a_window_that_was_dragged_to_a_third_display_stays_there() {
    let desk = Desk::start(&["1280x800"; 3]);
    let mut app = app(&desk);
    desk.control(&Command::Pointer { x: 1300., y: 100. });
    let window = window_at(&desk, &mut app, "app", (1400., 300.), (300, 200), BLUE);
    desk.advance(ms(100));
    desk.control(&Command::Lose { output: 2 });
    desk.advance(ms(1600));
    let came = place(&desk);
    desk.control(&Command::Pointer { x: came[0] + 50., y: came[1] + 50. });
    desk.control(&Command::Button { code: LEFT, pressed: true });
    app.sync();
    window.toplevel._move(&app.seat, app.serial(&app.pointer));
    app.sync();
    desk.control(&Command::Pointer { x: 1700., y: 400. });
    desk.control(&Command::Pointer { x: 1900., y: 400. });
    desk.control(&Command::Button { code: LEFT, pressed: false });
    desk.advance(ms(500));
    let put = place(&desk);
    assert!(came[0] < 1280. && put[0] > 1280.);
    desk.control(&Command::Return { output: 2 });
    desk.advance(ms(500));
    assert_eq!(place(&desk), [put[0] + 1280., put[1], put[2], put[3]], "it belongs to that one now");
}

#[test]
fn a_frame_that_was_planned_is_not_begun_for_a_display_that_is_gone() {
    let (desk, mut app, window) = two();
    desk.control(&Command::Reset);
    app.paint(&window.surface, (300, 200), RED);
    window.surface.commit();
    app.sync();
    desk.control(&Command::Lose { output: 2 });
    desk.advance(ms(100));
    let frames = || desk.report().frames.iter().filter(|frame| frame.output == 2).count();
    assert_eq!(frames(), 0);
    desk.control(&Command::Return { output: 2 });
    desk.advance(ms(34));
    assert!(frames() > 0, "nothing has failed that it would have to wait for");
    assert!(desk.capture(2).bounds([0xe0, 0x1b, 0x24, 0xff]).is_some());
}

#[test]
fn a_frame_that_was_planned_for_a_display_that_was_away_for_a_moment_is_drawn_once() {
    let (desk, mut app, window) = two();
    desk.control(&Command::Reset);
    app.paint(&window.surface, (300, 200), RED);
    window.surface.commit();
    app.sync();
    desk.control(&Command::Lose { output: 2 });
    desk.control(&Command::Return { output: 2 });
    desk.advance(ms(100));
    let report = desk.report();
    let shown: Vec<_> = report.frames.iter().filter(|frame| frame.output == 2).map(|frame| frame.shown_at).collect();
    assert!(!shown.is_empty() && shown.windows(2).all(|two| two[0] < two[1]), "{shown:?}");
}

#[test]
fn a_shortcut_for_a_window_that_cannot_be_seen_only_shows_it() {
    let (desk, mut app, window) = two();
    let closes = |app: &mut App| {
        app.sync();
        app.last(&window.toplevel, "Close").is_some()
    };
    let close = |desk: &Desk| {
        desk.control(&Command::Key { code: ALT, pressed: true });
        key(desk, F4);
        desk.control(&Command::Key { code: ALT, pressed: false });
    };
    desk.control(&Command::Lose { output: 2 });
    close(&desk);
    assert_eq!(on(&desk), 1);
    assert!(!closes(&mut app));
    close(&desk);
    assert!(closes(&mut app), "the next press is for it");
}

#[test]
fn a_gesture_after_a_letter_is_for_a_window_that_can_be_seen() {
    let (desk, mut app, window) = two();
    desk.control(&Command::Settings { toml: "gestures.three-vertical = \"close\"".into() });
    desk.control(&Command::Lose { output: 2 });
    key(&desk, A);
    assert_eq!(on(&desk), 1);
    desk.swipe(Swipe::Begin { fingers: 3 });
    for _ in 0..10 {
        desk.swipe(Swipe::Move { x: 0., y: -40. });
        desk.advance(ms(10));
    }
    desk.swipe(Swipe::End { cancelled: false });
    app.sync();
    assert!(app.last(&window.toplevel, "Close").is_some());
}

#[test]
fn what_is_typed_goes_to_the_window_it_was_meant_for() {
    let (desk, mut app, _window) = two();
    desk.control(&Command::Lose { output: 2 });
    key(&desk, A);
    app.sync();
    let told = app.told(&app.keyboard);
    assert_eq!(told.iter().filter(|event| event.contains(&format!("key: {A}"))).count(), 2, "{told:?}");
}

#[test]
fn the_pointer_goes_to_the_same_part_of_the_display_that_takes_over() {
    let desk = Desk::start(&["800x600", "1600x1200"]);
    desk.control(&Command::Pointer { x: 1200., y: 900. });
    desk.control(&Command::Lose { output: 2 });
    desk.advance(ms(1499));
    assert_eq!(desk.report().pointer, (1200., 900.));
    desk.advance(ms(2));
    assert_eq!(desk.report().pointer, (200., 450.));
    desk.control(&Command::Return { output: 2 });
    assert_eq!(desk.report().pointer, (200., 450.), "it never jumps for one that comes");
}

#[test]
fn a_film_on_a_display_that_goes_is_fullscreen_on_the_other_and_told_one_size() {
    let desk = Desk::start(&["800x600", "1280x800"]);
    let mut app = app(&desk);
    desk.control(&Command::Pointer { x: 1500., y: 400. });
    let window = app.window((300, 200), BLUE);
    window.toplevel.set_fullscreen(None);
    app.sync();
    app.ack(&window.xdg);
    app.paint(&window.surface, (1280, 800), BLUE);
    window.surface.commit();
    desk.advance(ms(500));
    assert_eq!(place(&desk), [800., 0., 1280., 800.]);
    app.sync();
    app.forget();
    desk.control(&Command::Lose { output: 2 });
    desk.advance(ms(3000));
    assert_eq!(place(&desk), [0., 0., 800., 600.]);
    app.sync();
    let sizes = app.told(&window.toplevel);
    let sizes: Vec<_> = sizes.iter().filter(|event| event.contains("Configure {")).collect();
    assert!(sizes.len() == 1 && sizes[0].contains("width: 800, height: 600"), "{sizes:?}");
}
