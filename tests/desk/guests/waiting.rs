//! Commits whose buffer is not ready. The test says when a buffer is, except in the last one, which needs a DRM
//! device: `dev/vm/desk guests::waiting` has one.

use std::{
    io::{BufRead, BufReader, Write},
    process::{Command as Process, Stdio},
    sync::mpsc,
    time::Duration,
};

use dwerg_comp::control::Command;
use dwerg_test::{Desk, program};
use wayland_client::protocol::wl_surface::WlSurface;

use super::{BLUE, GREEN, RED, window_at};
use crate::windows::{app, client::App, rgba};

/// The size of the buffers that are not ready.
const LATE: (i32, i32) = (120, 100);

fn ready(desk: &Desk, ready: bool) {
    desk.control(&Command::Ready { size: LATE, ready });
}

fn show(app: &mut App, surface: &WlSurface, size: (i32, i32), color: u32) {
    app.paint(surface, size, color);
    surface.commit();
    app.sync();
}

#[test]
fn a_commit_that_waits_keeps_the_old_picture_and_delays_nobody() {
    let desk = Desk::start(&["640x480@60", "640x480@144"]);
    let (mut late, mut other) = (app(&desk), app(&desk));
    let window = window_at(&desk, &mut late, (100., 100.), (100, 100), BLUE);
    let sibling = window_at(&desk, &mut late, (300., 100.), (100, 100), BLUE);
    let beside = window_at(&desk, &mut other, (100., 300.), (100, 100), BLUE);
    // A window opens on the output with the pointer.
    desk.control(&Command::Pointer { x: 740., y: 400. });
    let far = window_at(&desk, &mut other, (740., 100.), (100, 100), BLUE);
    desk.frame();

    ready(&desk, false);
    let waits = window.surface.frame(&late.handle, ());
    show(&mut late, &window.surface, LATE, RED);
    let answered = beside.surface.frame(&other.handle, ());
    let act = || show(&mut other, &beside.surface, (100, 100), GREEN);
    assert_eq!(desk.latency(1, act, |picture| picture.at(150, 350) == rgba(GREEN)), 1);
    show(&mut other, &far.surface, (100, 100), GREEN);
    show(&mut late, &sibling.surface, (100, 100), GREEN);
    let popup = other.bare_popup(Some(&beside.xdg), &other.below((50, 50), (0, 0, 100, 100)));
    other.show_popup(&popup, (50, 50), RED);
    assert_eq!(desk.report().waiting, 1);

    desk.frame();
    let picture = desk.capture(1);
    assert_eq!([picture.at(150, 150), picture.at(210, 150)], [rgba(BLUE), picture.at(250, 150)]);
    assert_eq!([picture.at(350, 150), picture.at(120, 420)], [rgba(GREEN), rgba(RED)]);
    assert_eq!(desk.capture(2).at(150, 150), rgba(GREEN));
    late.sync();
    other.sync();
    assert_eq!((late.told(&waits).len(), other.told(&answered).len()), (0, 1));

    ready(&desk, true);
    desk.frame();
    let picture = desk.capture(1);
    assert_eq!([picture.at(150, 150), picture.at(210, 150)], [rgba(RED); 2]);
    late.sync();
    assert_eq!((desk.report().waiting, late.told(&waits).len()), (0, 1));
}

#[test]
fn a_later_commit_waits_for_the_one_before() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, (100., 100.), (100, 100), BLUE);
    ready(&desk, false);
    show(&mut app, &window.surface, LATE, RED);
    show(&mut app, &window.surface, (100, 100), GREEN);
    desk.frame();
    assert_eq!(desk.capture(1).at(150, 150), rgba(BLUE));
    ready(&desk, true);
    desk.frame();
    assert_eq!(desk.capture(1).at(150, 150), rgba(GREEN));
}

#[test]
fn a_synchronized_subsurface_holds_back_its_parent_and_another_does_not() {
    for synchronized in [true, false] {
        let desk = Desk::start(&["640x480"]);
        let mut app = app(&desk);
        let window = window_at(&desk, &mut app, (100., 100.), (200, 200), BLUE);
        let child = app.surface();
        let subsurface = app.subcompositor.get_subsurface(&child, &window.surface, &app.handle, ());
        if !synchronized {
            subsurface.set_desync();
        }
        show(&mut app, &child, (100, 100), BLUE);
        window.surface.commit();
        app.sync();

        ready(&desk, false);
        show(&mut app, &child, LATE, RED);
        show(&mut app, &window.surface, (200, 200), GREEN);
        desk.frame();
        let colors = |desk: &Desk| {
            let picture = desk.capture(1);
            [picture.at(150, 150), picture.at(280, 280)]
        };
        let parent = if synchronized { BLUE } else { GREEN };
        assert_eq!(colors(&desk), [BLUE, parent].map(rgba), "synchronized: {synchronized}");
        ready(&desk, true);
        desk.frame();
        assert_eq!(colors(&desk), [RED, GREEN].map(rgba), "synchronized: {synchronized}");
    }
}

#[test]
fn a_surface_that_goes_leaves_no_commit_behind() {
    let mut desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, (100., 100.), (200, 200), BLUE);
    let child = app.surface();
    app.subcompositor.get_subsurface(&child, &window.surface, &app.handle, ());
    show(&mut app, &child, (100, 100), BLUE);
    ready(&desk, false);

    let buffer = app.buffer(LATE, |_, _| RED);
    child.attach(Some(&buffer), 0, 0);
    child.commit();
    show(&mut app, &window.surface, (200, 200), GREEN);
    assert_eq!(desk.report().waiting, 1);
    child.destroy();
    app.sync();
    app.sync();
    assert_eq!((desk.report().waiting, app.told(&buffer).len()), (0, 1));
    desk.frame();
    assert_eq!(desk.capture(1).at(150, 150), rgba(GREEN), "the parent goes on without it");

    show(&mut app, &window.surface, LATE, RED);
    assert_eq!(desk.report().waiting, 1);
    drop(app);
    desk.until("nothing waits", |report| report.waiting == 0 && report.windows.is_empty());
    assert!(desk.is_alive());
}

#[test]
fn a_client_that_never_stops_committing_is_ended() {
    let mut desk = Desk::start(&["640x480"]);
    let (mut bad, mut good) = (app(&desk), app(&desk));
    let window = window_at(&desk, &mut bad, (100., 100.), (100, 100), BLUE);
    ready(&desk, false);
    show(&mut bad, &window.surface, LATE, RED);
    // They wait for the first one, whatever they are.
    (0..900).for_each(|_| window.surface.commit());
    bad.sync();
    (0..200).for_each(|_| window.surface.commit());
    assert!(bad.is_dead());
    good.sync();
    assert_eq!(desk.until("it is gone", |report| report.windows.is_empty()).waiting, 0);
    assert!(desk.is_alive());
}

fn late(desk: &Desk) -> Process {
    let mut late = Process::new(program("dwerg-late"));
    late.env("XDG_RUNTIME_DIR", desk.dir()).env("WAYLAND_DISPLAY", desk.socket().file_name().unwrap());
    late
}

fn needs_a_device(said: &str) {
    assert!(std::env::var_os("DWERG_DEVICE").is_none(), "{said}");
    eprintln!("not tested: {said}");
}

#[test]
fn a_buffer_of_a_subsurface_that_is_replaced_before_the_parent_commits_comes_back() {
    let desk = Desk::start(&["640x480"]);
    let done = late(&desk).arg("parts").stderr(Stdio::inherit()).output().unwrap();
    let said = String::from_utf8(done.stdout).unwrap();
    if said.starts_with("no ") {
        return needs_a_device(&said);
    }
    assert!(done.status.success());
    assert_eq!(said, "released\n");
}

/// With the kernel's own sync points, the real protocol and a program of its own.
#[test]
fn a_picture_is_shown_when_its_point_is_reached_and_the_one_before_goes_back() {
    let desk = Desk::start(&["640x480"]);
    let mut late = late(&desk).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let (says, said) = mpsc::channel();
    let output = BufReader::new(late.stdout.take().unwrap());
    std::thread::spawn(move || output.lines().try_for_each(|line| says.send(line.unwrap())));
    let next = || {
        let mut tries = (0..1500).map(|_| {
            desk.frame();
            said.recv_timeout(Duration::from_millis(20)).ok()
        });
        tries.find_map(|line| line).unwrap()
    };
    let first = next();
    if first.starts_with("no ") {
        late.wait().unwrap();
        return needs_a_device(&first);
    }
    // The first window opens there.
    let middle = || desk.capture(1).at(320, 240);
    assert_eq!((first.as_str(), next().as_str(), middle()), ("blue", "waiting", rgba(BLUE)));
    desk.until("red waits", |report| report.waiting == 1);
    (0..10).for_each(|_| desk.frame());
    assert_eq!((middle(), said.try_recv().is_err()), (rgba(BLUE), true));

    let mut input = late.stdin.take().unwrap();
    input.write_all(b"\n").unwrap();
    assert_eq!((next().as_str(), next().as_str(), middle()), ("red", "released", rgba(RED)));
    assert_eq!(desk.report().waiting, 0);
    drop(input);
    assert!(late.wait().unwrap().success());
}
