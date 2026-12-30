//! An app that does what the user's hands do, and one that has what they do, through the portal.

use std::{collections::HashMap, os::unix::net::UnixStream, thread::JoinHandle};

use async_io::block_on;
use reis::{
    ei::{self, button::ButtonState, handshake::ContextType, keyboard::KeyState},
    event::{Device, DeviceCapability as Can, EiEvent},
};
use wayland_client::Proxy as _;
use x11rb::protocol::{Event as XEvent, xproto::ConnectionExt as _};
use zbus::{
    Message,
    export::ordered_stream::OrderedStreamExt,
    zvariant::{OwnedFd, OwnedValue, Value},
};

use dwerg_comp::control::Touch;

use super::{
    bus::{APP, BACKEND, Frontend, PATH, Results, path},
    *,
};
use crate::x11::client::x11_app;

const REMOTE: &str = "org.freedesktop.impl.portal.RemoteDesktop";
const CAPTURE: &str = "org.freedesktop.impl.portal.InputCapture";
const KEYBOARD: u32 = 1;
const POINTER: u32 = 2;
const TOUCH: u32 = 4;
const A: u32 = 30;
const LEFT: u32 = 0x110;
const LONG: Duration = Duration::from_secs(20);

type Options = HashMap<&'static str, Value<'static>>;

fn none() -> Options {
    Options::new()
}

/// Waits until an app has heard something of this kind, and gives all that it has heard.
fn hears(desk: &Desk, app: &mut App, name: &str) -> Vec<String> {
    let begun = Instant::now();
    loop {
        desk.frame();
        let all = heard(app);
        if all.iter().any(|event| event.starts_with(name)) {
            app.forget();
            return all;
        }
        assert!(begun.elapsed() < LONG, "no {name} in {all:?}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// What the pointer and the keyboard did in an app.
fn heard(app: &mut App) -> Vec<String> {
    app.sync();
    app.told(&app.pointer).into_iter().chain(app.told(&app.keyboard)).map(ToString::to_string).collect()
}

/// A session of the remote desktop that wants these devices, up to the question.
fn asks(frontend: &Frontend, session: &'static str, devices: u32) -> JoinHandle<Results> {
    let made: Results = frontend.call(REMOTE, "CreateSession", &(path("make"), path(session), APP, none())).unwrap();
    assert_eq!(made.0, 0);
    let devices = Options::from([("types", devices.into())]);
    let chosen: Results =
        frontend.call(REMOTE, "SelectDevices", &(path("select"), path(session), APP, devices)).unwrap();
    assert_eq!(chosen.0, 0);
    frontend.asks(REMOTE, "Start", (path("start"), path(session), APP, "", none()))
}

/// Moves the pointer and presses a key, or says that it may not.
fn does(frontend: &Frontend, session: &str) -> bool {
    let moves = frontend.call::<()>(REMOTE, "NotifyPointerMotion", &(path(session), none(), 10., 5.));
    let types = [1_u32, 0].map(|pressed| {
        let body = (path(session), none(), A.cast_signed(), pressed);
        frontend.call::<()>(REMOTE, "NotifyKeyboardKeycode", &body)
    });
    let all = [moves].into_iter().chain(types).map(|done| match done {
        Ok(()) => true,
        Err(zbus::Error::MethodError(name, ..)) => {
            assert_eq!(name.as_str(), "org.freedesktop.DBus.Error.AccessDenied");
            false
        }
        Err(error) => panic!("{error}"),
    });
    let all: Vec<_> = all.collect();
    assert!(all.iter().all(|done| *done == all[0]), "{all:?}");
    all[0]
}

/// Tries all that an app can do with this session as a program that is not the frontend.
fn strangers_hands(frontend: &Frontend, session: &str) {
    let stranger = frontend.stranger();
    let refused = |method: &str, body: &dyn Fn(&str) -> zbus::Result<Message>| match body(method) {
        Err(zbus::Error::MethodError(name, ..)) => {
            assert_eq!(name.as_str(), "org.freedesktop.DBus.Error.AccessDenied", "{method}");
        }
        other => panic!("{method}: {other:?}"),
    };
    macro_rules! refused {
        ($($method:literal: $($with:expr),*;)*) => {$(
            refused($method, &|method| {
                let body = (path(session), none(), $($with),*);
                block_on(stranger.call_method(Some(BACKEND), PATH, Some(REMOTE), method, &body))
            });
        )*};
    }
    refused! {
        "NotifyPointerMotion": 10_f64, 5_f64;
        "NotifyPointerMotionAbsolute": 0_u32, 10_f64, 5_f64;
        "NotifyPointerButton": LEFT.cast_signed(), 1_u32;
        "NotifyPointerAxis": 0_f64, 5_f64;
        "NotifyPointerAxisDiscrete": 0_u32, 1_i32;
        "NotifyKeyboardKeycode": A.cast_signed(), 1_u32;
        "NotifyKeyboardKeysym": 0x61_i32, 1_u32;
        "NotifyTouchDown": 0_u32, 0_u32, 10_f64, 5_f64;
        "NotifyTouchMotion": 0_u32, 0_u32, 10_f64, 5_f64;
        "NotifyTouchUp": 0_u32;
    }
}

#[test]
fn a_stranger_has_no_hands_in_the_session_of_an_app() {
    let desk = Desk::start(&["640x480"]);
    let frontend = Frontend::start(&desk);
    let mut user = User::new(&desk);
    let starts = asks(&frontend, "one", KEYBOARD | POINTER | TOUCH);
    user.answers(&[], Answer::Allow);
    assert_eq!(starts.join().unwrap().0, 0);
    strangers_hands(&frontend, "one");
    assert!(does(&frontend, "one"));
}

#[test]
fn an_app_moves_the_pointer_and_types_after_a_yes_and_not_before() {
    let desk = Desk::start(&["640x480"]);
    let frontend = Frontend::start(&desk);
    let mut user = User::new(&desk);
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (100., 100.), (200, 200), GREEN);
    desk.control(&Command::Pointer { x: 150., y: 150. });
    app.sync();
    app.forget();

    let starts = asks(&frontend, "one", KEYBOARD | POINTER);
    let asked = user.hears("ShareQuestion");
    assert!(asked.contains("purpose: Value(Control)") && asked.contains(APP), "{asked}");
    assert!(!does(&frontend, "one"), "nobody has said yes yet");
    user.desktop.answer(number(&asked, "serial"), Answer::Deny);
    user.app.sync();
    assert_eq!(starts.join().unwrap().0, 1);
    assert!(!does(&frontend, "one"), "the user has said no");
    desk.frame();
    let all = heard(&mut app);
    assert!(!all.iter().any(|event| event.starts_with("Motion") || event.starts_with("Key ")), "{all:?}");

    let starts = asks(&frontend, "two", KEYBOARD | POINTER);
    user.answers(&[], Answer::Allow);
    let (result, results) = starts.join().unwrap();
    assert_eq!((result, u32::try_from(&results["devices"]).unwrap()), (0, KEYBOARD | POINTER));
    let share = number(&user.hears("ShareIs"), "share");
    assert!(does(&frontend, "two"));
    // The key goes up after everything else.
    let all = hears(&desk, &mut app, "Key { serial");
    assert!(all.iter().any(|event| event.starts_with("Motion")), "{all:?}");
    let place = desk.report().pointer;
    assert_eq!((place.0, place.1), (160., 155.));

    // The user ends it in the bar.
    let mut signals = frontend.signals();
    user.desktop.end_share(share);
    user.app.sync();
    let closed = block_on(signals.next()).unwrap().unwrap();
    assert_eq!(closed.header().member().unwrap().as_str(), "Closed");
    assert!(!does(&frontend, "two"));
}

/// The app's end of `libei`, with its devices once they are there.
struct Hands {
    context: ei::Context,
    connection: reis::event::Connection,
    events: Box<dyn Iterator<Item = EiEvent>>,
    devices: Vec<Device>,
}

impl Hands {
    fn new(fd: OwnedFd, way: ContextType, kinds: &[Can]) -> Self {
        let socket = UnixStream::from(std::os::fd::OwnedFd::from(fd));
        let context = ei::Context::new(socket).unwrap();
        let (connection, events) = context.handshake_blocking("call", way).unwrap();
        let mut events = events.map(Result::unwrap);
        let mut devices = Vec::new();
        while devices.len() < kinds.len() {
            match events.next().unwrap() {
                EiEvent::SeatAdded(seat) => {
                    seat.seat.bind_capabilities(Can::Pointer | Can::Button | Can::Keyboard | Can::Touch);
                    context.flush().unwrap();
                }
                EiEvent::DeviceResumed(device) => devices.push(device.device),
                _ => {}
            }
        }
        Self { context, connection, events: Box::new(events), devices }
    }

    fn with<I: ei::Interface>(&self, does: impl FnOnce(&I)) {
        let of = |device: &Device| Some((device.clone(), device.interface::<I>()?));
        let (device, interface) = self.devices.iter().find_map(of).unwrap();
        let serial = self.connection.serial();
        device.device().start_emulating(serial, 1);
        does(&interface);
        device.device().frame(serial, 0);
        self.context.flush().unwrap();
    }
}

#[test]
fn an_app_with_libei_does_the_same_and_only_while_it_is_shared() {
    let desk = Desk::start(&["640x480"]);
    let frontend = Frontend::start(&desk);
    let mut user = User::new(&desk);
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (100., 100.), (200, 200), GREEN);
    desk.control(&Command::Pointer { x: 150., y: 150. });
    app.sync();
    app.forget();
    let connects = || frontend.call::<OwnedFd>(REMOTE, "ConnectToEIS", &(path("one"), APP, none()));

    let starts = asks(&frontend, "one", KEYBOARD | POINTER);
    let serial = number(&user.hears("ShareQuestion"), "serial");
    assert!(connects().is_err(), "nobody has said yes yet");
    user.desktop.answer(serial, Answer::Allow);
    user.app.sync();
    assert_eq!(starts.join().unwrap().0, 0);
    let hands = Hands::new(connects().unwrap(), ContextType::Sender, &[Can::Pointer, Can::Keyboard]);
    hands.with::<ei::Pointer>(|to| to.motion_relative(20., 10.));
    hears(&desk, &mut app, "Motion");
    let place = desk.report().pointer;
    assert_eq!((place.0, place.1), (170., 160.));
    hands.with::<ei::Button>(|to| to.button(LEFT, ButtonState::Press));
    hands.with::<ei::Button>(|to| to.button(LEFT, ButtonState::Released));
    hears(&desk, &mut app, "Button");
    hands.with::<ei::Keyboard>(|to| to.key(A, KeyState::Press));
    hands.with::<ei::Keyboard>(|to| to.key(A, KeyState::Released));
    hears(&desk, &mut app, "Key { serial");

    frontend.close("one", "Session");
    user.hears("ShareGone");
    // It is told, or cut off.
    let mut events = hands.events;
    assert!(events.all(|event| !matches!(event, EiEvent::DeviceAdded(_))));
}

/// The options of a signal, which are the last thing in it.
fn about(signal: &Message) -> HashMap<String, OwnedValue> {
    signal.body().deserialize::<(zbus::zvariant::OwnedObjectPath, HashMap<String, OwnedValue>)>().unwrap().1
}

#[test]
fn an_app_has_the_hands_past_a_barrier_and_gives_them_back() {
    let desk = Desk::start(&["640x480"]);
    let frontend = Frontend::start(&desk);
    let mut user = User::new(&desk);
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (100., 100.), (200, 200), GREEN);
    let mut signals = frontend.signals();
    let mut signal = |name: &str| loop {
        let signal = block_on(signals.next()).unwrap().unwrap();
        if signal.header().member().unwrap().as_str() == name {
            return about(&signal);
        }
    };

    let _: HashMap<String, OwnedValue> = frontend.call(CAPTURE, "CreateSession2", &(path("one"), APP, none())).unwrap();
    let zones = || frontend.call::<Results>(CAPTURE, "GetZones", &(path("zones"), path("one"), APP, none())).unwrap();
    assert_ne!(zones().0, 0, "nobody has said yes yet");
    let wants = Options::from([("capabilities", (KEYBOARD | POINTER).into())]);
    let starts = frontend.asks(CAPTURE, "Start", (path("start"), path("one"), APP, "", wants));
    let asked = user.hears("ShareQuestion");
    assert!(asked.contains("purpose: Value(Capture)"), "{asked}");
    user.desktop.answer(number(&asked, "serial"), Answer::Allow);
    user.app.sync();
    assert_eq!(starts.join().unwrap().0, 0);
    let fd = frontend.call::<OwnedFd>(CAPTURE, "ConnectToEIS", &(path("one"), APP, none())).unwrap();
    let mut hands = Hands::new(fd, ContextType::Receiver, &[Can::Pointer, Can::Keyboard]);

    let (_, about) = zones();
    let all = Vec::<(u32, u32, i32, i32)>::try_from(about["zones"].try_clone().unwrap()).unwrap();
    assert_eq!(all, [(640, 480, 0, 0)]);
    let set = u32::try_from(&about["zone_set"]).unwrap();
    let barrier =
        |id: u32, place: (i32, i32, i32, i32)| Options::from([("barrier_id", id.into()), ("position", place.into())]);
    // The second is in the middle of the display.
    let barriers = vec![barrier(7, (0, 0, 0, 479)), barrier(8, (300, 0, 300, 479))];
    let body = (path("set"), path("one"), APP, none(), barriers, set);
    let (_, failed) = frontend.call::<Results>(CAPTURE, "SetPointerBarriers", &body).unwrap();
    assert_eq!(Vec::<u32>::try_from(failed["failed_barriers"].try_clone().unwrap()).unwrap(), [8]);

    let moves = |x, y| desk.control(&Command::PointerBy { x, y });
    desk.control(&Command::Pointer { x: 5., y: 200. });
    moves(-20., 0.);
    assert_eq!(desk.report().pointer.0, 0., "it is not enabled yet");
    let enabled: Results = frontend.call(CAPTURE, "Enable", &(path("one"), APP, none())).unwrap();
    assert_eq!(enabled.0, 0);
    // The answer does not wait for the compositor.
    std::thread::sleep(Duration::from_millis(100));
    app.sync();
    app.forget();
    moves(-20., 0.);
    let about = signal("Activated");
    assert_eq!(u32::try_from(&about["barrier_id"]).unwrap(), 7);
    let activation = u32::try_from(&about["activation_id"]).unwrap();

    moves(3., 4.);
    desk.control(&Command::Key { code: A, pressed: true });
    desk.control(&Command::Key { code: A, pressed: false });
    let (mut has_moved, mut keys) = (false, Vec::new());
    while keys.len() < 2 {
        match hands.events.next().unwrap() {
            EiEvent::PointerMotion(by) => has_moved |= (by.dx, by.dy) == (3., 4.),
            EiEvent::KeyboardKey(key) => keys.push((key.key, key.state == KeyState::Press)),
            _ => {}
        }
    }
    assert!(has_moved);
    assert_eq!(keys, [(A, true), (A, false)]);
    let all = heard(&mut app);
    assert!(!all.iter().any(|event| event.starts_with("Key { serial")), "{all:?}");
    assert_eq!(desk.report().pointer.0, 0.);

    let at = Options::from([("activation_id", activation.into()), ("cursor_position", (150., 150.).into())]);
    let released: Results = frontend.call(CAPTURE, "Release", &(path("one"), APP, at)).unwrap();
    assert_eq!(released.0, 0);
    assert_eq!(u32::try_from(&signal("Deactivated")["activation_id"]).unwrap(), activation);
    desk.control(&Command::Key { code: A, pressed: true });
    desk.control(&Command::Key { code: A, pressed: false });
    hears(&desk, &mut app, "Key { serial");

    // The user can always take them back.
    desk.control(&Command::Pointer { x: 5., y: 200. });
    moves(-20., 0.);
    signal("Activated");
    const BACK: [u32; 3] = [125, 42, 1];
    crate::input::press(&desk, &BACK);
    signal("Deactivated");
    signal("Disabled");
    moves(-20., 0.);
    app.sync();
    app.forget();
    desk.control(&Command::Key { code: A, pressed: true });
    desk.control(&Command::Key { code: A, pressed: false });
    hears(&desk, &mut app, "Key { serial");
}

/// What the fingers did in an app since this was asked last.
fn touched(app: &mut App) -> Vec<String> {
    app.sync();
    let all = app.order(&[app.touch.id()]);
    let all = all.into_iter().filter(|event| *event != "Frame").map(ToString::to_string).collect();
    app.forget();
    all
}

/// The keys or the buttons that an app heard of, and whether each went down.
fn pressed(app: &mut App, what: &str) -> Vec<(u32, bool)> {
    let (event, number_of) = (format!("{what} {{ serial"), what.to_lowercase());
    let all = heard(app).into_iter().filter(|heard| heard.starts_with(&event));
    let all = all.map(|event| (number(&event, &number_of), event.contains("(Pressed)"))).collect();
    app.forget();
    all
}

#[test]
fn a_finger_of_the_user_stays_down_when_a_remote_session_ends() {
    let desk = Desk::start(&["640x480"]);
    let frontend = Frontend::start(&desk);
    let mut user = User::new(&desk);
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (100., 100.), (200, 200), GREEN);
    let down = |finger, x| desk.touch(Touch::Down { finger, x, y: 150. });
    let moves = |finger, x| desk.touch(Touch::Move { finger, x, y: 160. });

    // One that does nothing.
    let starts = asks(&frontend, "one", KEYBOARD);
    user.answers(&[], Answer::Allow);
    assert_eq!(starts.join().unwrap().0, 0);
    touched(&mut app);
    down(0, 150.);
    moves(0, 155.);
    assert_eq!(touched(&mut app), ["Down", "Motion"]);
    frontend.close("one", "Session");
    user.hears("ShareGone");
    moves(0, 160.);
    assert_eq!(touched(&mut app), ["Motion"]);

    // One with a finger of its own, which is all that goes up with it.
    let starts = asks(&frontend, "two", TOUCH);
    user.answers(&[], Answer::Allow);
    assert_eq!(starts.join().unwrap().0, 0);
    let fd = frontend.call::<OwnedFd>(REMOTE, "ConnectToEIS", &(path("two"), APP, none())).unwrap();
    let hands = Hands::new(fd, ContextType::Sender, &[Can::Touch]);
    hands.with::<ei::Touchscreen>(|to| to.down(3, 200., 200.));
    let begun = Instant::now();
    while touched(&mut app) != ["Down"] {
        assert!(begun.elapsed() < LONG, "the app's finger does not come");
        std::thread::sleep(Duration::from_millis(5));
    }
    frontend.close("two", "Session");
    user.hears("ShareGone");
    assert_eq!(touched(&mut app), ["Up"]);
    moves(0, 170.);
    desk.touch(Touch::Up { finger: 0 });
    assert_eq!(touched(&mut app), ["Motion", "Up"]);
}

/// An app that has these devices past the left edge of the display, up to where the pointer goes over that.
struct Captures<'a> {
    desk: &'a Desk,
    frontend: &'a Frontend,
    signals: zbus::MessageStream,
    hands: Hands,
}

impl<'a> Captures<'a> {
    fn start(desk: &'a Desk, frontend: &'a Frontend, user: &mut User, devices: u32, kind: Can) -> Self {
        let signals = frontend.signals();
        let _: HashMap<String, OwnedValue> =
            frontend.call(CAPTURE, "CreateSession2", &(path("one"), APP, none())).unwrap();
        let wants = Options::from([("capabilities", devices.into())]);
        let starts = frontend.asks(CAPTURE, "Start", (path("start"), path("one"), APP, "", wants));
        user.answers(&[], Answer::Allow);
        let (result, results) = starts.join().unwrap();
        assert_eq!((result, u32::try_from(&results["capabilities"]).unwrap()), (0, devices));
        let fd = frontend.call::<OwnedFd>(CAPTURE, "ConnectToEIS", &(path("one"), APP, none())).unwrap();
        let hands = Hands::new(fd, ContextType::Receiver, &[kind]);
        let (_, about) =
            frontend.call::<Results>(CAPTURE, "GetZones", &(path("zones"), path("one"), APP, none())).unwrap();
        let set = u32::try_from(&about["zone_set"]).unwrap();
        let barrier = Options::from([("barrier_id", 7_u32.into()), ("position", (0, 0, 0, 479).into())]);
        let body = (path("set"), path("one"), APP, none(), vec![barrier], set);
        frontend.call::<Results>(CAPTURE, "SetPointerBarriers", &body).unwrap();
        let enabled: Results = frontend.call(CAPTURE, "Enable", &(path("one"), APP, none())).unwrap();
        assert_eq!(enabled.0, 0);
        // The answer does not wait for the compositor.
        std::thread::sleep(Duration::from_millis(100));
        Self { desk, frontend, signals, hands }
    }

    fn signal(&mut self, name: &str) -> HashMap<String, OwnedValue> {
        loop {
            let signal = block_on(self.signals.next()).unwrap().unwrap();
            if signal.header().member().unwrap().as_str() == name {
                return about(&signal);
            }
        }
    }

    /// Pushes the pointer over the edge, and gives the number of what begins with that.
    fn begins(&mut self) -> u32 {
        self.desk.control(&Command::Pointer { x: 5., y: 200. });
        self.desk.control(&Command::PointerBy { x: -20., y: 0. });
        u32::try_from(&self.signal("Activated")["activation_id"]).unwrap()
    }

    /// The app gives it back, with the pointer at a place that it would like.
    fn releases(&mut self, activation: u32) {
        let at = Options::from([("activation_id", activation.into()), ("cursor_position", (290., 290.).into())]);
        let released: Results = self.frontend.call(CAPTURE, "Release", &(path("one"), APP, at)).unwrap();
        assert_eq!(released.0, 0);
        self.signal("Deactivated");
    }

    /// The next key or button that the app gets. Of a device that it does not have it gets nothing.
    fn next(&mut self) -> (u32, bool) {
        loop {
            match self.hands.events.next().unwrap() {
                EiEvent::KeyboardKey(key) => return (key.key, key.state == KeyState::Press),
                EiEvent::Button(button) => return (button.button, button.state == ButtonState::Press),
                _ => {}
            }
        }
    }
}

#[test]
fn the_keyboard_stays_the_desktops_when_an_app_has_only_the_pointer() {
    let desk = Desk::start(&["640x480"]);
    let frontend = Frontend::start(&desk);
    let mut user = User::new(&desk);
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (100., 100.), (200, 200), GREEN);
    let mut captures = Captures::start(&desk, &frontend, &mut user, POINTER, Can::Pointer);
    let key = |code, pressed| drop(desk.control(&Command::Key { code, pressed }));
    let button = |pressed| drop(desk.control(&Command::Button { code: LEFT, pressed }));

    let activation = captures.begins();
    app.sync();
    app.forget();
    key(A, true);
    key(A, false);
    assert_eq!(pressed(&mut app, "Key"), [(A, true), (A, false)]);
    desk.control(&Command::PointerBy { x: 170., y: 0. });
    assert_eq!(desk.report().pointer.0, 5.);
    button(true);
    assert_eq!(captures.next(), (LEFT, true), "and no key before it");

    // Each is let go where it went down.
    key(A, true);
    captures.releases(activation);
    assert_eq!(captures.next(), (LEFT, false));
    let place = desk.report().pointer;
    assert_eq!((place.0, place.1), (290., 290.));
    key(A, false);
    assert_eq!(pressed(&mut app, "Key"), [(A, true), (A, false)]);
    button(false);
    assert_eq!(pressed(&mut app, "Button"), []);
    button(true);
    button(false);
    assert_eq!(pressed(&mut app, "Button"), [(LEFT, true), (LEFT, false)]);

    // The way back is of keys that the desktop has.
    const BACK: [u32; 3] = [125, 42, 1];
    captures.begins();
    app.sync();
    app.forget();
    crate::input::press(&desk, &BACK);
    captures.signal("Deactivated");
    captures.signal("Disabled");
    assert!(pressed(&mut app, "Key").iter().all(|(key, _)| *key != BACK[2]));
    key(A, true);
    key(A, false);
    assert_eq!(pressed(&mut app, "Key"), [(A, true), (A, false)]);
}

#[test]
fn the_pointer_stays_the_desktops_when_an_app_has_only_the_keyboard() {
    let desk = Desk::start(&["640x480"]);
    let frontend = Frontend::start(&desk);
    let mut user = User::new(&desk);
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (100., 100.), (200, 200), GREEN);
    let mut captures = Captures::start(&desk, &frontend, &mut user, KEYBOARD, Can::Keyboard);
    let key = |code, pressed| drop(desk.control(&Command::Key { code, pressed }));
    let button = |pressed| drop(desk.control(&Command::Button { code: LEFT, pressed }));

    let activation = captures.begins();
    app.sync();
    app.forget();
    desk.control(&Command::PointerBy { x: 150., y: -50. });
    let place = desk.report().pointer;
    assert_eq!((place.0, place.1), (150., 150.));
    button(true);
    button(false);
    desk.control(&Command::Fingers { x: 0., y: 10. });
    let all = heard(&mut app);
    assert!(["Enter", "Axis"].iter().all(|name| all.iter().any(|event| event.starts_with(name))), "{all:?}");
    assert_eq!(pressed(&mut app, "Button"), [(LEFT, true), (LEFT, false)]);
    key(A, true);
    assert_eq!(captures.next(), (A, true), "and no button before it");

    // Each is let go where it went down.
    button(true);
    captures.releases(activation);
    assert_eq!(captures.next(), (A, false));
    let place = desk.report().pointer;
    assert_eq!((place.0, place.1), (150., 150.), "the pointer was never the app's");
    button(false);
    assert_eq!(pressed(&mut app, "Button"), [(LEFT, true), (LEFT, false)]);
    key(A, false);
    assert_eq!(pressed(&mut app, "Key"), []);
    key(A, true);
    key(A, false);
    assert_eq!(pressed(&mut app, "Key"), [(A, true), (A, false)]);
}

#[test]
fn a_symbol_that_no_key_has_is_typed_into_every_kind_of_app() {
    /// `U1F600` and `U4E2D` of `xkbcommon-keysyms.h`.
    const SYMBOLS: [u32; 3] = [0x0101_f600, 0x0100_4e2d, 0x0101_f600];
    let desk = Desk::start(&["640x480"]);
    let frontend = Frontend::start(&desk);
    let mut user = User::new(&desk);
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (100., 100.), (200, 200), GREEN);
    let starts = asks(&frontend, "one", KEYBOARD);
    user.answers(&[], Answer::Allow);
    assert_eq!(starts.join().unwrap().0, 0);
    let types = |symbol: u32| {
        for pressed in [1_u32, 0] {
            let body = (path("one"), none(), symbol.cast_signed(), pressed);
            frontend.call::<()>(REMOTE, "NotifyKeyboardKeysym", &body).unwrap();
        }
    };
    app.sync();
    app.forget();
    for symbol in SYMBOLS {
        types(symbol);
        let all = hears(&desk, &mut app, "Key { serial");
        assert!(all.iter().any(|event| event.starts_with("Keymap")), "{all:?}");
    }

    let x11 = x11_app(&desk);
    x11.show(x11.window("X11", (0, 0, 200, 200), BLUE));
    desk.until("it is there", |report| report.windows.iter().any(|(.., title)| title == "X11"));
    desk.settle();
    x11.events();
    for symbol in SYMBOLS {
        types(symbol);
        let begun = Instant::now();
        let code = loop {
            let key = x11.events().into_iter().find_map(|event| match event {
                XEvent::KeyPress(key) => Some(key.detail),
                _ => None,
            });
            if let Some(code) = key {
                break code;
            }
            assert!(begun.elapsed() < LONG, "no key for {symbol:x}");
            std::thread::sleep(Duration::from_millis(5));
        };
        let map = x11.connection.get_keyboard_mapping(code, 1).unwrap().reply().unwrap();
        assert_eq!(map.keysyms[0], symbol);
    }
}
