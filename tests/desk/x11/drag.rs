//! What is dragged from an X11 app into a Wayland app, and the other way.

use std::{
    io::{Read, pipe},
    os::fd::AsFd,
    thread::sleep,
    time::Instant,
};

use dwerg_comp::control::{Command, Touch};
use dwerg_test::Desk;
use rustix::process::Signal;
use wayland_client::protocol::wl_data_device_manager::DndAction;
use x11rb::{
    CURRENT_TIME,
    connection::Connection as _,
    protocol::{
        Event,
        xproto::{
            Atom, AtomEnum, ChangeWindowAttributesAux, ClientMessageEvent, ConnectionExt as _, EventMask, PropMode,
            SELECTION_NOTIFY_EVENT, SelectionNotifyEvent, SelectionRequestEvent,
        },
    },
    wrapper::ConnectionExt as _,
};

use super::{
    at, button,
    client::{X11App, x11_app},
    faults::{signal, xwayland},
    open, pointer,
    stall::Drawn,
};
use crate::{
    drag::{Side, has},
    windows::{BLUE, GREEN, RED, ms, rgba},
};

const TEXT: &str = "text/plain;charset=utf-8";
const COPY: &str = "XdndActionCopy";
const MOVE: &str = "XdndActionMove";
/// `KEY_ESC` and `KEY_LEFTSHIFT`.
const ESCAPE: u32 = 1;
const SHIFT: u32 = 42;
/// A point of the window at the left, and one of that at the right.
const LEFT: (f64, f64) = (100., 200.);
const RIGHT: (f64, f64) = (400., 200.);
/// The time that the source gives with its drop.
const DROPPED: u32 = 4242;

/// An X11 app with a window that drags and is dragged to.
struct Xdnd {
    app: X11App,
    window: u32,
}

impl Xdnd {
    /// With a window of 200 by 200 at the left.
    fn new(desk: &Desk) -> Self {
        Self::at(desk, "x11", 0, true)
    }

    fn at(desk: &Desk, name: &str, x: i32, takes: bool) -> Self {
        let app = x11_app(desk);
        let window = app.window(name, (0, 0, 200, 200), BLUE);
        app.configure(window, &at(x, 100));
        if takes {
            app.numbers(window, app.atom("XdndAware"), AtomEnum::ATOM, &[5]);
        }
        let events = EventMask::BUTTON_PRESS
            | EventMask::BUTTON_RELEASE
            | EventMask::BUTTON_MOTION
            | EventMask::KEY_PRESS
            | EventMask::STRUCTURE_NOTIFY;
        app.connection.change_window_attributes(window, &ChangeWindowAttributesAux::new().event_mask(events)).unwrap();
        open(desk, &app, window, name);
        Self { app, window }
    }

    /// Presses on the window, and has the app take the selection for a drag.
    fn lifts(&self, desk: &Desk) {
        pointer(desk, LEFT.0, LEFT.1);
        button(desk, true);
        desk.settle();
        self.begins(desk);
    }

    fn begins(&self, desk: &Desk) {
        self.app.connection.set_selection_owner(self.window, self.app.atom("XdndSelection"), CURRENT_TIME).unwrap();
        self.app.sync();
        desk.settle();
        self.app.events();
    }

    /// The window below the pointer that takes what is dragged.
    fn below(&self) -> Option<u32> {
        let mut window = self.app.root;
        loop {
            let child = self.app.connection.query_pointer(window).unwrap().reply().unwrap().child;
            if child == 0 {
                return None;
            }
            if !self.app.property(child, "XdndAware").is_empty() {
                return Some(child);
            }
            window = child;
        }
    }

    fn says(&self, to: u32, what: &str, words: [u32; 5]) {
        let event = ClientMessageEvent::new(32, to, self.app.atom(what), words);
        self.app.connection.send_event(false, to, EventMask::NO_EVENT, event).unwrap();
        self.app.sync();
    }

    /// Goes to the window below the pointer with these types.
    fn comes(&self, types: &[&str]) -> u32 {
        let to = self.below().expect("nothing takes it there");
        let mut words = [self.window, 5 << 24, 0, 0, 0];
        types.iter().zip(&mut words[2..]).for_each(|(name, word)| *word = self.app.atom(name));
        self.says(to, "XdndEnter", words);
        to
    }

    /// Goes to the compositor's window with them, to have them copied, and hears that nobody has said a word.
    fn enters(&self, desk: &Desk, types: &[&str]) -> u32 {
        let to = self.comes(types);
        assert_ne!(to, self.window);
        assert!(!self.moves(to, COPY).0);
        desk.settle();
        to
    }

    /// Says where it is, and gives whether the target takes it and what that would do.
    fn moves(&self, to: u32, action: &str) -> (bool, Atom) {
        self.says(to, "XdndPosition", [self.window, 0, 0, 7, self.app.atom(action)]);
        self.status()
    }

    fn status(&self) -> (bool, Atom) {
        let words = self.told("XdndStatus");
        (words[1] & 1 == 1, words[4])
    }

    fn takes_it(&self, action: &str) -> (bool, Atom) {
        (true, self.app.atom(action))
    }

    /// The next event that is one of these.
    fn next<T>(&self, what: &str, mut of: impl FnMut(Event) -> Option<T>) -> T {
        let begin = Instant::now();
        loop {
            while let Some(event) = self.app.connection.poll_for_event().unwrap() {
                if let Some(found) = of(event) {
                    return found;
                }
            }
            assert!(begin.elapsed().as_secs() < 30, "never so: {what}");
            sleep(ms(1));
        }
    }

    fn told(&self, what: &str) -> [u32; 5] {
        let name = self.app.atom(what);
        self.next(what, |event| match event {
            Event::ClientMessage(message) if message.type_ == name => Some(message.data.as_data32()),
            _ => None,
        })
    }

    fn asked(&self) -> SelectionRequestEvent {
        self.next("a request for the data", |event| match event {
            Event::SelectionRequest(asked) => Some(asked),
            _ => None,
        })
    }

    fn answers(&self, asked: &SelectionRequestEvent, content: &[u8]) {
        let (to, into) = (asked.requestor, asked.property);
        self.app.connection.change_property8(PropMode::REPLACE, to, into, asked.target, content).unwrap();
        let answer = SelectionNotifyEvent {
            response_type: SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time: asked.time,
            requestor: to,
            selection: asked.selection,
            target: asked.target,
            property: into,
        };
        self.app.connection.send_event(false, to, EventMask::NO_EVENT, answer).unwrap();
        self.app.sync();
    }

    /// Answers that it lives, once it is asked that.
    fn is_alive(&self, desk: &Desk) {
        let name = self.app.atom("_NET_WM_PING");
        let words = self.next("a question", |event| match event {
            Event::ClientMessage(asked) => Some(asked.data.as_data32()).filter(|words| words[0] == name),
            _ => None,
        });
        self.app.message(self.app.root, self.app.atom("WM_PROTOCOLS"), words);
        hear(desk, self);
    }

    fn accepts(&self, from: u32, action: &str) {
        self.says(from, "XdndStatus", [self.window, 1, 0, 0, self.app.atom(action)]);
    }
}

fn point(desk: &Desk, (x, y): (f64, f64)) {
    pointer(desk, x, y);
    desk.settle();
}

fn key(desk: &Desk, code: u32, pressed: bool) {
    desk.control(&Command::Key { code, pressed });
    desk.settle();
}

/// Lets the source of a drag hear all that the X11 app has said until now.
fn hear(desk: &Desk, x11: &Xdnd) {
    x11.app.sync();
    desk.settle();
}

#[test]
fn a_wayland_app_takes_what_an_x11_app_drags() {
    let desk = Desk::start(&["640x480"]);
    let x11 = Xdnd::new(&desk);
    let mut to = Side::new(&desk, "to", 300., GREEN);
    x11.lifts(&desk);
    point(&desk, RIGHT);
    assert!(x11.app.events().iter().any(|event| matches!(event, Event::MotionNotify(_))), "it drags by itself");
    let below = x11.enters(&desk, &["UTF8_STRING", "image/png"]);
    let offer = to.takes(DndAction::Move);
    let told = to.app.told(&offer).join(" ");
    assert!(told.contains(TEXT) && told.contains("image/png") && !told.contains("Move"), "{told}");
    // It hears of that without another step.
    assert_eq!(x11.status(), x11.takes_it(COPY));
    // The user has another wish, and the hand lies still.
    assert_eq!(x11.moves(below, MOVE), x11.takes_it(COPY), "that is not the last word");
    assert_eq!(x11.status(), x11.takes_it(MOVE));

    button(&desk, false);
    let release = |event| matches!(event, Event::ButtonRelease(_)).then_some(());
    x11.next("the button is let go", release);
    let (mut out, into) = pipe().unwrap();
    offer.receive(TEXT.into(), into.as_fd());
    drop(into);
    assert_eq!(to.drags(), ["DataOffer", "Enter", "Motion", "Drop", "Leave"]);
    desk.settle();
    let early = x11.app.events();
    assert!(!early.iter().any(|event| matches!(event, Event::SelectionRequest(_))), "it has not dropped it yet");
    x11.says(below, "XdndDrop", [x11.window, 0, DROPPED, 0, 0]);
    let asked = x11.asked();
    assert_eq!((asked.time, asked.target), (DROPPED, x11.app.atom("UTF8_STRING")));
    x11.answers(&asked, b"given");
    let mut content = Vec::new();
    out.read_to_end(&mut content).unwrap();
    assert_eq!(content, b"given");
    offer.finish();
    to.app.sync();
    assert_eq!(x11.told("XdndFinished"), [below, 1, x11.app.atom(MOVE), 0, 0]);

    // The next one is another drag.
    x11.lifts(&desk);
    point(&desk, RIGHT);
    let next = x11.enters(&desk, &["UTF8_STRING"]);
    assert_ne!(next, below);
    to.takes(DndAction::Copy);
    button(&desk, false);
}

#[test]
fn what_nobody_takes_from_an_x11_app_is_not_given() {
    let desk = Desk::start(&["640x480"]);
    let x11 = Xdnd::new(&desk);
    let mut to = Side::new(&desk, "to", 300., GREEN);
    x11.lifts(&desk);
    point(&desk, RIGHT);
    let below = x11.enters(&desk, &["UTF8_STRING"]);
    to.takes(DndAction::Copy);
    while !x11.moves(below, COPY).0 {}
    // There is nothing but the desktop.
    point(&desk, (400., 400.));
    assert_eq!(x11.below(), Some(below));
    // What it was told by itself until now answers nothing.
    x11.app.events();
    assert!(!x11.moves(below, COPY).0);
    button(&desk, false);
    x11.says(below, "XdndDrop", [x11.window, 0, DROPPED, 0, 0]);
    assert_eq!(x11.told("XdndFinished")[1], 0);
    assert_eq!(to.drags(), ["DataOffer", "Enter", "Leave"]);
}

#[test]
fn an_x11_app_that_ends_its_drag_gives_nothing() {
    let desk = Desk::start(&["640x480"]);
    let x11 = Xdnd::new(&desk);
    let mut to = Side::new(&desk, "to", 300., GREEN);
    x11.lifts(&desk);
    point(&desk, RIGHT);
    let below = x11.enters(&desk, &["UTF8_STRING"]);
    to.takes(DndAction::Copy);
    x11.app.events();
    key(&desk, ESCAPE, true);
    key(&desk, ESCAPE, false);
    let pressed = |event| matches!(event, Event::KeyPress(key) if u32::from(key.detail) == ESCAPE + 8).then_some(());
    x11.next("Escape", pressed);
    assert_eq!(to.drags(), ["DataOffer", "Enter", "Leave"]);
    x11.says(below, "XdndLeave", [x11.window, 0, 0, 0, 0]);
    button(&desk, false);
    desk.settle();

    // It can also do so for a reason of its own.
    x11.lifts(&desk);
    point(&desk, RIGHT);
    let below = x11.enters(&desk, &["UTF8_STRING"]);
    to.takes(DndAction::Copy);
    x11.says(below, "XdndLeave", [x11.window, 0, 0, 0, 0]);
    hear(&desk, &x11);
    assert_eq!(to.drags(), ["DataOffer", "Enter", "Leave"]);
    button(&desk, false);
    assert_eq!(to.drags(), [""; 0]);
}

#[test]
fn x11_apps_give_to_each_other_by_themselves() {
    let desk = Desk::start(&["640x480"]);
    let x11 = Xdnd::new(&desk);
    let other = Xdnd::at(&desk, "other", 220, true);
    let _wayland = Side::new(&desk, "to", 430., GREEN);
    x11.lifts(&desk);
    point(&desk, (300., 200.));
    assert_eq!(x11.below(), Some(other.window));
    point(&desk, (530., 200.));
    let between = x11.below();
    assert!(between.is_some_and(|below| ![x11.window, other.window].contains(&below)), "{between:?}");
    point(&desk, (300., 200.));
    assert_eq!(x11.below(), Some(other.window));
    assert_eq!(x11.comes(&["UTF8_STRING"]), other.window);
    assert_eq!(other.told("XdndEnter")[0], x11.window);
    button(&desk, false);
    let release = |event| matches!(event, Event::ButtonRelease(_)).then_some(());
    x11.next("the button is let go", release);
    assert_eq!(x11.below(), Some(other.window), "it looks once more");
    x11.says(other.window, "XdndDrop", [x11.window, 0, DROPPED, 0, 0]);
    assert_eq!(other.told("XdndDrop")[2], DROPPED);

    // A target that closes below the hand does not hide what is beside it.
    x11.lifts(&desk);
    point(&desk, (300., 200.));
    assert_eq!(x11.below(), Some(other.window));
    other.app.connection.destroy_window(other.window).unwrap();
    hear(&desk, &other);
    point(&desk, (530., 200.));
    x11.enters(&desk, &["UTF8_STRING"]);
}

#[test]
fn a_target_that_only_moves_takes_nothing_that_can_only_be_copied() {
    let desk = Desk::start(&["640x480"]);
    let x11 = Xdnd::new(&desk);
    let mut to = Side::new(&desk, "to", 300., GREEN);
    x11.lifts(&desk);
    point(&desk, RIGHT);
    let below = x11.enters(&desk, &["UTF8_STRING"]);
    let offer = to.offer();
    offer.accept(0, Some(TEXT.into()));
    offer.set_actions(DndAction::Move, DndAction::Move);
    to.app.sync();
    assert!(!x11.moves(below, COPY).0);
    x11.moves(below, MOVE);
    assert_eq!(x11.status(), x11.takes_it(MOVE));
    assert!(!x11.moves(below, COPY).0, "it cannot be moved any more");
}

/// The app that drags hears of the drop last, and its data is asked for until then.
#[test]
fn a_target_can_ask_and_be_done_before_the_x11_app_has_dropped() {
    let desk = Desk::start(&["640x480"]);
    let x11 = Xdnd::new(&desk);
    let mut to = Side::new(&desk, "to", 300., GREEN);
    x11.lifts(&desk);
    point(&desk, RIGHT);
    let below = x11.enters(&desk, &["UTF8_STRING"]);
    let offer = to.takes(DndAction::Copy);
    button(&desk, false);
    let (mut out, into) = pipe().unwrap();
    offer.receive(TEXT.into(), into.as_fd());
    drop(into);
    offer.finish();
    to.app.sync();
    x11.says(below, "XdndDrop", [x11.window, 0, DROPPED, 0, 0]);
    let asked = x11.asked();
    x11.answers(&asked, b"given");
    let mut content = Vec::new();
    out.read_to_end(&mut content).unwrap();
    assert_eq!(content, b"given");
    assert_eq!(x11.told("XdndFinished"), [below, 1, x11.app.atom(COPY), 0, 0]);
}

#[test]
fn what_is_asked_of_a_drag_waits_for_no_xwayland() {
    let desk = Desk::start(&["640x480"]);
    let x11 = Xdnd::new(&desk);
    let mut to = Side::new(&desk, "to", 300., GREEN);
    x11.lifts(&desk);
    point(&desk, RIGHT);
    let below = x11.enters(&desk, &["image/png"]);
    let offer = to.offer();
    offer.accept(0, Some("image/png".into()));
    offer.set_actions(DndAction::Copy, DndAction::Copy);
    to.app.sync();
    button(&desk, false);
    x11.says(below, "XdndDrop", [x11.window, 0, DROPPED, 0, 0]);
    desk.settle();
    let process = xwayland(&desk).unwrap();
    signal(process, Signal::STOP);
    let (_out, into) = pipe().unwrap();
    offer.receive("image/png".into(), into.as_fd());
    to.app.sync();
    signal(process, Signal::CONT);
    assert_eq!(x11.asked().target, x11.app.atom("image/png"));
    assert_eq!(xwayland(&desk), Some(process));
}

#[test]
fn what_is_dragged_over_an_x11_window_waits_for_no_xwayland() {
    let desk = Desk::start(&["640x480"]);
    let x11 = Xdnd::at(&desk, "x11", 420, true);
    let mut drawn = Drawn::open(&desk);
    let mut from = Side::new(&desk, "from", 0., GREEN);
    point(&desk, (100., 150.));
    button(&desk, true);
    let hand = from.app.pointer.clone();
    from.lifts(&hand);
    x11.app.events();
    let server = xwayland(&desk).unwrap();
    signal(server, Signal::STOP);
    drawn.goes_on(&desk, server, "something is dragged over a window", || point(&desk, (520., 150.)));
    signal(server, Signal::CONT);
    let enter = x11.told("XdndEnter");
    assert!(enter[2..].contains(&x11.app.atom("UTF8_STRING")), "{enter:?}");
    assert_eq!(x11.told("XdndPosition")[2], 520 << 16 | 150);
    button(&desk, false);
}

#[test]
fn a_finger_drags_out_of_an_x11_app_too() {
    let desk = Desk::start(&["640x480"]);
    let x11 = Xdnd::new(&desk);
    let mut to = Side::new(&desk, "to", 300., GREEN);
    desk.touch(Touch::Down { finger: 3, x: LEFT.0, y: LEFT.1 });
    desk.settle();
    x11.begins(&desk);
    desk.touch(Touch::Move { finger: 3, x: RIGHT.0, y: RIGHT.1 });
    desk.settle();
    x11.enters(&desk, &["UTF8_STRING"]);
    to.takes(DndAction::Copy);
    desk.touch(Touch::Up { finger: 3 });
    assert_eq!(to.drags(), ["DataOffer", "Enter", "Drop", "Leave"]);
}

#[test]
fn the_picture_that_an_x11_app_drags_hangs_from_the_pointer() {
    let desk = Desk::start(&["640x480"]);
    let x11 = Xdnd::new(&desk);
    x11.lifts(&desk);
    let place = (LEFT.0 as i16 - 10, LEFT.1 as i16 - 30, 40, 40);
    let picture = x11.app.window("picture", place, RED);
    let bare = ChangeWindowAttributesAux::new().override_redirect(1);
    x11.app.connection.change_window_attributes(picture, &bare).unwrap();
    x11.app.atoms(picture, "_NET_WM_WINDOW_TYPE", &["_NET_WM_WINDOW_TYPE_DND"]);
    x11.app.show(picture);
    let is_there = |(x, y): (f64, f64)| {
        desk.advance(ms(500));
        desk.frame();
        desk.capture(1).bounds(rgba(RED)) == Some([x - 10., y - 30., 40., 40.])
    };
    let begin = Instant::now();
    while !is_there(LEFT) {
        assert!(begin.elapsed().as_secs() < 30, "it is not there");
        desk.settle();
    }
    // Its app has not moved it.
    point(&desk, (400., 300.));
    assert!(is_there((400., 300.)));
    x11.app.connection.destroy_window(picture).unwrap();
    hear(&desk, &x11);
    assert!(is_there((400., 300.)), "its app lets go of it early");
    button(&desk, false);
    desk.advance(ms(1000));
    desk.frame();
    desk.advance(ms(1000));
    desk.frame();
    assert_eq!(desk.capture(1).bounds(rgba(RED)), None);
}

#[test]
fn an_x11_app_takes_what_a_wayland_app_drags() {
    let desk = Desk::start(&["640x480"]);
    let x11 = Xdnd::at(&desk, "x11", 300, true);
    let mut from = Side::new(&desk, "from", 0., GREEN);
    point(&desk, LEFT);
    button(&desk, true);
    let hand = from.app.pointer.clone();
    let held = from.lifts(&hand);
    x11.app.events();
    point(&desk, RIGHT);
    let enter = x11.told("XdndEnter");
    assert!(enter[2..].contains(&x11.app.atom("UTF8_STRING")), "{enter:?}");
    let position = x11.told("XdndPosition");
    assert_eq!((position[2], position[4]), (400 << 16 | 200, x11.app.atom(COPY)));
    x11.accepts(enter[0], COPY);
    hear(&desk, &x11);
    let told = from.told(&held);
    assert!(has(&told, TEXT) && has(&told, "Copy"), "{told:?}");

    key(&desk, SHIFT, true);
    assert_eq!(x11.told("XdndPosition")[4], x11.app.atom(MOVE), "it is asked for what the keys say");
    x11.accepts(enter[0], MOVE);
    hear(&desk, &x11);
    assert!(has(&from.told(&held), "Move"));
    button(&desk, false);
    let time = x11.told("XdndDrop")[2];
    key(&desk, SHIFT, false);
    assert!(has(&from.told(&held), "DndDropPerformed"));
    let (selection, target, into) = ("XdndSelection", "UTF8_STRING", "GIVEN");
    let [selection, target, into] = [selection, target, into].map(|name| x11.app.atom(name));
    x11.app.connection.convert_selection(x11.window, selection, target, into, time).unwrap();
    x11.app.sync();
    let begin = Instant::now();
    while x11.app.property_text(x11.window, "GIVEN") != "given" {
        assert!(begin.elapsed().as_secs() < 30, "it gets nothing");
        from.app.sync();
        sleep(ms(1));
    }
    assert!(!has(&from.told(&held), "DndFinished"));
    x11.says(enter[0], "XdndFinished", [x11.window, 1, x11.app.atom(MOVE), 0, 0]);
    hear(&desk, &x11);
    assert_eq!(from.told(&held), ["DndFinished"]);
}

#[test]
fn an_x11_app_hears_in_its_own_points_where_a_drag_is() {
    let desk = Desk::start(&["1280x960*2"]);
    let x11 = Xdnd::at(&desk, "x11", 300, true);
    let mut from = Side::new(&desk, "from", 0., GREEN);
    point(&desk, LEFT);
    button(&desk, true);
    let hand = from.app.pointer.clone();
    from.lifts(&hand);
    x11.app.events();
    point(&desk, (225., 75.));
    assert_eq!(x11.told("XdndPosition")[2], 450 << 16 | 150);
}

#[test]
fn an_x11_app_that_takes_nothing_or_fails_gives_it_back() {
    let desk = Desk::start(&["640x480"]);
    let x11 = Xdnd::at(&desk, "x11", 300, true);
    let mut from = Side::new(&desk, "from", 0., GREEN);
    let hand = from.app.pointer.clone();
    let over = |from: &mut Side| {
        point(&desk, LEFT);
        button(&desk, true);
        let held = from.lifts(&hand);
        x11.app.events();
        point(&desk, RIGHT);
        (held, x11.told("XdndEnter")[0])
    };
    // It refuses.
    let (held, source) = over(&mut from);
    x11.says(source, "XdndStatus", [x11.window, 0, 0, 0, 0]);
    hear(&desk, &x11);
    button(&desk, false);
    x11.told("XdndLeave");
    let told = from.told(&held);
    assert!(has(&told, "Cancelled") && !has(&told, "DndDropPerformed"), "{told:?}");
    // It could not take it after all.
    let (held, source) = over(&mut from);
    x11.accepts(source, COPY);
    hear(&desk, &x11);
    button(&desk, false);
    x11.told("XdndDrop");
    x11.says(source, "XdndFinished", [x11.window, 0, 0, 0, 0]);
    hear(&desk, &x11);
    let told = from.told(&held);
    assert!(has(&told, "Cancelled") && !has(&told, "DndFinished"), "{told:?}");
    // Its window closes before it has said how it went.
    let (held, source) = over(&mut from);
    x11.accepts(source, COPY);
    hear(&desk, &x11);
    button(&desk, false);
    x11.told("XdndDrop");
    x11.app.connection.destroy_window(x11.window).unwrap();
    hear(&desk, &x11);
    let told = from.told(&held);
    assert!(has(&told, "Cancelled") && !has(&told, "DndFinished"), "{told:?}");
}

#[test]
fn an_x11_app_that_never_says_how_a_drop_went_is_given_up() {
    let desk = Desk::start(&["640x480"]);
    let x11 = Xdnd::at(&desk, "x11", 300, true);
    let mut from = Side::new(&desk, "from", 0., GREEN);
    let hand = from.app.pointer.clone();
    point(&desk, LEFT);
    button(&desk, true);
    let held = from.lifts(&hand);
    x11.app.events();
    point(&desk, RIGHT);
    let source = x11.told("XdndEnter")[0];
    x11.accepts(source, COPY);
    hear(&desk, &x11);
    button(&desk, false);
    let time = x11.told("XdndDrop")[2];
    // That it closes its window by that says nothing.
    x11.app.connection.unmap_window(x11.window).unwrap();
    hear(&desk, &x11);
    desk.advance(ms(9000));
    assert!(!has(&from.told(&held), "Cancelled"));
    desk.advance(ms(2000));
    assert!(has(&from.told(&held), "Cancelled"));
    // What it asks for then it does not get.
    let [selection, target, into] = ["XdndSelection", "UTF8_STRING", "GIVEN"].map(|name| x11.app.atom(name));
    x11.app.connection.convert_selection(x11.window, selection, target, into, time).unwrap();
    hear(&desk, &x11);
    assert!(from.told(&held).is_empty());
}

#[test]
fn an_x11_app_that_answers_has_the_time_it_needs_for_a_drop() {
    let desk = Desk::start(&["640x480"]);
    let x11 = Xdnd::at(&desk, "x11", 300, true);
    x11.app.atoms(x11.window, "WM_PROTOCOLS", &["_NET_WM_PING"]);
    let mut from = Side::new(&desk, "from", 0., GREEN);
    let hand = from.app.pointer.clone();
    point(&desk, LEFT);
    button(&desk, true);
    let held = from.lifts(&hand);
    x11.app.events();
    point(&desk, RIGHT);
    let source = x11.told("XdndEnter")[0];
    x11.accepts(source, COPY);
    hear(&desk, &x11);
    button(&desk, false);
    x11.told("XdndDrop");
    for _ in 0..4 {
        x11.is_alive(&desk);
        desk.advance(ms(10_000));
        assert!(!has(&from.told(&held), "Cancelled"));
    }
    desk.advance(ms(10_000));
    assert!(has(&from.told(&held), "Cancelled"), "it has not answered the last time");
}

#[test]
fn a_drag_ends_with_the_x11_apps() {
    let desk = Desk::start(&["640x480"]);
    let x11 = Xdnd::new(&desk);
    let mut to = Side::new(&desk, "to", 300., GREEN);
    x11.lifts(&desk);
    point(&desk, RIGHT);
    x11.enters(&desk, &["UTF8_STRING"]);
    to.takes(DndAction::Copy);
    signal(xwayland(&desk).unwrap(), Signal::KILL);
    let mut told = to.drags();
    let begin = Instant::now();
    while !told.iter().any(|event| event == "Leave") {
        assert!(begin.elapsed().as_secs() < 30, "{told:?}");
        sleep(ms(5));
        told.extend(to.drags());
    }
    button(&desk, false);
    assert!(!to.drags().iter().any(|event| event == "Drop"));
}

#[test]
fn an_offer_of_a_drag_before_does_not_give_what_the_next_one_has() {
    let desk = Desk::start(&["640x480"]);
    let x11 = Xdnd::new(&desk);
    let other = Xdnd::at(&desk, "other", 220, true);
    let mut to = Side::new(&desk, "to", 430., GREEN);
    x11.lifts(&desk);
    point(&desk, (530., 200.));
    let below = x11.enters(&desk, &["UTF8_STRING"]);
    let old = to.takes(DndAction::Copy);
    button(&desk, false);
    x11.says(below, "XdndDrop", [x11.window, 0, DROPPED, 0, 0]);
    hear(&desk, &x11);
    other.begins(&desk);
    let (mut out, into) = pipe().unwrap();
    old.receive(TEXT.into(), into.as_fd());
    drop(into);
    to.app.sync();
    desk.settle();
    let asked = other.app.events();
    assert!(!asked.iter().any(|event| matches!(event, Event::SelectionRequest(_))), "{asked:?}");
    let mut content = Vec::new();
    out.read_to_end(&mut content).unwrap();
    assert_eq!(content, b"");
}
