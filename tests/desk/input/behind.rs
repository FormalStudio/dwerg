//! A mouse over an app that does not read what it is told.

use wayland_client::Proxy as _;
use wayland_protocols::wp::{
    pointer_constraints::zv1::client::zwp_pointer_constraints_v1::{Lifetime, ZwpPointerConstraintsV1},
    relative_pointer::zv1::client::{
        zwp_relative_pointer_manager_v1::ZwpRelativePointerManagerV1, zwp_relative_pointer_v1::ZwpRelativePointerV1,
    },
};

use dwerg_comp::control::Touch;

use super::*;
use crate::windows::{BLUE, GREEN, app, client::App, window_at};

/// A gaming mouse says something this often in a second.
const RATE: u32 = 8000;

fn mouse(desk: &Desk, x: f64, times: u32) {
    often(desk, times, Command::PointerBy { x, y: 0. });
}

fn relative(app: &App) -> ZwpRelativePointerV1 {
    app.bind::<ZwpRelativePointerManagerV1>().get_relative_pointer(&app.pointer, &app.handle, ())
}

fn numbers(app: &App, of: &impl wayland_client::Proxy, name: &str) -> Vec<f64> {
    let events = app.told(of).into_iter().filter(|event| event.contains(name));
    let number =
        |event: &str| event.split(name).nth(1).unwrap().split([',', ' ', '}']).next().unwrap().parse().unwrap();
    events.map(number).collect()
}

#[test]
fn an_app_that_hangs_survives_five_minutes_of_a_fast_mouse_and_hears_the_sum() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "game", (100., 100.), (200, 200), GREEN);
    let relative = relative(&app);
    desk.control(&Command::Pointer { x: 150., y: 160. });
    let constraints: ZwpPointerConstraintsV1 = app.bind();
    let lock = constraints.lock_pointer(&window.surface, &app.pointer, None, Lifetime::Persistent, &app.handle, ());
    app.sync();
    assert!(app.last(&lock, "Locked").is_some());
    app.forget();
    let before = desk.memory();
    let seconds = 300;
    (0..seconds / 5).for_each(|_| mouse(&desk, 5., 5 * RATE));
    assert!(desk.memory() - before < 4., "{} MB more", desk.memory() - before);
    app.sync();
    desk.advance(ms(100));
    app.sync();
    let told = numbers(&app, &relative, " dx: ");
    assert!(told.len() < 3000, "{} events", told.len());
    assert_eq!(told.iter().sum::<f64>(), f64::from(seconds * RATE) * 5.);
    let raw: f64 = numbers(&app, &relative, "dx_unaccel: ").iter().sum();
    assert_eq!(raw, f64::from(seconds * RATE) * 10., "more than one event can say");
}

#[test]
fn the_pointer_goes_over_a_window_that_hangs_and_is_where_it_is_when_that_wakes_up() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (100., 100.), (200, 200), GREEN);
    let relative = relative(&app);
    desk.control(&Command::Pointer { x: 110., y: 160. });
    app.sync();
    app.forget();
    // There and back, for a while.
    for _ in 0..40 {
        mouse(&desk, 0.5, 300);
        mouse(&desk, -0.5, 300);
    }
    mouse(&desk, 0.5, 100);
    // A click comes after the way to where it was.
    desk.control(&Command::Button { code: LEFT, pressed: true });
    desk.control(&Command::Button { code: LEFT, pressed: false });
    mouse(&desk, 1., 20);
    app.sync();
    desk.advance(ms(100));
    app.sync();
    let events = app.told(&app.pointer);
    let press = events.iter().position(|event| event.starts_with("Button")).unwrap();
    let last = |events: &[&str]| events.iter().rfind(|event| event.starts_with("Motion")).unwrap().to_string();
    assert!(last(&events[..press]).contains("surface_x: 60.0, surface_y: 60.0"), "{}", last(&events[..press]));
    assert!(last(&events).contains("surface_x: 80.0, surface_y: 60.0"), "{}", last(&events));
    assert!(events.len() < 4000, "{} events", events.len());
    assert_eq!(numbers(&app, &relative, " dx: ").iter().sum::<f64>(), 70.);
}

#[test]
fn an_app_that_reads_gets_every_motion_and_one_that_hangs_takes_none_from_another() {
    let desk = Desk::start(&["640x480"]);
    let (mut hangs, mut reads) = (app(&desk), app(&desk));
    window_at(&desk, &mut hangs, "hangs", (0., 100.), (200, 200), GREEN);
    window_at(&desk, &mut reads, "reads", (300., 100.), (300, 200), BLUE);
    desk.control(&Command::Pointer { x: 10., y: 160. });
    mouse(&desk, 0.01, 5000);
    desk.control(&Command::Pointer { x: 310., y: 160. });
    reads.sync();
    reads.forget();
    // As slow as a game that shows ten frames a second.
    for i in 1..=10 {
        mouse(&desk, 0.02, RATE / 10);
        reads.sync();
        assert_eq!(numbers(&reads, &reads.pointer, "surface_x: ").len() as u32, i * RATE / 10);
    }
    assert!(!hangs.is_dead());
}

#[test]
fn what_is_held_with_a_button_goes_on_over_other_windows_while_its_app_hangs() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (100., 100.), (200, 200), GREEN);
    desk.control(&Command::Pointer { x: 110., y: 160. });
    desk.control(&Command::Button { code: LEFT, pressed: true });
    // Out of the window, and there for a while.
    desk.control(&Command::Pointer { x: 400., y: 160. });
    app.sync();
    app.forget();
    for _ in 0..40 {
        mouse(&desk, 0.5, 300);
        mouse(&desk, -0.5, 300);
    }
    mouse(&desk, 0.5, 100);
    app.sync();
    desk.advance(ms(100));
    app.sync();
    let told = numbers(&app, &app.pointer, "surface_x: ");
    assert!(told.len() < 4000, "{} motions", told.len());
    assert_eq!(told.last(), Some(&350.));
}

#[test]
fn an_app_that_hangs_hears_of_the_way_before_it_hears_that_the_pointer_is_locked() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (100., 100.), (200, 200), GREEN);
    desk.control(&Command::Pointer { x: 110., y: 160. });
    let region = app.compositor.create_region(&app.handle, ());
    region.add(50, 0, 150, 200);
    let constraints: ZwpPointerConstraintsV1 = app.bind();
    let all = Lifetime::Persistent;
    let lock = constraints.lock_pointer(&window.surface, &app.pointer, Some(&region), all, &app.handle, ());
    app.sync();
    app.forget();
    for _ in 0..40 {
        mouse(&desk, 0.125, 300);
        mouse(&desk, -0.125, 300);
    }
    mouse(&desk, 0.5, 100);
    app.sync();
    desk.advance(ms(100));
    app.sync();
    assert_eq!(numbers(&app, &app.pointer, "surface_x: ").last(), Some(&50.));
    let names = app.order(&[app.pointer.id(), lock.id()]);
    let locked = names.iter().position(|name| *name == "Locked").unwrap();
    assert!(!names[locked..].contains(&"Motion"), "{:?}", &names[locked..]);
}

/// As much as a touchpad or a screen says in five minutes.
const LONG: u32 = 40_000;

#[test]
fn an_app_that_hangs_survives_minutes_of_scrolling_and_hears_the_sum() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (100., 100.), (200, 200), GREEN);
    desk.control(&Command::Pointer { x: 110., y: 160. });
    app.sync();
    app.forget();
    let before = desk.memory();
    often(&desk, LONG, Command::Fingers { x: 0.5, y: 0.25 });
    assert!(desk.memory() - before < 4., "{} MB more", desk.memory() - before);
    desk.control(&Command::Fingers { x: 0., y: 0. });
    often(&desk, 10, Command::Wheel { x: 0, y: 120 });
    app.sync();
    desk.advance(ms(100));
    app.sync();
    let events = app.told(&app.pointer);
    let of = |axis: &str| {
        let events = events.iter().filter(|event| event.starts_with("Axis ") && event.contains(axis));
        let value =
            |event: &&str| event.split("value: ").nth(1).unwrap().trim_end_matches(" }").parse::<f64>().unwrap();
        events.map(value).collect::<Vec<_>>()
    };
    let (x, y) = (of("Horizontal"), of("Vertical"));
    assert!(x.len() < 3000, "{} events", x.len());
    assert_eq!(x.iter().sum::<f64>(), f64::from(LONG) * 0.5);
    assert_eq!(y.iter().sum::<f64>(), f64::from(LONG) * 0.25 + 100., "and ten clicks of the wheel");
    let last = |name: &str| events.iter().rposition(|event| event.starts_with(name)).unwrap();
    assert!(last("AxisStop") > events.iter().rposition(|event| event.contains("value: 0.25")).unwrap());
    let sources: Vec<_> = events.iter().filter(|event| event.contains("Wheel")).collect();
    assert!(!sources.is_empty(), "fingers and the wheel are not one thing");
}

/// An app that has read nothing for longer than what is sent on to one that is slow.
fn hangs(desk: &Desk, app: &mut App) {
    window_at(desk, app, "hangs", (100., 100.), (200, 200), GREEN);
    desk.control(&Command::Pointer { x: 110., y: 160. });
    app.sync();
    app.forget();
    (0..40).for_each(|_| [0.5, -0.5].into_iter().for_each(|x| mouse(desk, x, 300)));
}

/// It reads, and hears of what has waited.
fn wakes(desk: &Desk, app: &mut App) {
    app.sync();
    desk.advance(ms(100));
    app.sync();
}

#[test]
fn clicks_of_the_wheel_add_up_and_fingers_right_before_them_are_apart() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    hangs(&desk, &mut app);
    often(&desk, 100, Command::Fingers { x: 0.5, y: 0.25 });
    often(&desk, 10, Command::Wheel { x: 0, y: 120 });
    wakes(&desk, &mut app);
    assert_eq!(numbers(&app, &app.pointer, "discrete: "), [10.]);
    let of = |event: &&str| event.starts_with("Axis ") || event.starts_with("AxisSource");
    let told: Vec<_> = app.told(&app.pointer).into_iter().filter(of).collect();
    let part = |event: &str| event.split(": ").last().unwrap().trim_end_matches([' ', '}', ')']).to_owned();
    let parts: Vec<_> = told.iter().map(|event| part(event)).collect();
    assert_eq!(parts, ["Value(Finger", "50.0", "25.0", "Value(Wheel", "100.0"], "{told:?}");
}

#[test]
fn an_app_that_hangs_hears_that_the_fingers_are_lifted_without_a_wait() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    hangs(&desk, &mut app);
    often(&desk, 100, Command::Fingers { x: 0.5, y: 0.25 });
    desk.control(&Command::Fingers { x: 0., y: 0. });
    app.sync();
    assert!(app.last(&app.pointer, "AxisStop").is_some());
    assert_eq!(numbers(&app, &app.pointer, "value: "), [50., 25.], "and first how far they went");
}

/// The protocol ends at 2^23, and a client that is told more would be ended.
#[test]
fn what_has_waited_is_never_more_than_one_event_can_say() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    hangs(&desk, &mut app);
    often(&desk, 20, Command::Fingers { x: 1_000_000., y: 1_000_000. });
    wakes(&desk, &mut app);
    assert_eq!(numbers(&app, &app.pointer, "value: "), [4_000_000.; 2]);
}

#[test]
fn an_app_that_reads_again_has_only_its_own_told() {
    let desk = Desk::start(&["640x480"]);
    let [mut one, mut two] = [app(&desk), app(&desk)];
    window_at(&desk, &mut one, "one", (350., 100.), (200, 200), BLUE);
    let touch = |touch| Command::Touch(touch);
    desk.control(&touch(Touch::Down { finger: 0, x: 360., y: 160. }));
    one.sync();
    one.forget();
    often(&desk, 20_000, touch(Touch::Move { finger: 0, x: 365., y: 160. }));
    desk.control(&touch(Touch::Move { finger: 0, x: 370., y: 160. }));
    hangs(&desk, &mut two);
    mouse(&desk, 0.5, 100);
    two.sync();
    mouse(&desk, 1., 1);
    two.sync();
    assert_eq!(numbers(&two, &two.pointer, "surface_x: ").last(), Some(&61.));
    one.sync();
    assert_eq!(numbers(&one, &one.touch, " x: ").last(), Some(&15.));
    wakes(&desk, &mut one);
    assert_eq!(numbers(&one, &one.touch, " x: ").last(), Some(&20.));
}

#[test]
fn a_finger_that_was_not_meant_for_an_app_moves_no_more_in_it() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (100., 100.), (200, 200), GREEN);
    let touch = |touch| Command::Touch(touch);
    desk.control(&touch(Touch::Down { finger: 0, x: 110., y: 160. }));
    app.sync();
    app.forget();
    often(&desk, 20_000, touch(Touch::Move { finger: 0, x: 120., y: 160. }));
    desk.control(&touch(Touch::Cancel));
    wakes(&desk, &mut app);
    assert_eq!(app.order(&[app.touch.id()]).last(), Some(&"Cancel"));
}

#[test]
fn a_finger_on_an_app_that_hangs_is_where_it_is_when_that_wakes_up() {
    let desk = Desk::start(&["640x480"]);
    let (mut hangs, mut reads) = (app(&desk), app(&desk));
    window_at(&desk, &mut hangs, "hangs", (0., 100.), (200, 200), GREEN);
    window_at(&desk, &mut reads, "reads", (300., 100.), (300, 200), BLUE);
    let touch = |touch| Command::Touch(touch);
    desk.control(&touch(Touch::Down { finger: 0, x: 10., y: 160. }));
    desk.control(&touch(Touch::Down { finger: 1, x: 310., y: 160. }));
    [&mut hangs, &mut reads].into_iter().for_each(|app| {
        app.sync();
        app.forget();
    });
    for i in 1..=10 {
        let x = f64::from(i);
        often(&desk, LONG / 10, touch(Touch::Move { finger: 0, x: 10. + x, y: 160. }));
        often(&desk, 100, touch(Touch::Move { finger: 1, x: 310. + x, y: 160. }));
        reads.sync();
        assert_eq!(numbers(&reads, &reads.touch, " x: ").len(), i as usize * 100, "of another app");
    }
    desk.control(&touch(Touch::Up { finger: 0 }));
    hangs.sync();
    desk.advance(ms(100));
    hangs.sync();
    let places = numbers(&hangs, &hangs.touch, " x: ");
    assert!(places.len() < 3000, "{} motions", places.len());
    assert_eq!(places.last(), Some(&20.));
    let names = hangs.order(&[hangs.touch.id()]);
    assert_eq!(names[names.len() - 4..], ["Motion", "Frame", "Up", "Frame"]);
}
