//! What happens while nobody does anything, by the clock: the screensaver of an OLED, the displays that go off, the lock,
//! and who holds all that off.

mod saver;
mod saver_memory;

use std::time::{Duration, Instant};

use dwerg_comp::{
    ClockKind,
    control::{Command, Pen, Touch},
};
use dwerg_protocol::client::dwerg_desktop_v1::DwergDesktopV1;
use dwerg_test::{Desk, DeskOptions, Role, patience};
use wayland_protocols::{
    ext::idle_notify::v1::client::ext_idle_notifier_v1::ExtIdleNotifierV1,
    wp::idle_inhibit::zv1::client::zwp_idle_inhibit_manager_v1::ZwpIdleInhibitManagerV1,
};

use crate::{
    input::{
        pen::{tablets, told, tool},
        press,
    },
    windows::{LEFT, app, client::App, client::Window, ms, shell, window_at},
};

const RED: u32 = 0xffe0_1b24;
const OLED: &str = "[[display]]\nconnector = \"HEADLESS-1\"\noled = true\n[power]\nscreensaver-style = 'blank'\n";
/// The text of the default one moves with every frame, and a clock that stands still for each of them makes minutes of it.
/// `saver.rs` has the tests of the pictures.
const NO_PICTURE: &str = "power.screensaver-style = 'blank'";

fn settings(desk: &Desk, toml: &str) {
    desk.control(&Command::Settings { toml: toml.into() });
}

fn start(outputs: &[&str], toml: &str) -> Desk {
    let desk = Desk::start(outputs);
    desk.control(&Command::LockProgram(vec!["true".into()]));
    settings(&desk, toml);
    desk
}

fn wait(desk: &Desk, seconds: u64) {
    desk.advance(Duration::from_secs(seconds));
}

fn touch(desk: &Desk) {
    desk.control(&Command::Pointer { x: 10., y: 10. });
    desk.control(&Command::Pointer { x: 11., y: 10. });
}

/// Which displays are on.
fn on(desk: &Desk) -> Vec<bool> {
    desk.report().outputs.iter().map(|output| output.on).collect()
}

/// Whether anything of the window is seen.
fn red(desk: &Desk, output: u32) -> bool {
    desk.capture(output).bounds([0xe0, 0x1b, 0x24, 255]).is_some()
}

fn is_black(desk: &Desk, output: u32) -> bool {
    desk.capture(output).pixels.as_chunks::<4>().0.iter().all(|pixel| *pixel == [0, 0, 0, 255])
}

/// A window that fills the first display.
fn film(desk: &Desk, app: &mut App, name: &str) -> Window {
    let window = window_at(desk, app, name, (0., 0.), (640, 480), RED);
    window.toplevel.set_fullscreen(None);
    app.sync();
    app.ack(&window.xdg);
    app.paint(&window.surface, (640, 480), RED);
    window.surface.commit();
    app.sync();
    wait(desk, 1);
    window
}

#[test]
fn an_oled_has_the_screensaver_after_its_time_and_is_off_after_the_next() {
    let desk = start(&["640x480", "640x480"], &format!("{OLED}screen-off = 301"));
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (100., 100.), (100, 100), RED);
    touch(&desk);
    wait(&desk, 179);
    assert!(red(&desk, 1));
    wait(&desk, 3);
    assert!(is_black(&desk, 1), "the pointer as well");
    assert!(!is_black(&desk, 2), "it is no OLED");
    assert_eq!(on(&desk), [true, true]);
    assert!(!desk.report().locked.0);
    touch(&desk);
    wait(&desk, 1);
    assert!(red(&desk, 1), "it is gone with the first touch");
    wait(&desk, 297);
    assert_eq!(on(&desk), [true, true]);
    wait(&desk, 3);
    assert_eq!(on(&desk), [false, false], "off, and not only black");
    assert_eq!(desk.report().locked, (true, true));
    touch(&desk);
    wait(&desk, 1);
    assert_eq!(on(&desk), [true, true]);
    assert!(!red(&desk, 1), "the lock is there");
}

/// The real clock says how long the machine is on, which is longer than any wait.
#[test]
fn the_waits_begin_with_the_session() {
    let desk = Desk::with(DeskOptions { outputs: vec!["640x480".into()], clock: ClockKind::Real, shell: Vec::new() });
    desk.control(&Command::LockProgram(vec!["true".into()]));
    std::thread::sleep(ms(200));
    assert_eq!((on(&desk), desk.report().locked.0), (vec![true], false));
}

#[test]
fn a_display_is_darker_before_it_goes_off() {
    let desk = start(&["640x480"], "[power]\nscreen-off = 100");
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (100., 100.), (100, 100), RED);
    touch(&desk);
    wait(&desk, 79);
    assert!(red(&desk, 1));
    wait(&desk, 3);
    assert!(!red(&desk, 1) && !is_black(&desk, 1));
    touch(&desk);
    wait(&desk, 1);
    assert!(red(&desk, 1));
    settings(&desk, "[power]\nscreen-off = 100\ndim = false");
    touch(&desk);
    wait(&desk, 98);
    assert!(red(&desk, 1));
}

#[test]
fn the_settings_say_after_how_long_and_whether_it_locks() {
    let desk = start(
        &["640x480"],
        "[power]\nscreen-off = 10\nscreensaver-style = 'blank'\nscreensaver = 5\n[lock]\ndelay = 7",
    );
    touch(&desk);
    wait(&desk, 7);
    assert!(is_black(&desk, 1), "a number counts for every display");
    wait(&desk, 4);
    assert_eq!((on(&desk), desk.report().locked.0), (vec![false], false));
    touch(&desk);
    wait(&desk, 9);
    assert_eq!((on(&desk), desk.report().locked.0), (vec![true], false), "somebody came back in time");
    wait(&desk, 9);
    assert!(desk.report().locked.0);
    desk.control(&Command::Lock(false));
    settings(&desk, "[power]\nscreen-off = 10\n[lock]\non-screen-off = false");
    touch(&desk);
    wait(&desk, 100);
    assert_eq!((on(&desk), desk.report().locked.0), (vec![false], false));
    touch(&desk);
    settings(&desk, "[power]\nscreen-off = 0");
    wait(&desk, 800);
    assert_eq!((on(&desk), desk.report().locked.0), (vec![true], false), "never");
    wait(&desk, 101);
    assert!(desk.report().locked.0, "it is locked before the machine sleeps");
}

#[test]
fn a_display_that_comes_while_all_are_off_stays_off_until_somebody_is_there() {
    let desk = start(&["640x480"], NO_PICTURE);
    wait(&desk, 301);
    desk.control(&Command::Connect { output: "800x600".into() });
    wait(&desk, 1);
    assert_eq!(on(&desk), [false, false]);
    desk.control(&Command::Disconnect { output: 1 });
    wait(&desk, 1);
    assert_eq!(on(&desk), [false]);
    touch(&desk);
    wait(&desk, 1);
    assert_eq!(on(&desk), [true]);
    wait(&desk, 301);
    assert_eq!(on(&desk), [false], "and it all begins anew");
}

#[test]
fn a_session_without_a_display_is_locked_as_well() {
    for wait_before in [1, 11] {
        let desk = start(&["640x480"], "[power]\nscreen-off = 10\n[lock]\ndelay = 5");
        touch(&desk);
        wait(&desk, wait_before);
        desk.control(&Command::Disconnect { output: 1 });
        wait(&desk, 13 - wait_before);
        assert!(!desk.report().locked.0);
        wait(&desk, 4);
        assert!(desk.report().locked.0);
        desk.control(&Command::Connect { output: "800x600".into() });
        wait(&desk, 1);
        assert_eq!((on(&desk), desk.report().locked.0), (vec![false], true));
    }
}

#[test]
fn a_surface_holds_the_displays_while_it_is_seen_and_its_client_is_there() {
    let desk = start(&["640x480"], OLED);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (100., 100.), (100, 100), RED);
    let manager = app.bind::<ZwpIdleInhibitManagerV1>();
    let (one, two) = (
        manager.create_inhibitor(&window.surface, &app.handle, ()),
        manager.create_inhibitor(&window.surface, &app.handle, ()),
    );
    app.sync();
    wait(&desk, 2000);
    assert!(red(&desk, 1));
    assert!(!desk.report().locked.0, "the machine stays awake too");
    one.destroy();
    app.sync();
    wait(&desk, 2000);
    assert!(red(&desk, 1), "it has another one");
    two.destroy();
    app.sync();
    wait(&desk, 179);
    assert!(red(&desk, 1), "the time counts from its end");
    wait(&desk, 3);
    assert!(is_black(&desk, 1));

    touch(&desk);
    manager.create_inhibitor(&window.surface, &app.handle, ());
    window.toplevel.set_minimized();
    app.sync();
    wait(&desk, 301);
    assert_eq!(on(&desk), [false], "nobody sees it");

    let mut other = crate::windows::app(&desk);
    touch(&desk);
    desk.control(&Command::Lock(false));
    let window = window_at(&desk, &mut other, "other", (100., 100.), (100, 100), RED);
    other.bind::<ZwpIdleInhibitManagerV1>().create_inhibitor(&window.surface, &other.handle, ());
    other.sync();
    wait(&desk, 400);
    assert_eq!(on(&desk), [true]);
    drop((window, other));
    wait(&desk, 301);
    assert_eq!(on(&desk), [false], "it left with its client");
}

#[test]
fn a_film_that_fills_the_screen_holds_an_oled_and_a_paused_game_does_not() {
    for (name, held) in [("org.example.Player", true), ("steam_app_620", false)] {
        let desk = start(&["640x480"], OLED);
        let mut app = app(&desk);
        let window = film(&desk, &mut app, name);
        // By a second name, as games do.
        app.bind::<ZwpIdleInhibitManagerV1>().create_inhibitor(&window.surface, &app.handle, ());
        app.sync();
        touch(&desk);
        wait(&desk, 595);
        assert!(red(&desk, 1), "{name}");
        wait(&desk, 10);
        assert_eq!(red(&desk, 1), held, "{name}");
        assert_eq!(on(&desk), [true]);
        wait(&desk, 121);
        assert_eq!(on(&desk), [held], "{name}");
        if !held {
            touch(&desk);
            wait(&desk, 1);
            desk.control(&Command::Lock(false));
            wait(&desk, 594);
            assert!(red(&desk, 1), "it is played again");
        }
    }
}

#[test]
fn a_paused_game_holds_a_display_that_is_no_oled() {
    let desk = start(&["640x480"], "");
    let mut app = app(&desk);
    film(&desk, &mut app, "steam_app_620");
    wait(&desk, 5000);
    assert!(red(&desk, 1));
}

#[test]
fn nothing_holds_the_displays_of_a_locked_session() {
    let desk = start(&["640x480"], NO_PICTURE);
    let mut app = app(&desk);
    film(&desk, &mut app, "org.example.Player");
    desk.control(&Command::Lock(true));
    wait(&desk, 301);
    assert_eq!(on(&desk), [false]);
}

#[test]
fn an_inhibitor_of_loginds_holds_the_displays_until_it_goes_or_the_session_is_locked() {
    let desk = start(&["640x480"], NO_PICTURE);
    desk.control(&Command::HoldIdle(true));
    wait(&desk, 400);
    assert_eq!(on(&desk), [true]);
    desk.control(&Command::HoldIdle(false));
    wait(&desk, 301);
    assert_eq!(on(&desk), [false]);

    let desk = start(&["640x480"], NO_PICTURE);
    desk.control(&Command::HoldIdle(true));
    desk.control(&Command::Lock(true));
    wait(&desk, 301);
    assert_eq!(on(&desk), [false]);
}

#[test]
fn the_user_keeps_the_machine_awake_for_a_time_or_for_good() {
    let desk = start(&["640x480"], NO_PICTURE);
    let mut shell = shell(&desk);
    let desktop: DwergDesktopV1 = shell.shell.clone().unwrap().get_desktop(&shell.handle, ());
    shell.sync();
    assert_eq!(shell.last(&desktop, "Awake"), Some("Awake { seconds: 0 }"));
    desktop.keep_awake(1000);
    shell.sync();
    assert_eq!(shell.last(&desktop, "Awake"), Some("Awake { seconds: 1000 }"));
    wait(&desk, 999);
    assert_eq!(on(&desk), [true]);
    wait(&desk, 2);
    shell.sync();
    assert_eq!(shell.last(&desktop, "Awake"), Some("Awake { seconds: 0 }"));
    wait(&desk, 301);
    assert_eq!(on(&desk), [false]);
    desktop.keep_awake(u32::MAX);
    shell.sync();
    touch(&desk);
    desk.control(&Command::Lock(false));
    // The shell may crash, and what the user wanted stays.
    drop((desktop, shell));
    wait(&desk, 5000);
    assert_eq!(on(&desk), [true]);
    let mut next = crate::windows::shell(&desk);
    let desktop = next.shell.clone().unwrap().get_desktop(&next.handle, ());
    next.sync();
    assert_eq!(next.last(&desktop, "Awake"), Some("Awake { seconds: 4294967295 }"));
    desktop.keep_awake(0);
    next.sync();
    wait(&desk, 301);
    assert_eq!(on(&desk), [false]);
}

#[test]
fn a_program_hears_that_nobody_was_there_and_that_somebody_is() {
    let desk = start(&["640x480"], "power.screen-off = 0\npower.suspend-plugged = 0\npower.suspend-battery = 0");
    let mut app = app(&desk);
    let notifier = app.bind::<ExtIdleNotifierV1>();
    let (long, short) = (
        notifier.get_idle_notification(5000, &app.seat, &app.handle, ()),
        notifier.get_input_idle_notification(1000, &app.seat, &app.handle, ()),
    );
    touch(&desk);
    app.sync();
    desk.advance(ms(1100));
    app.sync();
    assert_eq!((app.told(&long).len(), app.told(&short)), (0, vec!["Idled"]));
    desk.advance(ms(4000));
    app.sync();
    assert_eq!((app.told(&long), app.told(&short)), (vec!["Idled"], vec!["Idled"]));
    touch(&desk);
    app.sync();
    assert_eq!((app.told(&long), app.told(&short)), (vec!["Idled", "Resumed"], vec!["Idled", "Resumed"]));
    app.forget();
    let window = window_at(&desk, &mut app, "app", (100., 100.), (100, 100), RED);
    app.bind::<ZwpIdleInhibitManagerV1>().create_inhibitor(&window.surface, &app.handle, ());
    app.sync();
    wait(&desk, 20);
    app.sync();
    assert_eq!((app.told(&long).len(), app.told(&short)), (0, vec!["Idled"]), "only the hands count for that one");
    window.toplevel.destroy();
    window.xdg.destroy();
    window.surface.destroy();
    app.sync();
    wait(&desk, 6);
    app.sync();
    assert_eq!(app.told(&long), ["Idled"]);
    long.destroy();
    short.destroy();
    touch(&desk);
    app.sync();
}

#[test]
fn a_program_that_asks_for_a_million_is_ended_or_not_heard() {
    let desk = start(&["640x480"], NO_PICTURE);
    let mut greedy = app(&desk);
    let notifier = greedy.bind::<ExtIdleNotifierV1>();
    for _ in 0..300 {
        notifier.get_idle_notification(0, &greedy.seat, &greedy.handle, ());
    }
    assert!(greedy.is_dead());
    let mut greedy = app(&desk);
    let window = window_at(&desk, &mut greedy, "app", (100., 100.), (100, 100), RED);
    let manager = greedy.bind::<ZwpIdleInhibitManagerV1>();
    for _ in 0..100_000 {
        manager.create_inhibitor(&window.surface, &greedy.handle, ());
        assert!(greedy.push());
    }
    greedy.sync();
    wait(&desk, 400);
    assert_eq!(on(&desk), [true]);
    drop((window, greedy));
    wait(&desk, 301);
    assert_eq!(on(&desk), [false]);
}

/// What an app hears of the keyboard: which keys, and which modifiers are held.
fn typed(app: &mut App) -> Vec<String> {
    app.sync();
    let of = |event: &str, name: &str| {
        let after = event.split(&format!("{name}: ")).nth(1).unwrap();
        after.split([',', ' ', '}']).next().unwrap().to_owned()
    };
    let events = app.told(&app.keyboard).into_iter().filter_map(|event| match event.split(' ').next().unwrap() {
        "Key" => Some(format!("{} {}", of(event, "key"), if event.contains("Pressed") { "down" } else { "up" })),
        "Modifiers" => Some(format!("held {}", of(event, "mods_depressed"))),
        _ => None,
    });
    let events = events.collect();
    app.forget();
    events
}

const ENTER: u32 = 28;
const CTRL: u32 = 29;
const SHIFT: u32 = 42;
const X: u32 = 45;
const SUPER: u32 = 125;

/// The ways in which a session that is not locked is not seen, each with the settings and the seconds that it takes.
const UNSEEN: [(&str, u64); 3] = [
    ("[power]\nscreensaver = 5\nscreensaver-style = 'blank'\nscreen-off = 0", 8),
    ("[power]\nscreen-off = 10\n[lock]\non-screen-off = false", 12),
    ("[power]\nscreen-off = 10\n[lock]\ndelay = 100", 12),
];

/// A desktop with an app under the pointer that has the keyboard, once nobody sees it any more.
fn unseen(toml: &str, seconds: u64) -> (Desk, App) {
    let desk = start(&["640x480"], toml);
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (100., 100.), (200, 200), RED);
    desk.control(&Command::Pointer { x: 150., y: 150. });
    app.sync();
    goes_dark(&desk, seconds);
    app.sync();
    app.forget();
    (desk, app)
}

fn goes_dark(desk: &Desk, seconds: u64) {
    wait(desk, seconds);
    assert!(on(desk) == [false] || is_black(desk, 1));
    assert!(!desk.report().locked.0);
}

fn is_lit(desk: &Desk) {
    wait(desk, 1);
    assert_eq!(on(desk), [true]);
    assert!(red(desk, 1));
}

#[test]
fn the_key_that_wakes_a_display_is_typed_nowhere() {
    for (toml, seconds) in UNSEEN {
        let (desk, mut app) = unseen(toml, seconds);
        press(&desk, &[ENTER]);
        assert_eq!(typed(&mut app), [""; 0], "{toml}");
        is_lit(&desk);
        press(&desk, &[ENTER]);
        assert_eq!(typed(&mut app), ["28 down", "28 up"], "{toml}");
        // One that is still down goes on being nobody's, and the next one is the app's.
        goes_dark(&desk, seconds);
        desk.control(&Command::Key { code: ENTER, pressed: true });
        press(&desk, &[X]);
        desk.control(&Command::Key { code: ENTER, pressed: false });
        assert_eq!(typed(&mut app), ["45 down", "45 up"], "{toml}");
    }
}

#[test]
fn a_modifier_that_wakes_a_display_counts_for_the_next_key_and_does_not_stay() {
    for (toml, seconds) in UNSEEN {
        let (desk, mut app) = unseen(toml, seconds);
        for (modifier, held) in [(SHIFT, 1), (CTRL, 4), (SUPER, 64)] {
            press(&desk, &[modifier, X]);
            let held = format!("held {held}");
            assert_eq!(typed(&mut app), [&*held, "45 down", "45 up", "held 0"], "{toml}");
            press(&desk, &[X]);
            assert_eq!(typed(&mut app), ["45 down", "45 up"], "{toml}");
            goes_dark(&desk, seconds);
        }
        // The rest of a shortcut has it done, and Super alone only wakes.
        desk.control(&Command::Reset);
        press(&desk, &[SUPER]);
        assert_eq!(desk.report().actions, [""; 0], "{toml}");
        is_lit(&desk);
        goes_dark(&desk, seconds);
        desk.control(&Command::Reset);
        press(&desk, &[SUPER, 31]);
        assert_eq!(desk.report().actions, ["quick-settings"], "{toml}");
    }
}

#[test]
fn a_shortcut_of_one_key_that_wakes_a_display_does_nothing_else() {
    let (toml, seconds) = UNSEEN[1];
    let (desk, _app) = unseen(toml, seconds);
    desk.control(&Command::Reset);
    press(&desk, &[113]);
    assert_eq!(desk.report().actions, [""; 0]);
    press(&desk, &[113]);
    assert_eq!(desk.report().actions, ["volume-mute"]);
}

#[test]
fn the_button_or_finger_that_wakes_a_display_presses_nothing() {
    for (toml, seconds) in UNSEEN {
        let (desk, mut app) = unseen(toml, seconds);
        let (pointer, touch) = (app.pointer.clone(), app.touch.clone());
        let button = |pressed| desk.control(&Command::Button { code: LEFT, pressed });
        button(true);
        button(false);
        assert_eq!(told(&mut app, &pointer), [""; 0], "{toml}");
        is_lit(&desk);
        button(true);
        button(false);
        let clicks = told(&mut app, &pointer);
        assert_eq!(clicks.iter().filter(|told| told.starts_with("Button")).count(), 2, "{toml}: {clicks:?}");

        goes_dark(&desk, seconds);
        app.sync();
        app.forget();
        let finger = |touch| desk.control(&Command::Touch(touch));
        finger(Touch::Down { finger: 0, x: 150., y: 150. });
        finger(Touch::Move { finger: 0, x: 160., y: 150. });
        assert_eq!(told(&mut app, &touch), [""; 0], "{toml}");
        // The second one is put down on what is seen.
        finger(Touch::Down { finger: 1, x: 170., y: 150. });
        finger(Touch::Up { finger: 0 });
        finger(Touch::Up { finger: 1 });
        let events = told(&mut app, &touch);
        let count = |name| events.iter().filter(|told| told.starts_with(name)).count();
        assert_eq!((count("Down"), count("Up")), (1, 1), "{toml}: {events:?}");
    }
}

#[test]
fn moving_the_pointer_wakes_and_the_click_after_it_counts() {
    for (toml, seconds) in UNSEEN {
        let (desk, mut app) = unseen(toml, seconds);
        let pointer = app.pointer.clone();
        desk.control(&Command::Pointer { x: 152., y: 150. });
        desk.control(&Command::Button { code: LEFT, pressed: true });
        desk.control(&Command::Button { code: LEFT, pressed: false });
        let events = told(&mut app, &pointer);
        assert_eq!(events.iter().filter(|told| told.starts_with("Button")).count(), 2, "{toml}: {events:?}");
        is_lit(&desk);
    }
}

#[test]
fn the_tip_of_a_pen_that_wakes_a_display_draws_nothing() {
    for (toml, seconds) in UNSEEN {
        let desk = start(&["640x480"], toml);
        let mut app = app(&desk);
        let seat = tablets(&mut app);
        window_at(&desk, &mut app, "app", (100., 100.), (200, 200), RED);
        let pen = |pen| desk.control(&Command::Pen(pen));
        pen(Pen::Near { x: 150., y: 150. });
        let tool = tool(&mut app, &seat);
        let presses = |app: &mut App| -> Vec<String> {
            told(app, &tool).into_iter().filter(|told| ["Down", "Up"].contains(&&**told)).collect()
        };
        goes_dark(&desk, seconds);
        presses(&mut app);
        pen(Pen::Tip { down: true });
        pen(Pen::Move { x: 160., y: 150., pressure: 0.5 });
        pen(Pen::Tip { down: false });
        assert_eq!(presses(&mut app), [""; 0], "{toml}");
        is_lit(&desk);
        pen(Pen::Tip { down: true });
        pen(Pen::Tip { down: false });
        assert_eq!(presses(&mut app), ["Down", "Up"], "{toml}");
    }
}

#[test]
fn a_display_that_is_only_dimmed_hears_everything() {
    let desk = start(&["640x480"], "[power]\nscreen-off = 100");
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (100., 100.), (200, 200), RED);
    touch(&desk);
    wait(&desk, 85);
    assert!(!red(&desk, 1) && !is_black(&desk, 1));
    app.sync();
    app.forget();
    press(&desk, &[ENTER]);
    assert_eq!(typed(&mut app), ["28 down", "28 up"]);
}

/// The OLED is on the left and black, and the other display is lit.
#[test]
fn a_press_on_a_lit_display_counts_while_another_one_is_black() {
    let toml = OLED.to_owned() + "screen-off = 0";
    for (at, counts) in [(100., false), (740., true)] {
        let desk = start(&["640x480", "640x480"], &toml);
        let mut app = app(&desk);
        let seat = tablets(&mut app);
        // The one that was opened last has the keyboard.
        let places = if counts { [100., 740.] } else { [740., 100.] };
        for x in places {
            // It opens on the display with the pointer.
            desk.control(&Command::Pointer { x, y: 50. });
            window_at(&desk, &mut app, "app", (x, 100.), (200, 200), RED);
        }
        let point = |x| drop(desk.control(&Command::Pointer { x, y: 150. }));
        let darkens = |app: &mut App| {
            wait(&desk, 182);
            assert!(is_black(&desk, 1) && !is_black(&desk, 2) && on(&desk) == [true, true]);
            app.sync();
            app.forget();
        };
        let comes = |heard: Vec<String>, names: [&str; 2]| {
            let presses = heard.iter().filter(|told| names.iter().any(|name| told.starts_with(name))).count();
            assert_eq!(presses, if counts { 2 } else { 0 }, "{names:?} at {at}: {heard:?}");
            wait(&desk, 1);
            assert!(!is_black(&desk, 1), "all of them wake");
        };
        point(at + 50.);
        darkens(&mut app);
        press(&desk, &[ENTER]);
        comes(typed(&mut app), ["28 down", "28 up"]);

        darkens(&mut app);
        desk.control(&Command::Button { code: LEFT, pressed: true });
        desk.control(&Command::Button { code: LEFT, pressed: false });
        let pointer = app.pointer.clone();
        comes(told(&mut app, &pointer), ["Button", "Button"]);

        darkens(&mut app);
        desk.control(&Command::Touch(Touch::Down { finger: 0, x: at + 50., y: 150. }));
        desk.control(&Command::Touch(Touch::Up { finger: 0 }));
        let touch = app.touch.clone();
        comes(told(&mut app, &touch), ["Down", "Up"]);

        desk.control(&Command::Pen(Pen::Near { x: at + 50., y: 150. }));
        let tool = tool(&mut app, &seat);
        darkens(&mut app);
        desk.control(&Command::Pen(Pen::Tip { down: true }));
        desk.control(&Command::Pen(Pen::Tip { down: false }));
        comes(told(&mut app, &tool), ["Down", "Up"]);
    }
}

/// The focused window is on the lit display, and the keyboard with a dialog on the black one.
#[test]
fn a_key_goes_by_the_display_of_the_dialog_that_has_the_keyboard() {
    for (output, counts) in [(0, false), (1, true)] {
        let desk = start(&["640x480", "640x480"], &(OLED.to_owned() + "screen-off = 0"));
        let mut app = app(&desk);
        let mut shell = shell(&desk);
        desk.control(&Command::Pointer { x: 740., y: 50. });
        window_at(&desk, &mut app, "app", (740., 100.), (200, 200), RED);
        desk.control(&Command::Pointer { x: 640. * output as f64 + 100., y: 50. });
        let dialog = shell.part(Role::Dialog, "password", None, (200, 100));
        shell.fill(&dialog, (200, 100), RED);
        dialog.role.open();
        dialog.surface.commit();
        shell.sync();
        wait(&desk, 182);
        assert!(is_black(&desk, 1) && !is_black(&desk, 2));
        shell.sync();
        assert!(shell.last(&shell.keyboard, "Enter").is_some(), "the dialog has the keyboard");
        shell.forget();
        typed(&mut app);
        press(&desk, &[ENTER]);
        let presses = typed(&mut shell).iter().filter(|told| told.starts_with("28 ")).count();
        assert_eq!(presses, if counts { 2 } else { 0 }, "on display {output}");
        assert!(typed(&mut app).is_empty());
    }
}

#[test]
fn extra_brightness_is_unavailable_on_virtual_displays_and_absent_before_version_four() {
    use dwerg_protocol::client::dwerg_shell_v1::DwergShellV1;

    let desk = start(&["640x480"], "");
    let mut shell = shell(&desk);
    let current = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    let old = shell.bind_as::<DwergShellV1>(3).get_desktop(&shell.handle, ());
    shell.sync();
    let unavailable = "ExtraBrightness { available: 0, enabled: 0 }";
    assert_eq!(shell.last(&current, "ExtraBrightness"), Some(unavailable));
    current.set_extra_brightness(1);
    shell.sync();
    assert_eq!(shell.told(&current).into_iter().filter(|event| *event == unavailable).count(), 2);
    assert_eq!(shell.last(&old, "ExtraBrightness"), None);
    assert_eq!(shell.last(&old, "Done"), Some("Done"));
}
