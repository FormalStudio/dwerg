//! What a reader gets over PipeWire of a display or a window that is cast.

mod asks;
mod bus;
mod hands;
mod reader;

use std::{
    os::unix::net::UnixStream,
    sync::{
        Arc,
        mpsc::{self, Receiver},
    },
    time::{Duration, Instant},
};

use dwerg_comp::control::{Client, Command};
use dwerg_portal::cast::{Cast, Event, Known, Node, Pointer, Wish};
use dwerg_protocol::client::dwerg_desktop_v1::{Answer, DwergDesktopV1};
use dwerg_test::{Desk, Image, budget};
use wayland_client::Connection;

use crate::protocols::{
    capture::{card, draw_on, draw_with},
    cursor::{once, with_pointer},
};
use crate::windows::{
    BLUE, GREEN, RED, app,
    client::{App, Window},
    cost::used,
    rgba, shell, window_at,
};
use reader::{Picture, PipeWire, Reader, UNNAMED, say_that_a_link_failed};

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
    Wish { app_id, displays: true, windows: true, pointer, ..Wish::default() }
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
        let Event::Started(nodes, _) = self.next() else { panic!("the cast does not begin") };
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

#[test]
fn a_reader_whose_link_fails_takes_nothing_from_another() {
    let desk = Desk::start(&["320x240@60"]);
    let _pipewire = PipeWire::start(desk.dir());
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (100., 50.), (120, 80), RED);
    let casting = Casting::start(&desk, Choice::Display(1), Pointer::Hidden);
    let reader = casting.reader();
    reader.until(frames(&desk), has(RED));
    say_that_a_link_failed(casting.nodes[0].id);
    let said = casting.events.recv_timeout(Duration::from_secs(1));
    assert!(said.is_err(), "{said:?}");
    paint(&mut app, &window, (120, 80), GREEN);
    reader.until(frames(&desk), has(GREEN));
}

/// Whether the other one reads as well, or takes all buffers and hangs.
#[test]
fn a_second_reader_takes_nothing_from_the_first() {
    let waits = waits();
    for hangs in [false, true] {
        goes_on_beside_another(|node| Reader::start(node, None), hangs, &waits);
    }
}

/// An app can keep a picture for long, such as one that it shows while it is paused. It fails when it gets that again.
#[test]
fn a_reader_that_hangs_costs_no_other_the_buffer_it_keeps() {
    goes_on_beside_another(|node| Reader::that_keeps(node, 8), true, &waits());
}

/// It takes two and keeps one, and the compositor has the other, so there is none for the pointer before the next picture.
#[test]
fn a_pointer_that_moves_costs_no_reader_the_buffer_it_keeps() {
    let desk = with_pointer(&["320x240@60"]);
    let _pipewire = PipeWire::start(desk.dir());
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (100., 50.), (120, 80), RED);
    let casting = Casting::start(&desk, Choice::Display(1), Pointer::Told);
    let reader = Reader::that_keeps(casting.nodes[0].id, 2);
    reader.until(frames(&desk), has(RED));
    for (color, x) in [(GREEN, 20), (BLUE, 30)] {
        desk.control(&Command::Pointer { x: f64::from(x), y: 10. });
        // Longer than the portal waits for a reader that hangs.
        for _ in 0..70 {
            desk.frame();
            std::thread::sleep(Duration::from_millis(10));
        }
        paint(&mut app, &window, (120, 80), color);
        let picture = reader.until(frames(&desk), has(color));
        assert_eq!(picture.pointer.map(|(at, _)| at), Some((x, 10)));
    }
}

/// How often the portal has waited for its readers, which it says itself. On a busy machine each picture can take as long.
fn waits() -> impl Fn() -> usize {
    let log = tempfile::NamedTempFile::new().unwrap();
    let writes = Arc::new(log.reopen().unwrap());
    tracing_subscriber::fmt().with_env_filter("dwerg_portal=debug").with_writer(writes).init();
    move || std::fs::read_to_string(log.path()).unwrap().matches("has waited for its readers").count()
}

fn goes_on_beside_another(first: impl Fn(u32) -> Reader, hangs: bool, waits: &impl Fn() -> usize) {
    let desk = Desk::start(&["320x240@60"]);
    let _pipewire = PipeWire::start(desk.dir());
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (100., 50.), (120, 80), RED);
    let casting = Casting::start(&desk, Choice::Display(1), Pointer::Hidden);
    let node = casting.nodes[0].id;
    let reader = first(node);
    reader.until(frames(&desk), has(RED));
    // Many times more of them than there are buffers.
    let goes_on = |app: &mut App| {
        for color in [GREEN, BLUE, RED].into_iter().cycle().take(40) {
            paint(app, &window, (120, 80), color);
            reader.until(frames(&desk), has(color));
        }
    };
    let before = waits();
    let second = if hangs { Reader::that_hangs(node) } else { casting.reader() };
    second.next(|| {
        paint(&mut app, &window, (120, 80), RED);
        desk.frame();
    });
    goes_on(&mut app);
    // Once, and not each time that all four buffers have been round.
    let waited = waits() - before;
    let is_right = if hangs { (1..=3).contains(&waited) } else { waited <= 3 };
    assert!(is_right, "it waited {waited} times, hangs: {hangs}");
    // What it had goes back late.
    drop(second);
    goes_on(&mut app);
}

/// With a DRM device only, which `dev/vm` has. A reader that takes no memory of a GPU gets the other kind beside it.
#[test]
fn a_reader_that_takes_the_memory_of_the_gpu_gets_it() {
    let Some((_, node)) = card() else { return };
    let desk = Desk::start(&["322x240@60"]);
    draw_on(&desk, node);
    let _pipewire = PipeWire::start(desk.dir());
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (100., 50.), (120, 80), RED);
    for is_of_gpu in [true, false] {
        let casting = Casting::start(&desk, Choice::Display(1), Pointer::Hidden);
        let reader = if is_of_gpu { Reader::of_gpu(casting.nodes[0].id) } else { casting.reader() };
        for color in [GREEN, BLUE, RED] {
            paint(&mut app, &window, (120, 80), color);
            desk.frame();
            let picture = reader.until(frames(&desk), shows(&opaque(desk.capture(1))));
            assert_eq!(picture.is_of_gpu, is_of_gpu);
        }
    }

    // It has them in another size as well.
    let casting = Casting::start(&desk, Choice::Window(1), Pointer::Hidden);
    let reader = Reader::of_gpu(casting.nodes[0].id);
    for size in [(120, 80), (162, 100)] {
        paint(&mut app, &window, size, GREEN);
        let is_it = |picture: &Picture| {
            picture.image.as_ref().is_some_and(|image| {
                image.width == casting.nodes[0].size.0 + size.0 as u32 - 120
                    && image.at(image.width / 2, image.height / 2) == rgba(GREEN)
            })
        };
        assert!(reader.until(frames(&desk), is_it).is_of_gpu);
    }
}

/// With a DRM device only, which `dev/vm` has. What has no name in common is not agreed on, since NVIDIA draws into none.
#[test]
fn a_reader_on_another_gpu_gets_shared_memory() {
    let Some((_, node)) = card() else { return };
    let desk = Desk::start(&["322x240@60"]);
    draw_with(&desk, node, vec![UNNAMED.cast_unsigned(), 0]);
    let _pipewire = PipeWire::start(desk.dir());
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (100., 50.), (120, 80), RED);
    let casting = Casting::start(&desk, Choice::Display(1), Pointer::Hidden);
    let reader = Reader::of_another_gpu(casting.nodes[0].id);
    let picture = reader.until(frames(&desk), |picture| picture.image.is_some());
    assert!(!picture.is_of_gpu);
    assert_eq!(picture.image.unwrap(), opaque(desk.capture(1)));
}

/// PipeWire makes the buffers again while a picture is on its way into one of them, and the new ones are where the old ones
/// were.
#[test]
fn a_picture_that_was_under_way_says_nothing_of_the_buffers_after_it() {
    let desk = Desk::start(&["320x240@60"]);
    let _pipewire = PipeWire::start(desk.dir());
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (100., 50.), (120, 80), RED);
    let casting = Casting::start(&desk, Choice::Display(1), Pointer::Hidden);
    let reader = casting.reader();
    reader.next(frames(&desk));

    desk.control(&Command::HoldCopies(true));
    paint(&mut app, &window, (120, 80), GREEN);
    // Until it was asked for and is held.
    for _ in 0..20 {
        desk.frame();
        std::thread::sleep(Duration::from_millis(10));
    }
    reader.rest();
    reader.agree_again();
    desk.control(&Command::HoldCopies(false));
    for color in [BLUE, RED, GREEN, BLUE, RED, GREEN, BLUE, RED, GREEN, BLUE] {
        paint(&mut app, &window, (120, 80), color);
        desk.frame();
        let all = opaque(desk.capture(1));
        let has_color =
            |picture: &Picture| picture.image.as_ref().is_some_and(|image| image.at(160, 90) == rgba(color));
        let picture = reader.until(frames(&desk), has_color);
        assert!(picture.image.as_ref() == Some(&all), "a part of it is missing");
    }
}

/// Two seconds of a game that draws for each refresh of a display of 240 Hz, and an app in a call that says no rate.
#[test]
fn a_game_at_240_loses_nothing_to_a_cast_at_60() {
    let desk = Desk::start(&["320x240@240"]);
    let _pipewire = PipeWire::start(desk.dir());
    let mut app = app(&desk);
    let size = (320, 240);
    let window = window_at(&desk, &mut app, "game", (0., 0.), size, RED);
    let casting = Casting::start(&desk, Choice::Display(1), Pointer::Hidden);
    let reader = casting.reader();
    reader.next(frames(&desk));

    let (refreshes, begun) = (480, Instant::now());
    let cost = desk.cost(|| {
        for refresh in 0..refreshes {
            paint(&mut app, &window, size, 0xff00_0000 | refresh);
            desk.frame();
            let next = Duration::from_secs(1) * (refresh + 1) / 240;
            std::thread::sleep(next.saturating_sub(begun.elapsed()));
        }
    });
    let most = begun.elapsed().as_secs_f64() * 60. + 2.;
    let shown = cost.frames.iter().filter(|frame| frame.changed).count();
    assert_eq!(shown, refreshes as usize);
    let told = reader.rest().iter().filter(|picture| picture.image.is_some()).count();
    assert!(told > 30 && told as f64 <= most, "{told} pictures, {most} at most");
}

/// A display that is new in every pixel, with a cast and without. In processor time of the compositor's main thread, of
/// which the least of many frames is hardly touched by what else the machine does.
#[test]
fn a_cast_of_a_whole_display_costs_little_beside_drawing_it() {
    // What plays is hidden from the cast, so each of its frames is a scene of its own.
    let [without, with] = [false, true].map(cast_beside_drawing);
    budget!("3B", "cast-processor", without.max(with));
}

fn cast_beside_drawing(plays: bool) -> f64 {
    let desk = Desk::start(&["1280x800@60"]);
    let _pipewire = PipeWire::start(desk.dir());
    let _bar = plays.then(|| {
        let mut bar = crate::private::Bar::new(&desk);
        bar.plays(&desk);
        bar.opens(&desk);
        bar
    });
    let mut app = app(&desk);
    let size = (1280, 800);
    let window = window_at(&desk, &mut app, "app", (0., 0.), size, RED);
    let mut frame = |then: &dyn Fn()| {
        let colors = (1..=40).map(|step| 0xff00_0000 | step);
        let each = colors.map(|color| {
            app.paint(&window.surface, size, color);
            app.sync();
            let before = used(&desk);
            window.surface.commit();
            app.sync();
            desk.frame();
            then();
            used(&desk) - before
        });
        each.min().unwrap() as f64
    };
    let alone = frame(&|| ());
    let casting = Casting::start(&desk, Choice::Display(1), Pointer::Hidden);
    let reader = Reader::start(casting.nodes[0].id, Some(1000));
    reader.next(frames(&desk));
    let cast = frame(&|| drop(reader.next(frames(&desk))));
    eprintln!("{alone} ns for a frame, {cast} ns with a cast, with a song: {plays}");
    cast / alone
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
    let desk = with_pointer(&["320x240@60", "320x240@60"]);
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

    desk.control(&Command::Pointer { x: 500., y: 95. });
    let left = reader.next(frames(&desk));
    assert!(left.pointer.is_none(), "it is on the other display: {left:?}");
}

#[test]
fn nothing_goes_out_under_the_lock_and_it_goes_on_after_that() {
    let desk = Desk::start(&["320x240@60"]);
    // What the portal gets is for other apps, also when somebody names it for the lock.
    let portal = "/usr/lib/xdg-desktop-portal-dwerg";
    let toml = format!("[privacy]\nallowed-programs = [{portal:?}]\nallowed-at-lock = [{portal:?}]");
    desk.control(&Command::Settings { toml });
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
fn an_app_that_is_refused_goes_on_asking_in_vain() {
    let desk = Desk::start(&["320x240@60"]);
    let _pipewire = PipeWire::start(desk.dir());
    let mut user = User::new(&desk);
    for _ in 0..10 {
        let casting = Casting::ask(&desk, wish(Pointer::Hidden));
        user.answers(&[], Answer::Closed);
        assert_eq!(casting.next(), Event::Refused);
    }
    assert_eq!(Casting::ask(&desk, wish(Pointer::Hidden)).next(), Event::Refused);
    assert!(!user.has_heard("ShareQuestion"));
    let other = Wish { app_id: "org.example.Other".into(), ..wish(Pointer::Hidden) };
    let casting = Casting::ask(&desk, other);
    user.answers(&[], Answer::Closed);
    assert_eq!(casting.next(), Event::Refused);
}

#[test]
fn an_app_that_was_allowed_the_same_is_not_asked_again() {
    let desk = Desk::start(&["320x240@60"]);
    let _pipewire = PipeWire::start(desk.dir());
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (60., 50.), (120, 80), RED);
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
    // A browser says in the title of its window what its page is called.
    window.toplevel.set_title("another page".into());
    app.sync();
    let mut second = Casting::ask(&desk, again(&known));
    second.begins();
    assert!(!user.has_heard("ShareQuestion"));
    drop(second);

    let Known::Window { identifier, .. } = known[1].clone() else { panic!("{known:?}") };
    let of_another_app = Known::Window { identifier, app_id: "other".into() };
    // Another monitor on the same connector is another display, and one on another connector can be its twin.
    let Known::Display { make, model, serial, connector } = known[0].clone() else { panic!("{known:?}") };
    let twin = Known::Display { make: make.clone(), model, serial, connector: "DP-9".into() };
    let other = Known::Display { make, model: "Another".into(), serial: "1".into(), connector };
    let twice = known[0].clone();
    for asked in [vec![of_another_app], vec![other], vec![twin], vec![twice.clone(), twice]] {
        let casting = Casting::ask(&desk, again(&asked));
        user.answers(&[], Answer::Deny);
        assert_eq!(casting.next(), Event::Refused, "{asked:?}");
    }

    // One that says the same when the window is gone is not what the user chose.
    window.toplevel.set_title(String::new());
    window.toplevel.destroy();
    window.xdg.destroy();
    app.sync();
    window_at(&desk, &mut app, "app", (60., 50.), (120, 80), RED);
    let casting = Casting::ask(&desk, again(&known[1..]));
    user.answers(&[], Answer::Deny);
    assert_eq!(casting.next(), Event::Refused);
}

/// Whichever of the two is meant, the app gets neither without a question. Once one is alone it is the one that fits.
#[test]
fn of_two_displays_that_say_the_same_the_user_is_asked_again() {
    let desk = Desk::start(&["320x240@60+twin", "320x240@60+twin"]);
    let _pipewire = PipeWire::start(desk.dir());
    let mut user = User::new(&desk);
    let mut first = Casting::ask(&desk, wish(Pointer::Hidden));
    user.answers(&[Choice::Display(2)], Answer::Allow);
    first.begins();
    let again = Wish { known: vec![first.nodes[0].known.clone()], ..wish(Pointer::Hidden) };
    drop(first);
    let second = Casting::ask(&desk, again.clone());
    user.answers(&[], Answer::Deny);
    assert_eq!(second.next(), Event::Refused);
    desk.control(&Command::Disconnect { output: 1 });
    Casting::ask(&desk, again).begins();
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

/// Check the first buffer itself, including when a cast is already running before the window opens.
#[test]
fn private_pixels_never_enter_a_pipewire_buffer() {
    use crate::{
        private::{INK, VAULT},
        protocols::capture::Stream,
    };
    use wayland_protocols::ext::image_copy_capture::v1::client::ext_image_copy_capture_manager_v1::Options;

    let desk = Desk::start(&["320x240@60"]);
    let _pipewire = PipeWire::start(desk.dir());
    let mut client = app(&desk);
    let set = |hide| {
        desk.control(&Command::Settings {
            toml: format!("appearance.style = 'dark'\nwindows.round-corners = false\napps.'{VAULT}'.private = {hide}"),
        })
    };
    let _public = window_at(&desk, &mut client, "org.example.Public", (180., 30.), (90, 90), GREEN);
    let casting = Casting::start(&desk, Choice::Display(1), Pointer::Hidden);
    let reader = casting.reader();
    let next = || reader.next(frames(&desk)).image.unwrap();
    let before = next();
    assert_eq!(before.at(200, 50), rgba(GREEN));
    let vault = window_at(&desk, &mut client, VAULT, (30., 30.), (120, 90), INK);
    let first = next();
    let cover = first.at(50, 50);
    assert_ne!(cover, before.at(50, 50));
    assert_ne!(cover, rgba(INK));
    assert_eq!(first.bounds(rgba(INK)), None);
    assert_eq!(desk.capture(1).at(50, 50), rgba(INK));

    // The local capture tool now takes the shared picture as well.
    let mut screen = Stream::output(&desk, Options::empty());
    assert_eq!(screen.next(&desk).at(50, 50), cover);
    let mut single = Stream::print_window(&desk, 2);
    let shot = single.next(&desk);
    assert_eq!((shot.width, shot.height), (120, 90));
    assert_eq!(shot.at(50, 50), cover);
    assert_eq!(shot.bounds(rgba(INK)), None);

    for hide in [false, true, false, true] {
        screen.ask(None);
        set(hide);
        let image = next();
        assert!(screen.comes(&desk));
        let local = desk.capture(1);
        assert_eq!(local.at(50, 50), rgba(INK));
        for shared in [image, screen.image()] {
            assert_eq!(shared.at(200, 50), rgba(GREEN));
            if hide {
                assert_eq!(shared.bounds(rgba(INK)), None);
            } else {
                assert!(opaque(shared) == opaque(local.clone()));
            }
        }
    }

    // Only the private pixels change. The same reader and buffer see no damage.
    screen.ask(None);
    paint(&mut client, &vault, (120, 90), RED);
    assert!(!screen.comes(&desk));
    assert_eq!(desk.capture(1).at(50, 50), rgba(RED));
    assert!(reader.rest().is_empty());
}

#[test]
fn what_plays_never_enters_a_pipewire_buffer() {
    use crate::{
        private::{Bar, has_no_song},
        protocols::capture::{Stream, opaque},
        sharing::picture,
    };
    use dwerg_portal::picture::Want;
    use wayland_protocols::ext::image_copy_capture::v1::client::ext_image_copy_capture_manager_v1::Options;

    let desk = Desk::start(&["320x240@60"]);
    let _pipewire = PipeWire::start(desk.dir());
    let mut bar = Bar::new(&desk);
    let casting = Casting::start(&desk, Choice::Display(1), Pointer::Hidden);
    let reader = casting.reader();
    reader.next(frames(&desk));
    bar.plays(&desk);
    bar.opens(&desk);
    let last = reader.until(frames(&desk), |picture| {
        let Some(image) = &picture.image else { return false };
        // The song comes surface by surface, and its button is in the bar before all of them are there.
        assert_eq!(image.bounds(rgba(crate::private::INK)), None);
        image.at(Bar::BUTTON.start, 16) == rgba(GREEN)
    });
    has_no_song(&last.image.unwrap());
    let local = opaque(desk.capture(1));
    assert!(local.bounds(rgba(crate::private::INK)).is_some());

    // A screenshot during the cast has it.
    let mut print = Stream::output(&desk, Options::empty());
    for still in [print.next(&desk), picture(&desk, Want::All, || {}).unwrap().unwrap()] {
        assert!(opaque(still) == local);
    }
    for hides in [false, true] {
        desk.control(&Command::Settings { toml: format!("privacy.hide-now-playing = {hides}") });
        let image = reader.next(frames(&desk)).image.unwrap();
        if hides { has_no_song(&image) } else { assert!(opaque(image) == opaque(desk.capture(1))) }
    }
}

/// The song and its panel are there before the cast, on the second display.
#[test]
fn the_first_picture_of_a_cast_has_nothing_of_what_plays() {
    use crate::private::{Bar, INK, MENU, has_no_song};
    use dwerg_portal::cast::Device;

    let desk = Desk::start(&["320x240@60", "320x240@60"]);
    let _pipewire = PipeWire::start(desk.dir());
    desk.control(&Command::Settings { toml: "bar.displays = 'all'".into() });
    let mut bar = Bar::on(&desk, 1);
    // A panel opens on the display with the pointer.
    desk.control(&Command::Pointer { x: 400., y: 200. });
    bar.plays(&desk);
    bar.opens(&desk);
    let first = |devices| {
        let mut user = User::new(&desk);
        let mut casting = Casting::ask(&desk, Wish { devices, ..wish(Pointer::Hidden) });
        user.answers(&[Choice::Display(2)], Answer::Allow);
        if !devices.is_empty() {
            assert!(matches!(casting.next(), Event::Controls(_)));
        }
        casting.begins();
        casting.reader().next(frames(&desk)).image.unwrap()
    };
    let ways = [Device::empty(), Device::Pointer | Device::Keyboard];
    let local = desk.capture(2);
    assert!([INK, MENU].into_iter().all(|color| local.bounds(rgba(color)).is_some()));
    ways.into_iter().for_each(|devices| has_no_song(&first(devices)));

    desk.control(&Command::Overview { view: 1 });
    desk.advance(Duration::from_millis(1500));
    assert!(desk.capture(2).bounds(rgba(INK)).is_some());
    ways.into_iter().for_each(|devices| has_no_song(&first(devices)));
}

#[test]
fn a_private_parent_can_close_before_its_public_dialog_during_a_cast() {
    use crate::private::{INK, VAULT};
    let desk = Desk::start(&["320x240@60"]);
    let _pipewire = PipeWire::start(desk.dir());
    let mut client = app(&desk);
    let parent = window_at(&desk, &mut client, VAULT, (30., 30.), (180, 120), GREEN);
    let dialog = client.bare_window();
    dialog.toplevel.set_app_id("org.example.Note".into());
    dialog.toplevel.set_parent(Some(&parent.toplevel));
    paint(&mut client, &dialog, (80, 60), INK);
    desk.advance(Duration::from_millis(300));
    let cast = Casting::start(&desk, Choice::Display(1), Pointer::Hidden);
    let reader = cast.reader();
    let next = || reader.next(frames(&desk)).image.unwrap();
    assert_eq!(next().bounds(rgba(INK)), None);
    assert!(desk.capture(1).bounds(rgba(INK)).is_some());
    parent.toplevel.destroy();
    parent.xdg.destroy();
    parent.surface.destroy();
    client.sync();
    assert_eq!(next().bounds(rgba(INK)), None);
    desk.advance(Duration::from_millis(300));
    assert!(desk.capture(1).bounds(rgba(INK)).is_some());
    assert_eq!(crate::protocols::capture::screencopy(&desk, (320, 240)).bounds(rgba(INK)), None);
    for picture in reader.rest() {
        assert_eq!(picture.image.unwrap().bounds(rgba(INK)), None);
    }
}
