//! Keyboards, mice and fingers while another session has the seat.

use std::time::Duration;

use dwerg_comp::control::Command;
use dwerg_test::{Client, Role, ScriptedClient, Window};
use wayland_client::{
    Connection, Dispatch, EventQueue, QueueHandle, WEnum, delegate_noop,
    protocol::{wl_keyboard, wl_pointer, wl_registry::WlRegistry, wl_touch},
};
use wayland_protocols::wp::{
    keyboard_shortcuts_inhibit::zv1::client::{
        zwp_keyboard_shortcuts_inhibit_manager_v1::ZwpKeyboardShortcutsInhibitManagerV1,
        zwp_keyboard_shortcuts_inhibitor_v1::{self, ZwpKeyboardShortcutsInhibitorV1},
    },
    pointer_constraints::zv1::client::{
        zwp_locked_pointer_v1::ZwpLockedPointerV1,
        zwp_pointer_constraints_v1::{Lifetime, ZwpPointerConstraintsV1},
    },
    relative_pointer::zv1::client::{
        zwp_relative_pointer_manager_v1::ZwpRelativePointerManagerV1,
        zwp_relative_pointer_v1::{self, ZwpRelativePointerV1},
    },
};

use crate::{
    seat::{OTHER, OURS, Painter, Seat, moves, run, switch, terminal, until},
    uinput::{Device, KEY, REL, STEP},
    vkms::Card,
};

const A: u16 = 30;
const B: u16 = 48;
pub const CTRL: u16 = 29;
pub const ALT: u16 = 56;
const SUPER: u16 = 125;
pub const F6: u16 = 64;
const F7: u16 = 65;
const RIGHT: u16 = 106;
const ESC: u16 = 1;
const TAB: u16 = 15;
const T: u16 = 20;
const LEFT: u16 = 0x110;

/// A device that udev knows of.
pub fn plugged(device: Device) -> Device {
    run("udevadm", &["settle"]);
    device
}

pub fn press(device: &mut Device, code: u16, down: bool) {
    device.begin();
    device.say(&[(KEY, code, down.into())], STEP);
}

fn tap(device: &mut Device, code: u16) {
    press(device, code, true);
    press(device, code, false);
}

/// The compositor on one display, and an app whose window fills it.
fn start(card: &Card) -> (Seat, ScriptedClient, Window) {
    let seat = Seat::start(card, "");
    seat.lit(1);
    let mut app = seat.connect_as(Client::Sandboxed);
    let window = app.window("app", (320, 200), 0xff00_8000);
    window.toplevel.set_fullscreen(None);
    app.acknowledge(&window);
    app.commit(&window.surface, (1024, 768), 0xff00_8000);
    // Only a window that fills the display is there.
    seat.act(&Command::Pointer { x: 1000., y: 750. });
    // The pointer can be on it before it has grown to that.
    let place = |event: &wl_pointer::Event| match event {
        wl_pointer::Event::Enter { surface_x, .. } | wl_pointer::Event::Motion { surface_x, .. } => Some(*surface_x),
        _ => None,
    };
    let is_there = |app: &ScriptedClient| app.heard.pointer.iter().rev().find_map(place) == Some(1000.);
    hears(&mut app, "the window fills the display", |app| is_there(app).then_some(()));
    (seat, app, window)
}

fn hears<T>(app: &mut ScriptedClient, what: &str, mut so: impl FnMut(&ScriptedClient) -> Option<T>) -> T {
    until(what, || {
        app.sync();
        so(app)
    })
}

/// The keys as the app was told of them.
fn keys(app: &ScriptedClient) -> Vec<(u32, bool)> {
    let key = |event: &wl_keyboard::Event| match event {
        wl_keyboard::Event::Key { key, state, .. } => {
            Some((*key, *state == WEnum::Value(wl_keyboard::KeyState::Pressed)))
        }
        _ => None,
    };
    app.heard.keyboard.iter().filter_map(key).collect()
}

/// Which modifiers are down, by the last the app was told.
fn modifiers(app: &ScriptedClient) -> Option<u32> {
    let down = |event: &wl_keyboard::Event| match event {
        wl_keyboard::Event::Modifiers { mods_depressed, .. } => Some(*mods_depressed),
        _ => None,
    };
    app.heard.keyboard.iter().rev().find_map(down)
}

fn buttons(app: &ScriptedClient) -> Vec<bool> {
    let button = |event: &wl_pointer::Event| match event {
        wl_pointer::Event::Button { state, .. } => Some(*state == WEnum::Value(wl_pointer::ButtonState::Pressed)),
        _ => None,
    };
    app.heard.pointer.iter().filter_map(button).collect()
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn keys_that_are_held_while_the_terminal_is_switched_are_let_go_of() {
    let mut keyboard = plugged(Device::keyboard("Test Keyboard"));
    let card = Card::new(1, &[]);
    let (seat, mut app, _window) = start(&card);
    press(&mut keyboard, A, true);
    hears(&mut app, "a is down", |app| (keys(app) == [(A.into(), true)]).then_some(()));

    // By the keys that do it, which stay down as well.
    for key in [CTRL, ALT, F6] {
        press(&mut keyboard, key, true);
    }
    until("the other terminal can be seen", || (terminal() == OTHER).then_some(()));
    hears(&mut app, "all is up", |app| {
        let all = keys(app);
        let up = |key: u16| all.iter().rev().find(|(code, _)| *code == u32::from(key)).is_some_and(|(_, down)| !down);
        (up(A) && up(CTRL) && up(ALT) && modifiers(app) == Some(0)).then_some(())
    });
    assert!(!keys(&app).contains(&(F6.into(), true)), "{:?}", keys(&app));

    app.heard.keyboard.clear();
    for key in [F6, ALT, CTRL, A] {
        press(&mut keyboard, key, false);
    }
    tap(&mut keyboard, B);
    switch(OURS);
    app.sync();
    assert_eq!(keys(&app), [], "what is typed elsewhere is nobody's here");
    until("the keyboard is back", || {
        tap(&mut keyboard, B);
        app.sync();
        keys(&app).contains(&(B.into(), false)).then_some(())
    });
    assert!(keys(&app).iter().all(|(key, _)| *key == u32::from(B)), "{:?}", keys(&app));
    assert_ne!(modifiers(&app), Some(4), "the control key");
    drop(seat);
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn the_super_key_does_nothing_if_the_terminal_is_switched_while_it_is_held() {
    let mut keyboard = plugged(Device::keyboard("Test Keyboard"));
    let card = Card::new(1, &[]);
    let (seat, mut app, _window) = start(&card);
    tap(&mut keyboard, A);
    hears(&mut app, "the keyboard", |app| (keys(app).len() == 2).then_some(()));
    seat.act(&Command::Reset);
    press(&mut keyboard, SUPER, true);
    // It is read before the switch comes.
    std::thread::sleep(Duration::from_millis(200));
    switch(OTHER);
    press(&mut keyboard, SUPER, false);
    switch(OURS);
    app.heard.keyboard.clear();
    until("the keyboard is back", || {
        tap(&mut keyboard, B);
        app.sync();
        keys(&app).contains(&(B.into(), false)).then_some(())
    });
    assert_eq!(seat.report().actions, [""; 0]);
    tap(&mut keyboard, SUPER);
    until("a tap does what it did", || (seat.report().actions.len() == 1).then_some(()));
}

/// What a pointer that is locked goes on telling.
#[derive(Default)]
struct Moved(f64);

impl Dispatch<ZwpRelativePointerV1, ()> for Moved {
    fn event(
        moved: &mut Self,
        _: &ZwpRelativePointerV1,
        event: zwp_relative_pointer_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zwp_relative_pointer_v1::Event::RelativeMotion { dx_unaccel, .. } = event {
            moved.0 += dx_unaccel;
        }
    }
}

delegate_noop!(Moved: ignore WlRegistry);
delegate_noop!(Moved: ignore wl_pointer::WlPointer);
delegate_noop!(Moved: ZwpPointerConstraintsV1);
delegate_noop!(Moved: ignore ZwpLockedPointerV1);
delegate_noop!(Moved: ZwpRelativePointerManagerV1);

/// Locks the pointer to a window, and listens to how far the hand goes.
fn lock(app: &ScriptedClient, window: &Window) -> (EventQueue<Moved>, ZwpLockedPointerV1) {
    let queue = app.connection.new_event_queue::<Moved>();
    let handle = queue.handle();
    let registry = app.connection.display().get_registry(&handle, ());
    let number = |name: &str| app.heard.globals.iter().find(|global| global.1 == name).unwrap().0;
    let pointer = app.seat.get_pointer(&handle, ());
    let constraints: ZwpPointerConstraintsV1 = registry.bind(number("zwp_pointer_constraints_v1"), 1, &handle, ());
    let relative: ZwpRelativePointerManagerV1 =
        registry.bind(number("zwp_relative_pointer_manager_v1"), 1, &handle, ());
    relative.get_relative_pointer(&pointer, &handle, ());
    let lock = constraints.lock_pointer(&window.surface, &pointer, None, Lifetime::Persistent, &handle, ());
    (queue, lock)
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_button_and_a_lock_of_the_pointer_live_through_a_switch_of_the_terminal() {
    let mut mouse = plugged(Device::mouse("Test Mouse"));
    let card = Card::new(1, &[]);
    let (seat, mut app, window) = start(&card);
    let (mut queue, lock) = lock(&app, &window);
    let mut moved = Moved::default();
    queue.roundtrip(&mut moved).unwrap();
    let mut moves = |mouse: &mut Device| {
        let before = moved.0;
        until("the hand is heard", || {
            mouse.begin();
            mouse.say(&[(REL, 0, 5)], STEP);
            queue.roundtrip(&mut moved).unwrap();
            (moved.0 > before).then_some(())
        });
    };
    moves(&mut mouse);
    let still = seat.report().pointer;
    press(&mut mouse, LEFT, true);
    hears(&mut app, "the button is down", |app| (buttons(app) == [true]).then_some(()));
    switch(OTHER);
    hears(&mut app, "the button is up", |app| (buttons(app) == [true, false]).then_some(()));
    press(&mut mouse, LEFT, false);
    mouse.say(&[(REL, 0, 50)], STEP);
    switch(OURS);

    moves(&mut mouse);
    assert_eq!(seat.report().pointer, still, "it is locked as before");
    press(&mut mouse, LEFT, true);
    press(&mut mouse, LEFT, false);
    hears(&mut app, "a click", |app| (buttons(app) == [true, false, true, false]).then_some(()));
    lock.destroy();
    app.sync();
    moves(&mut mouse);
    until("the pointer is free", || (seat.report().pointer != still).then_some(()));
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_finger_on_a_turned_display_is_where_it_is_seen() {
    let mut screen = plugged(Device::screen("Test Screen"));
    let card = Card::new(1, &[]);
    let (seat, mut app, window) = start(&card);
    let toml = format!("[[display]]\nconnector = '{}'\ntransform = '90'", card.connectors()[0]);
    seat.act(&Command::Settings { toml });
    until("the window is as large as the display", || {
        app.sync();
        (seat.report().places[0].1 == [0., 0., 768., 1024.]).then_some(())
    });
    app.acknowledge(&window);
    app.commit(&window.surface, (768, 1024), 0xff00_8000);
    let place = |event: &wl_touch::Event| match event {
        wl_touch::Event::Down { x, y, .. } => Some((*x, *y)),
        _ => None,
    };
    // A fifth from the left of the panel and a quarter from its upper edge, which is on the right.
    hears(&mut app, "the finger is there", |app| {
        screen.begin();
        screen.fingers(1, (20., 15.), (0., 0.), 1);
        screen.lift(1);
        let (x, y) = app.heard.touch.iter().rev().find_map(place)?;
        ((x - 576.).abs() < 1. && (y - 204.8).abs() < 1.).then_some(())
    });
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn fingers_that_are_down_while_the_terminal_is_switched_are_gone() {
    let mut screen = Device::screen("Test Screen");
    let mut pad = plugged(Device::touchpad("Test Touchpad"));
    let card = Card::new(1, &[]);
    let (seat, mut app, _window) = start(&card);
    let downs =
        |app: &ScriptedClient| app.heard.touch.iter().filter(|it| matches!(it, wl_touch::Event::Down { .. })).count();
    let ups =
        |app: &ScriptedClient| app.heard.touch.iter().filter(|it| matches!(it, wl_touch::Event::Up { .. })).count();
    screen.begin();
    screen.fingers(1, (40., 30.), (5., 0.), 3);
    hears(&mut app, "a finger is down", |app| (downs(app) == 1).then_some(()));
    // Three on the touchpad are on the way to the overview.
    pad.begin();
    pad.fingers(3, (15., 45.), (0., -10.), 20);
    std::thread::sleep(Duration::from_millis(300));
    seat.act(&Command::Reset);
    switch(OTHER);
    hears(&mut app, "the finger is gone", |app| {
        app.heard.touch.iter().any(|it| matches!(it, wl_touch::Event::Cancel)).then_some(())
    });
    screen.begin();
    screen.lift(1);
    pad.begin();
    pad.lift(3);
    switch(OURS);

    app.heard.touch.clear();
    let mut taps = 0;
    hears(&mut app, "a new finger", |app| {
        taps += 1;
        screen.begin();
        screen.fingers(1, (40., 30.), (0., 0.), 1);
        screen.lift(1);
        (downs(app) > 0 && ups(app) == downs(app)).then_some(())
    });
    assert_eq!(seat.report().actions, [""; 0], "the overview was left alone");
}

/// Goes to the other terminal by its keys, and back.
fn leaves(keyboard: &mut Device, when: &str) {
    leave_by_keys(keyboard, when);
    switch(OURS);
}

pub fn leave_by_keys(keyboard: &mut Device, when: &str) {
    until(&format!("the keys lead to the other terminal {when}"), || {
        for (key, down) in [(CTRL, true), (ALT, true), (F6, true), (F6, false), (ALT, false), (CTRL, false)] {
            press(keyboard, key, down);
        }
        std::thread::sleep(Duration::from_millis(100));
        (terminal() == OTHER).then_some(())
    });
}

#[derive(Default)]
struct AllKeys(bool);

impl Dispatch<ZwpKeyboardShortcutsInhibitorV1, ()> for AllKeys {
    fn event(
        all: &mut Self,
        _: &ZwpKeyboardShortcutsInhibitorV1,
        event: zwp_keyboard_shortcuts_inhibitor_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        all.0 = matches!(event, zwp_keyboard_shortcuts_inhibitor_v1::Event::Active);
    }
}

delegate_noop!(AllKeys: ignore WlRegistry);
delegate_noop!(AllKeys: ZwpKeyboardShortcutsInhibitManagerV1);

/// The way out of a desktop that is of no use is always there.
#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn the_keys_of_the_terminals_work_whatever_is_wrong_and_whoever_has_the_keyboard() {
    let mut keyboard = plugged(Device::keyboard("Test Keyboard"));
    let card = Card::new(1, &[]);
    card.plug(0, false);
    let seat = Seat::start(&card, "");
    assert_eq!(seat.report().outputs.len(), 0);
    leaves(&mut keyboard, "with no display and no shell");
    card.plug(0, true);
    seat.lit(1);
    leaves(&mut keyboard, "without a shell");

    seat.act(&Command::Settings { toml: "apps.\"org.example.Sandboxed\".all-keys = true".into() });
    let mut app = seat.connect_as(Client::Sandboxed);
    let window = app.window("app", (320, 200), 0xff00_8000);
    let place = || seat.report().places.last().map(|(_, place)| *place);
    let was = until("the window is there", place);
    until("an arrow moves the window", || {
        press(&mut keyboard, ALT, true);
        tap(&mut keyboard, F7);
        press(&mut keyboard, ALT, false);
        tap(&mut keyboard, RIGHT);
        place().filter(|is| *is != was)
    });
    leaves(&mut keyboard, "while the keys move a window");
    tap(&mut keyboard, ESC);
    until("the window is back where it was", || place().filter(|is| *is == was));

    // A key holds a switch to the first window or another layout, and the keys lead away at the first try.
    app.heard.keyboard.clear();
    let other = app.window("other", (320, 200), 0xff00_8000);
    let in_use = || seat.report().windows.last().map(|(number, ..)| *number);
    let was = until("the other window is in use", || in_use().filter(|_| seat.report().windows.len() == 2));
    let places = seat.report().places;
    for (holds, key) in [(ALT, TAB), (SUPER, T)] {
        app.heard.keyboard.clear();
        until("the keyboard is back", || {
            tap(&mut keyboard, B);
            app.sync();
            keys(&app).contains(&(B.into(), false)).then_some(())
        });
        seat.act(&Command::Reset);
        press(&mut keyboard, holds, true);
        tap(&mut keyboard, key);
        until("it is on", || (!seat.report().actions.is_empty()).then_some(()));
        for key in [CTRL, ALT, F6] {
            press(&mut keyboard, key, true);
        }
        until("the keys lead to the other terminal", || (terminal() == OTHER).then_some(()));
        for key in [F6, CTRL, ALT, SUPER] {
            press(&mut keyboard, key, false);
        }
        switch(OURS);
        assert_eq!((in_use(), seat.report().places), (Some(was), places.clone()), "nothing was chosen");
    }
    other.toplevel.destroy();
    app.sync();

    let mut queue = app.connection.new_event_queue::<AllKeys>();
    let handle = queue.handle();
    let registry = app.connection.display().get_registry(&handle, ());
    let name = "zwp_keyboard_shortcuts_inhibit_manager_v1";
    let number = app.heard.globals.iter().find(|global| global.1 == name).unwrap().0;
    let manager: ZwpKeyboardShortcutsInhibitManagerV1 = registry.bind(number, 1, &handle, ());
    manager.inhibit_shortcuts(&window.surface, &app.seat, &handle, ());
    let mut all = AllKeys::default();
    until("the app has all keys", || {
        queue.roundtrip(&mut all).unwrap();
        all.0.then_some(())
    });
    leaves(&mut keyboard, "while an app has all keys");

    // It reads nothing from here on, and has a dialog open that keeps every key.
    let mut shell = seat.connect_as(Client::Shell);
    let dialog = shell.surface(Role::Dialog, "question", None, (200, 100));
    dialog.role.open();
    shell.fill(&dialog, 0xff20_2020);
    until("the dialog has the keyboard", || {
        shell.sync();
        tap(&mut keyboard, B);
        keys(&shell).contains(&(B.into(), false)).then_some(())
    });
    leaves(&mut keyboard, "while a shell hangs with a dialog open");
}

#[test]
#[ignore = "runs in the virtual machine, by dev/vm/run"]
fn a_terminal_that_comes_back_too_fast_to_be_missed_leaves_nothing_dead() {
    let mut keyboard = plugged(Device::keyboard("Test Keyboard"));
    let card = Card::new(1, &[]);
    let (seat, mut app, _window) = start(&card);
    let missed = || {
        let log = run("journalctl", &["--no-pager", "-o", "cat", "-b", "_COMM=dwerg-tty-desk"]);
        log.matches("devices are opened again").count()
    };
    // libseat misses about one in twenty.
    let before = missed();
    let mut rounds = 0;
    while missed() == before {
        assert!(rounds < 200, "libseat missed none");
        for key in [CTRL, ALT, F6] {
            press(&mut keyboard, key, true);
        }
        until("the other terminal can be seen", || (terminal() == OTHER).then_some(()));
        for key in [F6, ALT, CTRL] {
            press(&mut keyboard, key, false);
        }
        std::thread::sleep(Duration::from_millis(rounds % 8 * 10));
        switch(OURS);
        app.heard.keyboard.clear();
        until("it types again", || {
            tap(&mut keyboard, B);
            app.sync();
            keys(&app).contains(&(B.into(), false)).then_some(())
        });
        rounds += 1;
    }
    let painter = Painter::start(&seat, 0);
    moves(&seat, &[1]);
    painter.end();
}
