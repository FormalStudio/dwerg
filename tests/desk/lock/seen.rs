//! What programs are given of a locked session: nothing, but for one that the user has named for it, which sees the lock
//! and nothing under it.

use std::cell::RefCell;

use dwerg_comp::control::{Command, PROGRAM};
use dwerg_protocol::client::{dwerg_lock_v1::DwergLockV1, dwerg_shell_v1::Role};
use dwerg_test::{Client, Desk, Image};
use rustix::process::{Pid, Signal, kill_process};
use wayland_client::protocol::wl_shm::Format;
use wayland_protocols::ext::image_copy_capture::v1::client::ext_image_copy_capture_manager_v1::Options;

use super::{A, GREEN, RED, SIZE, button, lock, point, process::Locked, tap};
use crate::{
    input::typed::{keyboard, types},
    protocols::{
        capture::{Buffer, Stream, is_answered, old_frame, opaque, window_source},
        cursor::{once, with_pointer},
    },
    windows::{
        BLUE, app,
        client::{App, Part},
        ms, rgba, window_at,
    },
};

/// What a window under the lock has once the session is locked.
const WHITE: u32 = 0xffff_ffff;

/// Lets the program see the screen, and the lock too when it is named for that.
pub(super) fn allow(desk: &Desk, screen: bool, at_lock: bool) {
    let list = |is_in: bool| if is_in { format!("[{PROGRAM:?}]") } else { "[]".into() };
    let theme = desk.dir().join("theme");
    let toml = format!(
        "appearance.cursor = {theme:?}\n[keyboard]\nrepeat = false\n[privacy]\nallowed-programs = {}\nallowed-at-lock = {}",
        list(screen),
        list(at_lock)
    );
    desk.control(&Command::Settings { toml });
}

pub(super) fn program(desk: &Desk) -> App {
    App::new(desk.connect_as(Client::Program).connection.clone())
}

/// The lock's process with a green surface on the first display.
fn screen(desk: &Desk) -> (App, Part) {
    let mut lock = App::new(desk.connect_as(Client::Lock).connection.clone());
    let part = lock.part(Role::Lock, "", Some(0), (0, 0));
    lock.fill(&part, SIZE, GREEN);
    (lock, part)
}

fn is_all(image: Image, color: u32) -> bool {
    let image = opaque(image);
    image.pixels.as_chunks::<4>().0.iter().all(|pixel| *pixel == rgba(color))
}

#[test]
fn of_a_locked_session_there_is_the_lock_alone_for_a_program_that_is_named_for_it() {
    for named in [false, true] {
        let desk = with_pointer(&["640x480"]);
        allow(&desk, true, named);
        let mut other = app(&desk);
        let window = window_at(&desk, &mut other, "app", (0., 0.), SIZE, BLUE);
        point(&desk, 20., 10.);
        once(&desk, 1, |image| image.bounds(rgba(crate::windows::RED)).is_some());

        let mut display = Stream::of_output(program(&desk), Options::empty());
        let mut lister = program(&desk);
        let of = window_source(&mut lister);
        let mut single = Stream::new(lister, &of, Options::empty());
        for stream in [&mut display, &mut single] {
            assert!(stream.next(&desk).bounds(rgba(BLUE)).is_some());
            stream.ask(None);
        }
        let mut pointer = Stream::of_pointer(program(&desk));

        lock(&desk);
        let (_lock, _part) = screen(&desk);
        other.paint(&window.surface, SIZE, WHITE);
        window.surface.commit();
        window_at(&desk, &mut other, "late", (0., 0.), SIZE, WHITE);
        point(&desk, 40., 10.);
        let mut old = program(&desk);
        let frame = old_frame(&old, 0);
        let buffer = Buffer::new(&old, (640, 480), Format::Xrgb8888);
        frame.copy(&buffer.buffer);
        old.sync();
        pointer.ask(None);
        assert_eq!(display.comes(&desk), named);
        assert_eq!(desk.report().locked, (true, true));
        assert!(!single.comes(&desk) && !pointer.comes(&desk), "a window, or what the pointer looks like");
        old.sync();
        assert!(!is_answered(&old, &frame), "the older protocol");
        if named {
            let image = display.image();
            assert_eq!([BLUE, WHITE].map(|color| image.bounds(rgba(color))), [None; 2], "a window is in the picture");
            assert!(is_all(image, GREEN));
        }

        desk.control(&Command::Lock(false));
        assert!(single.comes(&desk));
        if named {
            display.ask(None);
        }
        assert!(display.comes(&desk) && display.image().bounds(rgba(WHITE)).is_some());
        old.sync();
        assert!(is_answered(&old, &frame), "who waited has it now");
    }
}

/// The first display has the lock long before the other one, which refuses frames.
#[test]
fn nobody_is_given_the_lock_before_every_display_shows_it() {
    let desk = Desk::start(&["640x480", "640x480+fails=2x20"]);
    allow(&desk, true, true);
    let mut other = app(&desk);
    window_at(&desk, &mut other, "secret", (0., 0.), SIZE, RED);
    desk.advance(ms(1000));
    let mut stream = Stream::of_output(program(&desk), Options::empty());
    lock(&desk);
    let _screen = screen(&desk);
    stream.ask(None);
    let mut waited = 0;
    while !desk.report().locked.1 {
        assert!(!stream.is_answered(), "a display has the session on it still");
        desk.advance(ms(40));
        waited += 1;
        assert!(waited < 100, "the lock is never seen");
    }
    assert!(waited > 2, "the other display was to be late");
    assert!(stream.comes(&desk));
    assert!(is_all(stream.image(), GREEN));
}

#[test]
fn who_is_taken_off_a_list_sees_no_more_at_once() {
    for is_locked in [true, false] {
        for (screen, at_lock) in [(true, false), (false, true)] {
            let desk = Desk::start(&["640x480"]);
            allow(&desk, true, true);
            let mut other = app(&desk);
            window_at(&desk, &mut other, "secret", (0., 0.), SIZE, RED);
            if is_locked {
                lock(&desk);
            }
            let mut stream = Stream::of_output(program(&desk), Options::empty());
            stream.next(&desk);
            stream.ask(None);
            allow(&desk, screen, at_lock);
            assert!(stream.is_answered(), "{is_locked} {screen}");
            assert!(stream.app.last(&stream.session, "Stopped").is_some());
            assert_eq!(stream.app.last(stream.frame.as_ref().unwrap(), "Ready"), None);
        }
    }
}

/// How often the lock was told that it is seen, and that it is not.
fn told(app: &mut App, lock: &DwergLockV1) -> Vec<String> {
    app.sync();
    let told = app.told(lock).into_iter().filter(|event| event.starts_with("Seen")).map(ToOwned::to_owned).collect();
    app.forget();
    told
}

#[test]
fn the_lock_hears_while_somebody_sees_it() {
    let desk = Desk::start(&["640x480"]);
    allow(&desk, true, true);
    let mut before = Stream::of_output(program(&desk), Options::empty());
    before.next(&desk);
    let mut shells = Stream::output(&desk, Options::empty());
    lock(&desk);
    shells.ask(None);
    let (mut app, _part) = screen(&desk);
    let get = |app: &App| app.shell.as_ref().unwrap().get_lock(&app.handle, ());
    let object = get(&app);
    assert_eq!(told(&mut app, &object), ["Seen { on: 1 }"], "one that was there before the lock");
    before.session.destroy();
    before.app.sync();
    assert_eq!(told(&mut app, &object), ["Seen { on: 0 }"], "the shell's own stream waits, and sees nothing");

    let mut stream = Stream::of_output(program(&desk), Options::empty());
    assert_eq!(told(&mut app, &object), [""; 0], "it has not asked for a picture");
    stream.next(&desk);
    assert_eq!(told(&mut app, &object), ["Seen { on: 1 }"]);
    let later = get(&app);
    assert_eq!(told(&mut app, &later), ["Seen { on: 1 }"]);
    allow(&desk, true, false);
    assert_eq!(told(&mut app, &object), ["Seen { on: 0 }"]);
    allow(&desk, true, true);
    let mut stream = Stream::of_output(program(&desk), Options::empty());
    stream.next(&desk);
    drop(stream);
    desk.settle();
    let told = told(&mut app, &object);
    assert_eq!(told, ["Seen { on: 1 }", "Seen { on: 0 }"], "a program that ends");
}

#[test]
fn a_lock_that_is_started_again_leaves_no_gap() {
    let locked = Locked::open("works");
    allow(&locked.desk, true, true);
    let stream = RefCell::new(Stream::of_output(program(&locked.desk), Options::empty()));
    // Every picture that comes, for as long as it runs.
    let follow = || {
        let mut stream = stream.borrow_mut();
        if stream.is_answered() {
            let image = stream.image();
            assert_eq!(image.bounds(rgba(RED)), None, "a window is in the picture");
            stream.ask(None);
        }
    };
    locked.desk.control(&Command::AskLock);
    stream.borrow_mut().ask(None);
    let shows = |old: Option<u32>| {
        let there = locked.until("the lock shows", |report| {
            follow();
            report.lock.is_some() && report.lock != old && locked.is_green()
        });
        assert!((0..20).any(|_| {
            locked.desk.frame();
            follow();
            is_all(stream.borrow().image(), GREEN)
        }));
        there.lock
    };
    let first = shows(None);
    kill_process(Pid::from_raw(first.unwrap() as i32).unwrap(), Signal::KILL).unwrap();
    assert_ne!(shows(first), first);
}

#[test]
fn hands_reach_the_lock_alone_while_a_program_sees_it() {
    let desk = Desk::start(&["640x480"]);
    allow(&desk, true, true);
    let mut other = app(&desk);
    window_at(&desk, &mut other, "secret", (0., 0.), SIZE, RED);
    let mut typist = program(&desk);
    let keys = keyboard(&mut typist, None);
    lock(&desk);
    let (mut lock, _part) = screen(&desk);
    let mut stream = Stream::of_output(program(&desk), Options::empty());
    stream.next(&desk);
    other.sync();
    other.forget();
    lock.sync();
    lock.forget();

    types(&mut typist, &keys, A);
    lock.sync();
    assert!(lock.last(&lock.keyboard, "Key {").is_none(), "a keyboard that a program made");
    tap(&desk, A);
    point(&desk, 100., 100.);
    button(&desk, true);
    button(&desk, false);
    lock.sync();
    other.sync();
    assert!(lock.last(&lock.keyboard, "Key {").is_some() && lock.last(&lock.pointer, "Button").is_some());
    assert_eq!([other.told(&other.keyboard), other.told(&other.pointer)], [vec![""; 0], vec![]]);
}
