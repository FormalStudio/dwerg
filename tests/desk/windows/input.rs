//! What the pointer and the fingers tell windows, however often the picture changes meanwhile.

use std::{
    io::{BufRead, BufReader, Write},
    os::unix::net::UnixStream,
};

use dwerg_comp::control::{Command, Touch};
use dwerg_test::Desk;
use rustix::process::{Pid, Signal, kill_process};
use wayland_client::{Proxy, protocol::wl_surface::WlSurface};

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

#[test]
fn each_finger_belongs_to_what_it_was_put_on() {
    let desk = Desk::start(&["640x480"]);
    let mut first = app(&desk);
    let left = window_at(&desk, &mut first, "first", (100., 100.), (100, 100), GREEN);
    let mut second = app(&desk);
    let right = window_at(&desk, &mut second, "second", (400., 100.), (100, 100), BLUE);
    // A palm rests on the empty desktop.
    desk.touch(Touch::Down { finger: 0, x: 300., y: 400. });
    desk.touch(Touch::Down { finger: 1, x: 110., y: 120. });
    desk.touch(Touch::Down { finger: 2, x: 420., y: 130. });
    desk.touch(Touch::Move { finger: 1, x: 420., y: 120. });
    desk.touch(Touch::Up { finger: 0 });
    desk.touch(Touch::Move { finger: 2, x: 430., y: 130. });
    desk.touch(Touch::Up { finger: 1 });
    desk.touch(Touch::Up { finger: 2 });
    let heard = |app: &mut App| {
        app.sync();
        let events = app.told(&app.touch).into_iter().filter(|event| *event != "Frame");
        events.map(|event| event.split_once(", time").map_or(event, |(name, _)| name).to_owned()).collect::<Vec<_>>()
    };
    let (of_first, of_second) = (heard(&mut first), heard(&mut second));
    let of = |app: &App, name: &str| app.last(&app.touch, name).unwrap().to_owned();
    assert_eq!((of_first.len(), of_second.len()), (3, 3));
    assert!(of(&first, "Down").contains(&format!("{:?}", left.surface.id())));
    assert!(of(&first, "Motion").contains("id: 1, x: 320.0, y: 20.0"), "{}", of(&first, "Motion"));
    assert!(of(&second, "Down").contains(&format!("{:?}", right.surface.id())));
    assert!(of(&second, "Motion").contains("id: 2, x: 30.0, y: 30.0"), "{}", of(&second, "Motion"));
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

/// What the pointer is on may be destroyed with its surface in one turn, after which nothing can be said of it.
#[test]
fn the_pointer_leaves_what_goes_while_its_surface_is_there() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (100., 100.), (100, 100), GREEN);
    // The client has let go of the surface when it hears of it, so the event may not name it any more.
    let leaves = |app: &mut App, surface: &WlSurface, destroy: &dyn Fn()| {
        app.sync();
        assert!(app.last(&app.pointer, "Enter").unwrap().contains(&format!("{:?}", surface.id())));
        app.forget();
        destroy();
        in_one_turn(&desk, app, &[]);
        app.sync();
        let events = app.told(&app.pointer);
        let of = |name: &str| events.iter().position(|event| event.starts_with(name));
        of("Leave").is_some_and(|leave| of("Enter").is_none_or(|enter| leave < enter))
    };
    point(&desk, 150., 150.);
    let popup = app.bare_popup(Some(&window.xdg), &app.below((50, 50), (40, 30, 10, 10)));
    app.show_popup(&popup, (50, 50), BLUE);
    let gone = leaves(&mut app, &popup.surface, &|| {
        popup.popup.destroy();
        popup.xdg.destroy();
        popup.surface.destroy();
    });
    assert!(gone, "a popup");

    let part = app.surface();
    let role = app.subcompositor.get_subsurface(&part, &window.surface, &app.handle, ());
    role.set_position(40, 40);
    app.paint(&part, (50, 50), BLUE);
    part.commit();
    window.surface.commit();
    let gone = leaves(&mut app, &part, &|| {
        role.destroy();
        part.destroy();
    });
    assert!(gone, "a subsurface");

    let gone = leaves(&mut app, &window.surface, &|| {
        window.toplevel.destroy();
        window.xdg.destroy();
        window.surface.destroy();
    });
    assert!(gone, "a window");
}
