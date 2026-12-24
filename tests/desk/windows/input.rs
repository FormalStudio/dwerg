//! What the pointer tells windows, however often the picture changes meanwhile.

use std::{
    io::{BufRead, BufReader, Write},
    os::unix::net::UnixStream,
};

use dwerg_comp::control::Command;
use dwerg_test::Desk;
use rustix::process::{Pid, Signal, kill_process};
use wayland_client::Proxy;

use super::{BLUE, GREEN, LEFT, app, client::App, ms, window_at};

fn point(desk: &Desk, x: f64, y: f64) {
    desk.control(&Command::Pointer { x, y });
}

fn motions(app: &App) -> usize {
    app.told(&app.pointer).into_iter().filter(|event| event.starts_with("Motion")).count()
}

#[test]
fn a_still_pointer_moves_for_nobody_with_or_without_a_button() {
    let desk = Desk::start(&["640x480"]);
    let mut other = app(&desk);
    let busy = window_at(&desk, &mut other, "busy", (500., 300.), (50, 50), BLUE);
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (100., 100.), (100, 100), GREEN);
    let mut commits = |app: &mut App| {
        app.sync();
        app.forget();
        for _ in 0..10 {
            busy.surface.commit();
            other.sync();
            desk.advance(ms(20));
        }
        app.sync();
        motions(app)
    };
    point(&desk, 150., 150.);
    assert_eq!(commits(&mut app), 0);
    desk.control(&Command::Button { code: LEFT, pressed: true });
    point(&desk, 400., 60.);
    assert_eq!(commits(&mut app), 0, "it selects text and is over the desktop");
    point(&desk, 401., 60.);
    app.sync();
    assert_eq!(motions(&app), 1);
}

/// Has the compositor find all of this in one turn of its event loop: what the client sends, then these commands.
fn in_one_turn(desk: &Desk, app: &App, commands: &[Command]) {
    // A connection hands on one command in a turn.
    let connect = |_| UnixStream::connect(desk.dir().join("control")).unwrap();
    let mut streams: Vec<_> = commands.iter().map(connect).collect();
    desk.report();
    let compositor = Pid::from_raw(desk.pid() as i32).unwrap();
    kill_process(compositor, Signal::STOP).unwrap();
    app.flush();
    for (stream, command) in streams.iter_mut().zip(commands) {
        writeln!(stream, "{}", serde_json::to_string(command).unwrap()).unwrap();
    }
    kill_process(compositor, Signal::CONT).unwrap();
    for stream in streams {
        BufReader::new(stream).read_line(&mut String::new()).unwrap();
    }
}

#[test]
fn a_press_goes_to_what_a_commit_of_the_same_turn_brought_under_the_pointer() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let below = window_at(&desk, &mut app, "below", (100., 100.), (100, 100), GREEN);
    let above = window_at(&desk, &mut app, "above", (100., 100.), (100, 100), BLUE);
    point(&desk, 150., 150.);
    app.sync();
    app.forget();
    above.surface.attach(None, 0, 0);
    above.surface.commit();
    in_one_turn(&desk, &app, &[Command::Button { code: LEFT, pressed: true }]);
    app.sync();
    let events = app.told(&app.pointer);
    let of = |name: &str| events.iter().position(|event| event.starts_with(name)).unwrap();
    assert!(events[of("Enter")].contains(&format!("{:?}", below.surface.id())));
    assert!(of("Enter") < of("Button"));
}

#[test]
fn an_app_hears_of_every_motion_of_one_turn() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (100., 100.), (100, 100), GREEN);
    point(&desk, 150., 150.);
    app.sync();
    app.forget();
    in_one_turn(&desk, &app, &[Command::Pointer { x: 160., y: 150. }, Command::Pointer { x: 170., y: 150. }]);
    app.sync();
    assert_eq!(motions(&app), 2);
}
