//! What a reader gets over PipeWire of a display or a window that is cast.

mod bus;
mod reader;

use std::{
    os::unix::net::UnixStream,
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};

use dwerg_comp::control::{Client, Command};
use dwerg_portal::cast::{Cast, Event, Known, Node, Pointer, Wish};
use dwerg_protocol::client::dwerg_desktop_v1::{Answer, DwergDesktopV1};
use dwerg_test::{Desk, Image};
use wayland_client::Connection;

use crate::protocols::cursor::{once, with_pointer};
use crate::windows::{
    BLUE, GREEN, RED, app,
    client::{App, Window},
    rgba, shell, window_at,
};
use reader::{Picture, PipeWire, Reader};

/// The shell, and the user before it.
struct User {
    app: App,
    desktop: DwergDesktopV1,
}

/// What the user chooses, by its number.
#[derive(Clone, Copy)]
enum Choice {
    Display(u32),
    Window(u32),
}

/// The number that an event says of this.
fn number(event: &str, name: &str) -> u32 {
    let after = event.split(&format!("{name}: ")).nth(1).unwrap();
    after.split([',', ' ', '}']).next().unwrap().parse().unwrap()
}

impl User {
    fn new(desk: &Desk) -> Self {
        let mut app = shell(desk);
        let desktop = app.shell.as_ref().unwrap().get_desktop(&app.handle, ());
        app.sync();
        Self { app, desktop }
    }

    /// The event of this name that comes next.
    fn hears(&mut self, name: &str) -> String {
        let begun = Instant::now();
        loop {
            self.app.sync();
            if let Some(event) = self.app.last(&self.desktop, name).map(ToOwned::to_owned) {
                self.app.forget();
                return event;
            }
            assert!(begun.elapsed() < Duration::from_secs(20), "no {name}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn has_heard(&mut self, name: &str) -> bool {
        self.app.sync();
        self.app.last(&self.desktop, name).is_some()
    }

    fn choose(&mut self, serial: u32, choices: &[Choice]) {
        for choice in choices {
            match *choice {
                Choice::Display(output) => self.desktop.choose_display(serial, output),
                Choice::Window(window) => self.desktop.choose_window(serial, window),
            }
        }
        self.app.sync();
    }

    /// Answers the next question.
    fn answers(&mut self, choices: &[Choice], answer: Answer) {
        let serial = number(&self.hears("ShareQuestion"), "serial");
        self.choose(serial, choices);
        self.desktop.answer(serial, answer);
        self.app.sync();
    }
}

fn wish(pointer: Pointer) -> Wish {
    let app_id = "org.example.Call".into();
    Wish { app_id, displays: true, windows: true, several: false, pointer, known: Vec::new() }
}

/// Something that is cast.
struct Casting {
    cast: Option<Cast>,
    events: Receiver<Event>,
    nodes: Vec<Node>,
}

impl Casting {
    /// Asks for it.
    fn ask(desk: &Desk, wish: Wish) -> Self {
        let connection = Connection::from_socket(UnixStream::connect(desk.listen(Client::Portal)).unwrap()).unwrap();
        let (tells, events) = mpsc::channel();
        let tell = move |event| drop(tells.send(event));
        Self { cast: Some(Cast::start(connection, wish, tell).unwrap()), events, nodes: Vec::new() }
    }

    fn start(desk: &Desk, choice: Choice, pointer: Pointer) -> Self {
        let mut user = User::new(desk);
        let mut casting = Self::ask(desk, wish(pointer));
        user.answers(&[choice], Answer::Allow);
        casting.begins();
        casting
    }

    fn next(&self) -> Event {
        self.events.recv_timeout(Duration::from_secs(20)).unwrap()
    }

    fn begins(&mut self) {
        let Event::Started(nodes) = self.next() else { panic!("the cast does not begin") };
        self.nodes = nodes;
    }

    fn reader(&self) -> Reader {
        Reader::start(self.nodes[0].id, None)
    }

    fn is_over(&self) -> bool {
        self.next() == Event::Ended
    }
}

fn paint(app: &mut App, window: &Window, size: (i32, i32), color: u32) {
    app.paint(&window.surface, size, color);
    window.surface.commit();
    app.sync();
}

/// Whether the pointer of [`with_pointer`] is in it.
fn has_drawn(image: &Image) -> bool {
    image.bounds(rgba(RED)).is_some()
}

fn frames(desk: &Desk) -> impl FnMut() + '_ {
    || desk.frame()
}

fn opaque(mut image: Image) -> Image {
    image.pixels.as_chunks_mut::<4>().0.iter_mut().for_each(|pixel| pixel[3] = 255);
    image
}

fn shows(image: &Image) -> impl Fn(&Picture) -> bool + '_ {
    move |picture| picture.image.as_ref() == Some(image)
}

#[test]
fn a_display_that_is_cast_is_what_it_shows() {
    let desk = Desk::start(&["320x240@60"]);
    let _pipewire = PipeWire::start(desk.dir());
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (100., 50.), (120, 80), RED);
    let casting = Casting::start(&desk, Choice::Display(1), Pointer::Hidden);
    assert_eq!(casting.nodes[0].size, (320, 240));
    let reader = casting.reader();
    desk.frame();
    let before = opaque(desk.capture(1));
    reader.until(frames(&desk), shows(&before));

    paint(&mut app, &window, (120, 80), GREEN);
    let picture = reader.until(frames(&desk), |picture| {
        picture.image.as_ref().is_some_and(|image| image.bounds(rgba(GREEN)).is_some())
    });
    assert_eq!(picture.image.unwrap(), opaque(desk.capture(1)));
    let [[_, _, width, height]] = picture.changed[..] else { panic!("{:?}", picture.changed) };
    assert!(width <= 120 && height <= 80, "{width}x{height} is said to be new");

    // Nothing comes while nothing changes.
    (0..60).for_each(|_| desk.frame());
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(reader.rest().len(), 0);
}

/// A piece of the picture has the colours of the app, and a window needs no screen that shows it.
#[test]
fn a_window_is_cast_alone_and_goes_on_out_of_view() {
    let desk = Desk::start(&["320x240@60"]);
    let _pipewire = PipeWire::start(desk.dir());
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (100., 50.), (120, 80), RED);
    let casting = Casting::start(&desk, Choice::Window(1), Pointer::Hidden);
    let reader = casting.reader();
    let middle = |picture: &Picture| picture.image.as_ref().map(|image| image.at(image.width / 2, image.height / 2));
    let is = |color| move |picture: &Picture| middle(picture) == Some(rgba(color));
    let picture = reader.until(frames(&desk), is(RED));
    assert_eq!(picture.image.map(|image| (image.width, image.height)), Some(casting.nodes[0].size));

    window.toplevel.set_minimized();
    app.sync();
    desk.settle();
    paint(&mut app, &window, (120, 80), GREEN);
    reader.until(frames(&desk), is(GREEN));

    window.toplevel.destroy();
    window.xdg.destroy();
    window.surface.destroy();
    app.sync();
    desk.frame();
    assert!(casting.is_over(), "its window is closed");
}

#[test]
fn a_window_of_another_size_goes_on_in_that() {
    let desk = Desk::start(&["320x240@60"]);
    let _pipewire = PipeWire::start(desk.dir());
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (60., 50.), (120, 80), RED);
    let casting = Casting::start(&desk, Choice::Window(1), Pointer::Hidden);
    let reader = casting.reader();
    let before = reader.next(frames(&desk)).image.unwrap();
    paint(&mut app, &window, (160, 100), BLUE);
    let after = reader.until(frames(&desk), |picture| {
        picture.image.as_ref().is_some_and(|image| image.at(image.width / 2, image.height / 2) == rgba(BLUE))
    });
    let after = after.image.unwrap();
    assert_eq!((after.width - before.width, after.height - before.height), (40, 20));
}

#[test]
fn a_pointer_that_is_told_is_beside_the_picture() {
    let desk = with_pointer(&["320x240@60"]);
    let _pipewire = PipeWire::start(desk.dir());
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (60., 50.), (120, 80), BLUE);
    desk.control(&Command::Pointer { x: 100., y: 90. });
    once(&desk, 1, has_drawn);
    let casting = Casting::start(&desk, Choice::Display(1), Pointer::Told);
    let reader = casting.reader();
    let has_picture = |picture: &Picture| matches!(&picture.pointer, Some((_, Some(_))));
    let told = reader.until(frames(&desk), has_picture);
    let Some((at, Some(pointer))) = told.pointer else { unreachable!() };
    assert_eq!(at, (100, 90));
    assert!(pointer.pixels.iter().any(|byte| *byte != 0));

    // It alone moves, which is no new picture.
    reader.rest();
    desk.control(&Command::Pointer { x: 130., y: 95. });
    let moved = reader.next(frames(&desk));
    assert_eq!(moved.pointer.map(|(at, _)| at), Some((130, 95)));
    assert_eq!(moved.image, None);
}

#[test]
fn nothing_goes_out_under_the_lock_and_it_goes_on_after_that() {
    let desk = Desk::start(&["320x240@60"]);
    let _pipewire = PipeWire::start(desk.dir());
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (60., 50.), (120, 80), RED);
    let casting = Casting::start(&desk, Choice::Display(1), Pointer::Drawn);
    let reader = casting.reader();
    reader.until(frames(&desk), has(RED));
    desk.control(&Command::Lock(true));
    reader.rest();
    paint(&mut app, &window, (120, 80), GREEN);
    for _ in 0..60 {
        desk.frame();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(reader.rest().len(), 0);
    desk.control(&Command::Lock(false));
    reader.until(frames(&desk), has(GREEN));
}

#[test]
fn a_cast_that_is_dropped_is_over_at_once() {
    let desk = Desk::start(&["320x240@60"]);
    let _pipewire = PipeWire::start(desk.dir());
    let mut casting = Casting::start(&desk, Choice::Display(1), Pointer::Hidden);
    let reader = casting.reader();
    reader.next(frames(&desk));
    drop(casting.cast.take());
    assert_eq!(casting.events.try_recv(), Ok(Event::Ended));
}

#[test]
fn a_pointer_is_in_the_picture_only_when_it_is_drawn() {
    let desk = with_pointer(&["320x240@60"]);
    let _pipewire = PipeWire::start(desk.dir());
    desk.control(&Command::Pointer { x: 100., y: 90. });
    once(&desk, 1, has_drawn);
    let [hidden, drawn] = [Pointer::Hidden, Pointer::Drawn].map(|pointer| {
        let casting = Casting::start(&desk, Choice::Display(1), pointer);
        casting.reader().next(frames(&desk)).image.unwrap()
    });
    assert_eq!((has_drawn(&hidden), has_drawn(&drawn)), (false, true));
}

/// Whether something of a colour is in a picture.
fn has(color: u32) -> impl Fn(&Picture) -> bool {
    move |picture| picture.image.as_ref().is_some_and(|image| image.bounds(rgba(color)).is_some())
}

#[test]
fn nothing_is_cast_without_a_yes() {
    let desk = Desk::start(&["320x240@60"]);
    let _pipewire = PipeWire::start(desk.dir());
    let mut user = User::new(&desk);
    for (choices, answer) in [
        (&[Choice::Display(1)][..], Answer::Deny),
        (&[Choice::Display(1)], Answer::Closed),
        // A yes to nothing, and to a display that is not there.
        (&[], Answer::Allow),
        (&[Choice::Display(7)], Answer::Allow),
    ] {
        let casting = Casting::ask(&desk, wish(Pointer::Hidden));
        user.answers(choices, answer);
        let said = casting.next();
        assert!(matches!(said, Event::Refused | Event::Ended), "{said:?}");
    }
    assert!(!user.has_heard("Share {"));

    // One shell chooses and dies, and the one after it has nothing chosen.
    let casting = Casting::ask(&desk, wish(Pointer::Hidden));
    let serial = number(&user.hears("ShareQuestion"), "serial");
    user.choose(serial, &[Choice::Display(1)]);
    drop(user);
    desk.frame();
    assert!(casting.events.try_recv().is_err());
    let mut user = User::new(&desk);
    assert_eq!(number(&user.hears("ShareQuestion"), "serial"), serial);
    user.desktop.answer(serial, Answer::Allow);
    user.app.sync();
    assert_eq!(casting.next(), Event::Ended);

    // An app that goes takes its question along.
    let casting = Casting::ask(&desk, wish(Pointer::Hidden));
    user.hears("ShareQuestion");
    drop(casting);
    desk.frame();
    user.hears("QuestionGone");
}

#[test]
fn an_app_that_was_allowed_the_same_is_not_asked_again() {
    let desk = Desk::start(&["320x240@60"]);
    let _pipewire = PipeWire::start(desk.dir());
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (60., 50.), (120, 80), RED);
    let mut user = User::new(&desk);
    let both = [Choice::Display(1), Choice::Window(1)];
    let mut first = Casting::ask(&desk, Wish { several: true, ..wish(Pointer::Hidden) });
    user.answers(&both, Answer::Allow);
    first.begins();
    assert_eq!(first.nodes.len(), 2);
    let known: Vec<_> = first.nodes.iter().map(|node| node.known.clone()).collect();
    let again = |known: &[Known]| Wish { several: true, known: known.to_vec(), ..wish(Pointer::Hidden) };
    drop(first);
    user.app.sync();
    user.app.forget();

    let mut second = Casting::ask(&desk, again(&known));
    second.begins();
    assert!(!user.has_heard("ShareQuestion"));
    drop(second);

    // Two windows that say the same could both be meant.
    window_at(&desk, &mut app, "app", (10., 10.), (60, 40), BLUE);
    let third = Casting::ask(&desk, again(&known));
    user.answers(&[], Answer::Deny);
    assert_eq!(third.next(), Event::Refused);
    // Another monitor on the same connector is another display.
    let Known::Display { make, connector, .. } = known[0].clone() else { panic!("{known:?}") };
    let other = Known::Display { make, model: "Another".into(), serial: "1".into(), connector };
    let fourth = Casting::ask(&desk, again(&[other]));
    user.answers(&[], Answer::Deny);
    assert_eq!(fourth.next(), Event::Refused);
}

#[test]
fn the_user_ends_it_in_the_bar() {
    let desk = Desk::start(&["320x240@60"]);
    let _pipewire = PipeWire::start(desk.dir());
    let mut user = User::new(&desk);
    let mut casting = Casting::ask(&desk, wish(Pointer::Hidden));
    user.answers(&[Choice::Display(1)], Answer::Allow);
    casting.begins();
    let share = number(&user.hears("Share {"), "share");
    // A shell that comes later knows of it as well.
    let mut other = User::new(&desk);
    assert_eq!(number(&other.hears("Share {"), "share"), share);
    let reader = casting.reader();
    reader.next(frames(&desk));
    user.desktop.end_share(share);
    user.app.sync();
    assert!(user.has_heard("ShareGone"));
    assert!(casting.is_over());
}

#[test]
fn a_display_that_comes_back_in_time_goes_on_and_another_does_not_take_its_place() {
    let desk = Desk::start(&["320x240@60", "320x240@60"]);
    let _pipewire = PipeWire::start(desk.dir());
    let casting = Casting::start(&desk, Choice::Display(2), Pointer::Hidden);
    let reader = casting.reader();
    reader.next(frames(&desk));
    desk.control(&Command::Lose { output: 2 });
    desk.advance(Duration::from_secs(4));
    reader.rest();
    desk.control(&Command::Return { output: 2 });
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (380., 50.), (120, 80), GREEN);
    reader.until(frames(&desk), has(GREEN));

    desk.control(&Command::Swap { output: 2, by: "320x240@60".into() });
    desk.advance(Duration::from_secs(9));
    assert!(casting.events.try_recv().is_err());
    desk.advance(Duration::from_secs(2));
    assert!(casting.is_over(), "another monitor is there");
}
