//! What is copied in an X11 app and pasted in a Wayland app, and the other way.

use std::{
    io::{Read, pipe},
    os::fd::{AsFd, OwnedFd},
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    sync::mpsc::channel,
    thread::{scope, sleep, spawn},
    time::Instant,
};

use dwerg_test::Desk;
use rustix::{
    fs::{OFlags, fcntl_setfl},
    process::Signal,
};
use wayland_client::{
    Proxy,
    protocol::{wl_data_device::WlDataDevice, wl_data_device_manager::WlDataDeviceManager},
};
use wayland_protocols::wp::primary_selection::zv1::client::zwp_primary_selection_device_manager_v1::ZwpPrimarySelectionDeviceManagerV1;
use x11rb::{
    CURRENT_TIME, NONE,
    connection::Connection as _,
    protocol::{
        Event,
        xproto::{
            AtomEnum, ChangeWindowAttributesAux, ConnectionExt as _, CreateWindowAux, EventMask, PropMode, Property,
            SELECTION_NOTIFY_EVENT, SelectionNotifyEvent, SelectionRequestEvent, WindowClass,
        },
    },
    wrapper::ConnectionExt as _,
};

use super::{
    at,
    client::{X11App, x11_app},
    faults::{signal, xwayland},
    open,
    stall::Drawn,
};
use crate::{
    protocols::{
        clipboard::{TEXT, offered, source, with_clipboard},
        paste::Picker,
    },
    windows::{
        BLUE, GREEN, app, click,
        client::{App, Made},
        ms, window_at,
    },
};

/// More than fits into one part or into a pipe.
const LARGE: usize = 1_000_000;
const PART: usize = 60_000;

fn large() -> Vec<u8> {
    (0..LARGE).map(|at| (at % 251) as u8).collect()
}

/// An X11 app with a window at the right that has the keyboard, and a window in it for what it pastes.
fn with_window(desk: &Desk) -> (X11App, u32) {
    let app = x11_app(desk);
    let window = app.window("x11", (0, 0, 100, 100), GREEN);
    app.configure(window, &at(300, 100));
    open(desk, &app, window, "x11");
    click(desk, 350., 150.);
    desk.settle();
    (app, window)
}

/// A Wayland app at the left that has the keyboard, which one that opens after a click elsewhere has not.
fn clicked(desk: &Desk, name: &str) -> (App, WlDataDeviceManager, WlDataDevice) {
    let (mut app, manager, device) = with_clipboard(desk, name, 0.);
    click(desk, 50., 150.);
    desk.settle();
    app.sync();
    (app, manager, device)
}

impl X11App {
    /// The next event that is one of these.
    fn next<T>(&self, what: &str, mut of: impl FnMut(Event) -> Option<T>) -> T {
        let begin = Instant::now();
        loop {
            while let Some(event) = self.connection.poll_for_event().unwrap() {
                if let Some(found) = of(event) {
                    return found;
                }
            }
            assert!(begin.elapsed().as_secs() < 30, "never so: {what}");
            sleep(ms(1));
        }
    }

    /// A window that nobody sees, in another one, so that the window manager was not told of it.
    fn hidden(&self, inside: u32) -> u32 {
        let window = self.connection.generate_id().unwrap();
        let events = CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE);
        let class = WindowClass::INPUT_OUTPUT;
        self.connection.create_window(0, window, inside, 0, 0, 1, 1, 0, class, 0, &events).unwrap();
        window
    }

    /// Asks for what is copied, and returns whether there is an answer in the window's property.
    fn asks(&self, window: u32, of: &str, target: &str) -> bool {
        let (of, target, into) = (self.atom(of), self.atom(target), self.atom("PASTED"));
        self.connection.convert_selection(window, of, target, into, CURRENT_TIME).unwrap();
        self.connection.flush().unwrap();
        let answer = self.next("an answer", |event| match event {
            Event::SelectionNotify(answer) if answer.requestor == window => Some(answer.property),
            _ => None,
        });
        answer != NONE
    }

    /// The type of the answer with what is in it. None when it is refused.
    fn answer(&self, window: u32, of: &str, target: &str) -> Option<(u32, Vec<u8>)> {
        self.asks(window, of, target).then(|| self.taken(window))
    }

    fn taken(&self, window: u32) -> (u32, Vec<u8>) {
        let into = self.atom("PASTED");
        let all = self.connection.get_property(true, window, into, AtomEnum::ANY, 0, u32::MAX / 4).unwrap();
        let all = all.reply().unwrap();
        (all.type_, all.value)
    }

    fn paste(&self, window: u32, of: &str, target: &str) -> Option<Vec<u8>> {
        let (kind, mut content) = self.answer(window, of, target)?;
        if kind != self.atom("INCR") {
            return Some(content);
        }
        let into = self.atom("PASTED");
        content.clear();
        loop {
            self.next("another part", |event| match event {
                Event::PropertyNotify(it) => {
                    (it.window == window && it.atom == into && it.state == Property::NEW_VALUE).then_some(())
                }
                _ => None,
            });
            let part = self.taken(window).1;
            if part.is_empty() {
                return Some(content);
            }
            content.extend(part);
        }
    }

    fn targets(&self, window: u32) -> Option<Vec<String>> {
        let (_, atoms) = self.answer(window, "CLIPBOARD", "TARGETS")?;
        let atoms = atoms.as_chunks::<4>().0.iter().map(|atom| u32::from_ne_bytes(*atom));
        let name = |atom| self.connection.get_atom_name(atom).unwrap().reply().unwrap().name;
        Some(atoms.map(|atom| String::from_utf8(name(atom)).unwrap()).collect())
    }

    fn copy(&self, window: u32, of: &str) {
        self.connection.set_selection_owner(window, self.atom(of), CURRENT_TIME).unwrap();
        self.connection.flush().unwrap();
    }

    /// Answers whoever asks for what it copied, until that is enough.
    fn serve(&self, targets: &[u32], content: &[u8], enough: &AtomicBool) {
        let (list, incr) = (self.atom("TARGETS"), self.atom("INCR"));
        let mut sends: Option<(SelectionRequestEvent, usize)> = None;
        let begin = Instant::now();
        while !enough.load(Ordering::Relaxed) {
            // Whoever waits for this one has failed.
            assert!(begin.elapsed().as_secs() < 60, "never enough");
            let Some(event) = self.connection.poll_for_event().unwrap() else {
                sleep(ms(1));
                continue;
            };
            match event {
                Event::SelectionRequest(asked) => {
                    let (to, into) = (asked.requestor, asked.property);
                    if asked.target == list {
                        self.connection
                            .change_property32(PropMode::REPLACE, to, into, AtomEnum::ATOM, targets)
                            .unwrap();
                    } else if content.len() <= PART {
                        self.connection.change_property8(PropMode::REPLACE, to, into, asked.target, content).unwrap();
                    } else {
                        let events = ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE);
                        self.connection.change_window_attributes(to, &events).unwrap();
                        self.connection.change_property32(PropMode::REPLACE, to, into, incr, &[1]).unwrap();
                        sends = Some((asked, 0));
                    }
                    self.connection.send_event(false, to, EventMask::NO_EVENT, answer_to(&asked)).unwrap();
                }
                Event::PropertyNotify(it) if it.state == Property::DELETE => {
                    let Some((asked, at)) = &mut sends else { continue };
                    let part = &content[*at..content.len().min(*at + PART)];
                    let (to, into) = (asked.requestor, asked.property);
                    self.connection.change_property8(PropMode::REPLACE, to, into, asked.target, part).unwrap();
                    *at += part.len();
                    if part.is_empty() {
                        sends = None;
                    }
                }
                _ => {}
            }
            self.connection.flush().unwrap();
        }
    }
}

fn answer_to(asked: &SelectionRequestEvent) -> SelectionNotifyEvent {
    SelectionNotifyEvent {
        response_type: SELECTION_NOTIFY_EVENT,
        sequence: 0,
        time: asked.time,
        requestor: asked.requestor,
        selection: asked.selection,
        target: asked.target,
        property: asked.property,
    }
}

/// Does something while a Wayland app answers for what it copied.
fn with_owner<T: Send>(owner: &mut App, work: impl FnOnce() -> T + Send) -> T {
    scope(|scope| {
        let done = scope.spawn(work);
        while !done.is_finished() {
            owner.sync();
            sleep(ms(1));
        }
        done.join().unwrap()
    })
}

/// Waits until a Wayland app is told of something to paste, or of nothing.
fn told(app: &mut App, what: &str, mut so: impl FnMut(&App) -> bool) {
    let begin = Instant::now();
    while !so(app) {
        assert!(begin.elapsed().as_secs() < 30, "never so: {what}");
        app.sync();
        sleep(ms(1));
    }
}

/// Reads a pipe that is handed in to its end.
fn read(app: &mut App, receive: impl FnOnce(&OwnedFd)) -> Vec<u8> {
    let (mut out, into) = pipe().unwrap();
    let into = OwnedFd::from(into);
    receive(&into);
    drop(into);
    app.sync();
    let mut content = Vec::new();
    out.read_to_end(&mut content).unwrap();
    content
}

#[test]
fn what_a_wayland_app_copied_is_pasted_in_an_x11_app() {
    let desk = Desk::start(&["640x480"]);
    let (mut first, manager, device) = with_clipboard(&desk, "first", 0.);
    let copied = source(&mut first, &manager, &[TEXT, "image/png"], b"one");
    device.set_selection(Some(&copied), 0);
    first.sync();
    // Xwayland starts only now.
    let (x11, window) = with_window(&desk);
    let own = x11.hidden(window);
    let targets = x11.targets(own).unwrap();
    assert!(["UTF8_STRING", "image/png"].iter().all(|name| targets.iter().any(|of| of == name)), "{targets:?}");
    assert_eq!(with_owner(&mut first, || x11.paste(own, "CLIPBOARD", "UTF8_STRING")), Some(b"one".into()));
    assert_eq!(x11.paste(own, "CLIPBOARD", "text/html"), None, "nobody offered that");

    click(&desk, 50., 150.);
    let copied = source(&mut first, &manager, &["image/png"], &large());
    device.set_selection(Some(&copied), 0);
    first.sync();
    click(&desk, 350., 150.);
    desk.settle();
    let pasted = with_owner(&mut first, || x11.paste(own, "CLIPBOARD", "image/png"));
    assert!(pasted == Some(large()));

    // It takes that away again, as it does when it ends.
    copied.destroy();
    first.sync();
    desk.settle();
    assert_eq!(x11.targets(own), None);

    // It can do so before X11 has heard of what it copied.
    click(&desk, 50., 150.);
    let copied = source(&mut first, &manager, &["image/png"], b"");
    device.set_selection(Some(&copied), 0);
    copied.destroy();
    first.sync();
    click(&desk, 350., 150.);
    desk.settle();
    let owner = x11.connection.get_selection_owner(x11.atom("CLIPBOARD")).unwrap().reply().unwrap().owner;
    assert_eq!(owner, NONE);
}

#[test]
fn what_an_x11_app_copied_is_pasted_in_a_wayland_app() {
    let desk = Desk::start(&["640x480"]);
    let (x11, window) = with_window(&desk);
    let (mut second, _, device) = clicked(&desk, "second");
    let targets = ["TARGETS", "UTF8_STRING", TEXT, "image/png"].map(|name| x11.atom(name));
    let mut before = None;
    for content in [b"one".to_vec(), large()] {
        let enough = AtomicBool::new(false);
        // It has not the keyboard, as a tool in a terminal has not.
        x11.copy(window, "CLIPBOARD");
        let pasted = scope(|scope| {
            scope.spawn(|| x11.serve(&targets, &content, &enough));
            told(&mut second, "it is offered", |app| offered(app, &device).is_some_and(|types| types.len() == 2));
            assert_eq!(offered(&second, &device), Some(vec![TEXT.into(), "image/png".into()]), "each once");
            let Some(Made::Offer(offer)) = second.made(&device).pop() else { panic!() };
            let pasted = read(&mut second, |pipe| offer.receive("image/png".into(), pipe.as_fd()));
            let old = before
                .replace(offer)
                .map(|old| read(&mut second, |pipe| old.receive("image/png".into(), pipe.as_fd())));
            enough.store(true, Ordering::Relaxed);
            assert!(old.is_none_or(|old| old.is_empty()), "that is not there any more");
            pasted
        });
        assert!(pasted == content, "{} of {}", pasted.len(), content.len());
        // It copies something else, and does not say what.
        x11.copy(window, "CLIPBOARD");
        x11.sync();
        desk.settle();
        let last = before.as_ref().unwrap();
        assert_eq!(read(&mut second, |pipe| last.receive("image/png".into(), pipe.as_fd())), b"");
        x11.connection.set_selection_owner(NONE, x11.atom("CLIPBOARD"), CURRENT_TIME).unwrap();
        x11.sync();
        told(&mut second, "it is gone", |app| offered(app, &device).is_none());
    }
}

#[test]
fn a_paste_from_an_x11_app_waits_for_no_xwayland() {
    let desk = Desk::start(&["640x480"]);
    let (x11, window) = with_window(&desk);
    let mut drawn = Drawn::open(&desk);
    let (mut second, _, device) = clicked(&desk, "second");
    let enough = AtomicBool::new(false);
    x11.copy(window, "CLIPBOARD");
    let kinds = [x11.atom("image/png")];
    let pasted = scope(|scope| {
        scope.spawn(|| x11.serve(&kinds, b"one", &enough));
        told(&mut second, "it is offered", |app| offered(app, &device).is_some());
        let Some(Made::Offer(offer)) = second.made(&device).pop() else { panic!() };
        let server = xwayland(&desk).unwrap();
        let (mut out, into) = pipe().unwrap();
        signal(server, Signal::STOP);
        drawn.goes_on(&desk, server, "something is pasted", || {
            offer.receive("image/png".into(), into.as_fd());
            drop(into);
            second.sync();
        });
        signal(server, Signal::CONT);
        let mut content = Vec::new();
        out.read_to_end(&mut content).unwrap();
        enough.store(true, Ordering::Relaxed);
        content
    });
    assert_eq!(pasted, b"one");
}

/// Nothing on the desktop waits for it, so nothing else would notice.
#[test]
fn what_waits_for_an_xwayland_that_never_answers_ends_with_it() {
    for is_killed in [true, false] {
        let desk = Desk::start(&["640x480"]);
        let mut picker = Picker::new(&desk);
        let (x11, window) = with_window(&desk);
        let (mut second, _, device) = clicked(&desk, "second");
        x11.copy(window, "CLIPBOARD");
        let (kinds, enough) = ([x11.atom("image/png")], AtomicBool::new(false));
        scope(|scope| {
            scope.spawn(|| x11.serve(&kinds, b"one", &enough));
            told(&mut second, "it is offered", |app| offered(app, &device).is_some());
            enough.store(true, Ordering::Relaxed);
        });
        let Some(Made::Offer(offer)) = second.made(&device).pop() else { panic!() };
        let server = xwayland(&desk).unwrap();
        signal(server, Signal::STOP);
        let (mut out, into) = pipe().unwrap();
        offer.receive("image/png".into(), into.as_fd());
        drop(into);
        second.sync();
        click(&desk, 350., 150.);
        picker.open(&desk);
        picker.asks("é");
        picker.asks("a");
        assert_eq!(picker.answers(), [""; 0], "nobody knows yet");
        if is_killed {
            signal(server, Signal::KILL);
        }
        let (ends, ended) = channel();
        spawn(move || {
            let mut content = Vec::new();
            ends.send(out.read_to_end(&mut content).map(|_| content)).ok();
        });
        let pasted = ended.recv_timeout(ms(25_000)).expect("the paste has no end");
        assert_eq!(pasted.unwrap(), b"");
        let mut answers = Vec::new();
        desk.until("the popup hears of both texts", |_| {
            answers.extend(picker.answers());
            answers.len() == 2
        });
        assert_eq!(answers, ["Committed { way: Value(NotDelivered) }"; 2]);
        desk.until("it has ended", |_| xwayland(&desk) != Some(server));
        x11_app(&desk).sync();
    }
}

/// It puts all of it into one property, and the next thing over it before that is read.
#[test]
fn a_copy_that_changes_while_it_is_pasted_is_not_mixed_with_the_next_one() {
    let desk = Desk::start(&["640x480"]);
    let (x11, window) = with_window(&desk);
    let (mut second, _, device) = clicked(&desk, "second");
    x11.copy(window, "CLIPBOARD");
    let enough = AtomicBool::new(false);
    scope(|scope| {
        scope.spawn(|| x11.serve(&[x11.atom("image/png")], b"", &enough));
        told(&mut second, "it is offered", |app| offered(app, &device).is_some());
        enough.store(true, Ordering::Relaxed);
    });
    let Some(Made::Offer(offer)) = second.made(&device).pop() else { panic!() };
    let (mut out, into) = pipe().unwrap();
    offer.receive("image/png".into(), into.as_fd());
    drop(into);
    second.sync();
    let asked = x11.next("a question", |event| match event {
        Event::SelectionRequest(asked) => Some(asked),
        _ => None,
    });
    let (to, into) = (asked.requestor, asked.property);
    let put = |byte: u8| {
        let content = vec![byte; LARGE];
        x11.connection.change_property8(PropMode::REPLACE, to, into, asked.target, &content).unwrap();
    };
    put(1);
    x11.connection.send_event(false, to, EventMask::NO_EVENT, answer_to(&asked)).unwrap();
    x11.sync();
    desk.settle();
    put(2);
    x11.sync();
    desk.settle();
    let mut content = Vec::new();
    out.read_to_end(&mut content).unwrap();
    assert!(content.len() < LARGE && content.iter().all(|byte| *byte == 1), "{} bytes", content.len());
}

#[test]
fn an_old_offer_of_an_x11_copy_does_not_give_what_a_wayland_app_copied_since() {
    let desk = Desk::start(&["640x480"]);
    let (x11, window) = with_window(&desk);
    let (mut first, manager, own) = with_clipboard(&desk, "first", 0.);
    let (mut second, _, device) = with_clipboard(&desk, "second", 150.);
    click(&desk, 200., 150.);
    x11.copy(window, "CLIPBOARD");
    let enough = AtomicBool::new(false);
    scope(|scope| {
        scope.spawn(|| x11.serve(&[x11.atom("UTF8_STRING")], b"", &enough));
        told(&mut second, "it is offered", |app| offered(app, &device).is_some());
        enough.store(true, Ordering::Relaxed);
    });
    let Some(Made::Offer(old)) = second.made(&device).pop() else { panic!() };

    click(&desk, 50., 150.);
    desk.settle();
    first.sync();
    let copied = source(&mut first, &manager, &[TEXT], b"secret");
    own.set_selection(Some(&copied), 0);
    first.sync();
    // With an X11 app at the keyboard the window manager may read it.
    click(&desk, 350., 150.);
    desk.settle();
    assert_eq!(with_owner(&mut first, || x11.paste(window, "CLIPBOARD", "UTF8_STRING")), Some(b"secret".into()));
    let pasted = with_owner(&mut first, || read(&mut second, |pipe| old.receive(TEXT.into(), pipe.as_fd())));
    assert_eq!(pasted, b"");
}

#[test]
fn what_is_marked_goes_both_ways() {
    let desk = Desk::start(&["640x480"]);
    let mut first = app(&desk);
    window_at(&desk, &mut first, "first", (0., 100.), (100, 100), BLUE);
    let manager: ZwpPrimarySelectionDeviceManagerV1 = first.bind();
    let device = manager.get_device(&first.seat, &first.handle, ());
    let marked = manager.create_source(&first.handle, ());
    marked.offer(TEXT.into());
    first.heard.copied.push((marked.id(), b"marked".to_vec()));
    device.set_selection(Some(&marked), 0);
    first.sync();
    let (x11, window) = with_window(&desk);
    assert_eq!(with_owner(&mut first, || x11.paste(window, "PRIMARY", "UTF8_STRING")), Some(b"marked".into()));

    x11.copy(window, "PRIMARY");
    click(&desk, 50., 150.);
    let enough = AtomicBool::new(false);
    let pasted = scope(|scope| {
        scope.spawn(|| x11.serve(&[x11.atom("UTF8_STRING")], b"back", &enough));
        told(&mut first, "the first one has lost it", |app| app.last(&marked, "Cancelled").is_some());
        told(&mut first, "it is offered", |app| matches!(app.made(&device).last(), Some(Made::Primary(_))));
        let Some(Made::Primary(offer)) = first.made(&device).pop() else { panic!() };
        let pasted = read(&mut first, |pipe| offer.receive(TEXT.into(), pipe.as_fd()));
        enough.store(true, Ordering::Relaxed);
        pasted
    });
    assert_eq!(pasted, b"back");
}

/// X11 would let any of them read a password that is copied from one Wayland app to another.
#[test]
fn an_x11_app_without_the_keyboard_cannot_read_what_a_wayland_app_copied() {
    let desk = Desk::start(&["640x480"]);
    let (x11, window) = with_window(&desk);
    let (mut first, manager, device) = clicked(&desk, "first");
    let copied = source(&mut first, &manager, &[TEXT], b"secret");
    device.set_selection(Some(&copied), 0);
    first.sync();
    desk.settle();
    assert_eq!(x11.targets(window), None);
    assert_eq!(x11.paste(window, "CLIPBOARD", "UTF8_STRING"), None);
    click(&desk, 350., 150.);
    desk.settle();
    assert_eq!(with_owner(&mut first, || x11.paste(window, "CLIPBOARD", "UTF8_STRING")), Some(b"secret".into()));
}

#[test]
fn what_x11_apps_copied_goes_with_them() {
    let desk = Desk::start(&["640x480"]);
    let (x11, window) = with_window(&desk);
    let (mut second, _, device) = clicked(&desk, "second");
    x11.copy(window, "CLIPBOARD");
    let enough = AtomicBool::new(false);
    scope(|scope| {
        scope.spawn(|| x11.serve(&[x11.atom("UTF8_STRING")], b"one", &enough));
        told(&mut second, "it is offered", |app| offered(app, &device).is_some());
        enough.store(true, Ordering::Relaxed);
    });
    signal(xwayland(&desk).unwrap(), Signal::KILL);
    told(&mut second, "it is gone", |app| offered(app, &device).is_none());
}

/// Names of types are the client's to choose: their number, their length and what is in them.
#[test]
fn an_x11_app_that_copies_types_without_an_end_stops_nobody() {
    let mut desk = Desk::start(&["640x480"]);
    let (x11, window) = with_window(&desk);
    let (mut second, _, device) = clicked(&desk, "second");
    let name = |bytes: &[u8]| x11.connection.intern_atom(false, bytes).unwrap();
    let odd = [&b"a\0b"[..], b"\xff\xfe", b"", &[b'x'; 10_000], b"last/one"].map(name);
    let odd = odd.map(|cookie| cookie.reply().unwrap().atom);
    let many: Vec<_> = (0..4096).map(|at| name(format!("application/x-{at}").as_bytes())).collect();
    let many: Vec<_> = many.into_iter().map(|cookie| cookie.reply().unwrap().atom).collect();
    let million: Vec<_> = many.iter().copied().cycle().take(1_000_000).collect();
    for (targets, most) in [(&odd[..], 2), (&many, 1000), (&million, 1000)] {
        x11.copy(window, "CLIPBOARD");
        let enough = AtomicBool::new(false);
        scope(|scope| {
            scope.spawn(|| x11.serve(targets, b"", &enough));
            told(&mut second, "it is offered", |app| offered(app, &device).is_some());
            enough.store(true, Ordering::Relaxed);
        });
        let types = offered(&second, &device).unwrap();
        assert!((1..=most).contains(&types.len()), "{} types", types.len());
        x11.connection.set_selection_owner(NONE, x11.atom("CLIPBOARD"), CURRENT_TIME).unwrap();
        x11.sync();
        told(&mut second, "it is gone", |app| offered(app, &device).is_none());
        // What it had others told in this second counts for the next.
        desk.advance(ms(1100));
    }
    assert!(desk.is_alive());
    assert!(super::number(&desk, "x11").is_some(), "the X11 apps are still there");
}

/// It asks for something endless and never takes the first part of it.
#[test]
fn an_x11_app_that_does_not_go_on_with_a_paste_costs_the_compositor_little() {
    let desk = Desk::start(&["640x480"]);
    let (mut first, manager, device) = with_clipboard(&desk, "first", 0.);
    let copied = source(&mut first, &manager, &["image/png"], &vec![7; 64 << 20]);
    device.set_selection(Some(&copied), 0);
    first.sync();
    let (x11, window) = with_window(&desk);
    desk.frame();
    let before = desk.memory();
    let (read, gone) = (AtomicUsize::new(0), AtomicBool::new(false));
    scope(|scope| {
        // It is stuck in its write until the window that pastes is gone.
        scope.spawn(|| {
            let begin = Instant::now();
            while !gone.load(Ordering::Relaxed) && begin.elapsed().as_secs() < 60 {
                first.sync();
            }
        });
        assert!(x11.asks(window, "CLIPBOARD", "image/png"));
        sleep(ms(1000));
        desk.settle();
        read.store((desk.memory() - before).max(0.) as usize, Ordering::Relaxed);
        x11.connection.destroy_window(window).unwrap();
        x11.sync();
        gone.store(true, Ordering::Relaxed);
    });
    let more = read.into_inner();
    assert!(more < 4, "{more} MB more");
}

/// It asks for more at once than is kept, and takes none of it.
#[test]
fn pastes_that_nobody_takes_do_not_stop_the_next_one() {
    let desk = Desk::start(&["640x480"]);
    let (mut first, manager, device) = with_clipboard(&desk, "first", 0.);
    // As little as still comes in parts.
    let content = vec![7; (1 << 16) + 1];
    let copied = source(&mut first, &manager, &["image/png"], &content);
    device.set_selection(Some(&copied), 0);
    first.sync();
    let (x11, window) = with_window(&desk);
    let (of, target, into) = (x11.atom("CLIPBOARD"), x11.atom("image/png"), x11.atom("PASTED"));
    for _ in 0..70 {
        x11.connection.convert_selection(x11.hidden(window), of, target, into, CURRENT_TIME).unwrap();
    }
    x11.sync();
    desk.settle();
    let own = x11.hidden(window);
    let pasted = with_owner(&mut first, || x11.paste(own, "CLIPBOARD", "image/png"));
    assert!(pasted == Some(content));
}

/// The window manager is told of new windows by the root window, which anybody can name as the one that pastes.
#[test]
fn a_paste_into_the_root_window_leaves_the_window_manager_at_work() {
    let desk = Desk::start(&["640x480"]);
    let (mut first, manager, device) = with_clipboard(&desk, "first", 0.);
    let copied = source(&mut first, &manager, &[TEXT], b"one");
    device.set_selection(Some(&copied), 0);
    first.sync();
    let (x11, _) = with_window(&desk);
    let (of, target, into) = (x11.atom("CLIPBOARD"), x11.atom("UTF8_STRING"), x11.atom("PASTED"));
    x11.connection.convert_selection(x11.root, of, target, into, CURRENT_TIME).unwrap();
    x11.sync();
    desk.settle();
    first.sync();
    desk.settle();
    let next = x11.window("next", (0, 0, 100, 100), BLUE);
    open(&desk, &x11, next, "next");
}

/// Every answer to one question brings another megabyte, and who asked reads none of it.
#[test]
fn an_x11_app_that_answers_over_and_over_costs_the_compositor_little() {
    let desk = Desk::start(&["640x480"]);
    let (x11, window) = with_window(&desk);
    let (mut second, _, device) = clicked(&desk, "second");
    x11.copy(window, "CLIPBOARD");
    let enough = AtomicBool::new(false);
    scope(|scope| {
        scope.spawn(|| x11.serve(&[x11.atom("image/png")], b"", &enough));
        told(&mut second, "it is offered", |app| offered(app, &device).is_some());
        enough.store(true, Ordering::Relaxed);
    });
    let Some(Made::Offer(offer)) = second.made(&device).pop() else { panic!() };
    let (_out, pipe) = pipe().unwrap();
    offer.receive("image/png".into(), pipe.as_fd());
    second.sync();
    let asked = x11.next("a question", |event| match event {
        Event::SelectionRequest(asked) => Some(asked),
        _ => None,
    });
    let before = desk.memory();
    for _ in 0..64 {
        let (to, into) = (asked.requestor, asked.property);
        x11.connection.change_property8(PropMode::REPLACE, to, into, asked.target, &large()).unwrap();
        x11.connection.send_event(false, to, EventMask::NO_EVENT, answer_to(&asked)).unwrap();
        x11.sync();
        desk.settle();
    }
    let more = desk.memory() - before;
    assert!(more < 8., "{more} MB more");
}

/// It has the same open pipe as the compositor, and with it a say in whether a write waits.
#[test]
fn a_wayland_app_that_does_not_read_what_it_pastes_stops_nobody() {
    let desk = Desk::start(&["640x480"]);
    let (x11, window) = with_window(&desk);
    let (mut second, _, device) = clicked(&desk, "second");
    x11.copy(window, "CLIPBOARD");
    let (mut out, into) = pipe().unwrap();
    let enough = AtomicBool::new(false);
    scope(|scope| {
        scope.spawn(|| x11.serve(&[x11.atom("image/png")], &large(), &enough));
        told(&mut second, "it is offered", |app| offered(app, &device).is_some());
        let Some(Made::Offer(offer)) = second.made(&device).pop() else { panic!() };
        offer.receive("image/png".into(), into.as_fd());
        second.sync();
        let begin = Instant::now();
        while begin.elapsed() < ms(500) {
            fcntl_setfl(&into, OFlags::empty()).unwrap();
            sleep(ms(1));
        }
        desk.report();
        enough.store(true, Ordering::Relaxed);
    });
    drop(into);
    // Nothing of a paste is left when the X11 apps are gone.
    signal(xwayland(&desk).unwrap(), Signal::KILL);
    let mut content = Vec::new();
    out.read_to_end(&mut content).unwrap();
    assert!(!content.is_empty() && large().starts_with(&content), "{} bytes", content.len());
}

#[test]
fn clipboard_history_restores_the_selection_before_ctrl_v_in_an_x11_app() {
    use crate::stage::{ENTER, Scene};
    use dwerg_comp::control::Command;

    let stage = Scene { outputs: &["1024x768"], windows: &[], ..Scene::default() }.open();
    let desk = &stage.desk;
    let (mut owner, manager, device) = clicked(desk, "first");
    let copy = source(&mut owner, &manager, &[TEXT], b"from history");
    device.set_selection(Some(&copy), 0);
    desk.until("the shell reads the copy", |_| {
        owner.sync();
        owner.last(&copy, "Send").is_some()
    });
    drop(owner);
    let (x11, window) = with_window(desk);
    let own = x11.hidden(window);
    desk.control(&Command::Toggle { name: "clipboard".into() });
    let open = |report: &dwerg_test::Report| report.surfaces.iter().any(|s| s.name == "clipboard" && s.open);
    stage.rest(open);
    x11.events();
    stage.press(ENTER);
    stage.rest(|r| !open(r));
    let presses: Vec<_> = x11
        .events()
        .into_iter()
        .filter_map(|event| match event {
            Event::KeyPress(key) => Some((key.detail, u16::from(key.state))),
            _ => None,
        })
        .collect();
    assert_eq!(presses, [(47 + 8, 4)], "Ctrl+V");
    assert_eq!(x11.paste(own, "CLIPBOARD", "UTF8_STRING"), Some(b"from history".into()));
}
