//! What goes wrong in X11 costs the X11 apps and nothing else.

use std::time::Instant;

use dwerg_comp::control::{Command, X11Fault};
use dwerg_test::{Desk, probe};
use rustix::process::{Pid, Signal, kill_process};
use x11rb::{
    connection::Connection as _,
    protocol::xproto::{AtomEnum, ConnectionExt as _, PropMode},
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};

use super::{
    at,
    client::{X11App, display, x11_app},
    number, open, seen,
};
use crate::windows::{BLUE, GREEN, RED, app, ms, window_at};

const YELLOW: u32 = 0xffe5_a50a;

/// The process of Xwayland.
fn xwayland(desk: &Desk) -> Option<u32> {
    let is_it = |pid: &u32| std::fs::read_to_string(format!("/proc/{pid}/comm")).is_ok_and(|name| name == "Xwayland\n");
    probe::children(desk.pid()).into_iter().find(is_it)
}

fn signal(process: u32, signal: Signal) {
    kill_process(Pid::from_raw(process as i32).unwrap(), signal).unwrap();
}

fn with_a_window(desk: &Desk) -> X11App {
    let app = x11_app(desk);
    let window = app.window("x11", (0, 0, 200, 100), BLUE);
    app.configure(window, &at(20, 20));
    open(desk, &app, window, "x11");
    assert_eq!(seen(desk, BLUE), Some([20., 20., 200., 100.]));
    app
}

#[test]
fn xwayland_starts_with_the_first_app_and_again_after_its_end() {
    let desk = Desk::start(&["800x600"]);
    desk.settle();
    assert_eq!(xwayland(&desk), None, "nobody needs it");
    let _app = with_a_window(&desk);
    let first = xwayland(&desk).unwrap();
    signal(first, Signal::KILL);
    desk.until("its windows are gone", |report| report.windows.is_empty());
    desk.advance(ms(1000));
    assert_eq!(seen(&desk, BLUE), None);
    let _next = with_a_window(&desk);
    assert_ne!(xwayland(&desk), Some(first));
}

#[test]
fn xwayland_ends_some_time_after_its_last_app() {
    let desk = Desk::start(&["800x600"]);
    let app = with_a_window(&desk);
    let first = xwayland(&desk).unwrap();
    std::thread::sleep(ms(2500));
    app.sync();
    assert_eq!(xwayland(&desk), Some(first), "an app is there");
    drop(app);
    desk.until("it has ended", |_| xwayland(&desk).is_none());
    let next = with_a_window(&desk);
    let second = xwayland(&desk).unwrap();
    assert_ne!(second, first);
    // One that comes while it ends, and that it takes no more, is the first of the one after.
    drop(next);
    signal(second, Signal::STOP);
    let name = display(&desk);
    let comes = std::thread::spawn(move || RustConnection::connect(Some(&name)));
    std::thread::sleep(ms(200));
    signal(second, Signal::KILL);
    let _last = comes.join().unwrap().unwrap();
    assert_ne!(xwayland(&desk), Some(second));
}

#[test]
fn xwayland_ends_too_when_its_only_app_was_there_for_a_moment() {
    let desk = Desk::start(&["800x600"]);
    drop(x11_app(&desk));
    assert!(xwayland(&desk).is_some());
    desk.until("it has ended", |_| xwayland(&desk).is_none());
}

#[test]
fn desktops_beside_each_other_have_a_display_each() {
    let desks = [0; 3].map(|_| Desk::start(&["800x600"]));
    let mut names = desks.each_ref().map(display);
    names.sort();
    assert!(names.windows(2).all(|two| two[0] != two[1]), "{names:?}");
    let _apps = desks.each_ref().map(with_a_window);
}

/// Breaks X11 in some way with three windows open, and looks how much longer than without that it is until the desktop
/// answers and draws: `most` seconds.
fn costs_only_x11(most: f64, breaks: impl Fn(&Desk, &X11App, [u32; 2])) {
    let mut desk = Desk::start(&["800x600"]);
    let mut wayland = app(&desk);
    let window = window_at(&desk, &mut wayland, "wayland", (400., 300.), (200, 100), GREEN);
    let mut took = Vec::new();
    for _ in 0..2 {
        let app = with_a_window(&desk);
        let more = [("y11", 200), ("z11", 400)].map(|(title, y)| {
            let window = app.window(title, (0, 0, 100, 100), RED);
            app.configure(window, &at(20, y));
            open(&desk, &app, window, title);
            window
        });
        let before = xwayland(&desk).unwrap();
        let mut draws = |breaks: &dyn Fn()| {
            let begin = Instant::now();
            breaks();
            for color in [YELLOW, GREEN] {
                wayland.paint(&window.surface, (200, 100), color);
                window.surface.commit();
                wayland.sync();
                assert_eq!(seen(&desk, color), Some([400., 300., 200., 100.]));
            }
            begin.elapsed().as_secs_f64()
        };
        let whole = draws(&|| {});
        took.push(draws(&|| breaks(&desk, &app, more)) - whole);
        let _next = with_a_window(&desk);
        assert_ne!(xwayland(&desk), Some(before));
        assert!(desk.report().windows.iter().any(|(_, app, _)| app == "wayland") && desk.is_alive());
        signal(xwayland(&desk).unwrap(), Signal::KILL);
        desk.until("only the Wayland window is left", |report| report.windows.len() == 1);
        desk.advance(ms(1000));
    }
    // The machine may have had something else to do in one of them.
    assert!(took.iter().any(|took| *took < most), "the desktop stood still for {took:?} seconds");
}

#[test]
fn a_panic_of_the_window_manager_costs_the_x11_apps_only() {
    costs_only_x11(1., |desk, _, _| {
        desk.control(&Command::BreakX11(X11Fault::Panic));
        assert_eq!(number(desk, "x11"), None);
    });
}

/// What Xwayland has sent by then is still read.
#[test]
fn a_panic_with_more_requests_behind_it_costs_the_x11_apps_only() {
    costs_only_x11(1., |desk, app, more| {
        desk.control(&Command::BreakX11(X11Fault::NextRequest));
        for window in more {
            app.connection.clear_area(false, window, 0, 0, 0, 0).unwrap();
        }
        // Nobody may be left to answer.
        app.connection.flush().unwrap();
        desk.until("it is ended", |report| report.windows.len() == 1);
    });
}

#[test]
fn an_xwayland_that_does_not_answer_costs_the_x11_apps_only() {
    costs_only_x11(1., |desk, _, _| {
        signal(xwayland(desk).unwrap(), Signal::STOP);
        desk.control(&Command::BreakX11(X11Fault::Hang));
        desk.until("it is ended", |report| report.windows.len() == 1);
    });
}

/// Xwayland lets nobody but the window manager have the X server for itself.
#[test]
fn an_app_that_wants_the_x_server_for_itself_stops_nobody() {
    let desk = Desk::start(&["800x600"]);
    let app = with_a_window(&desk);
    let before = xwayland(&desk);
    app.connection.grab_server().unwrap();
    app.sync();
    let other = x11_app(&desk);
    let window = other.window("other", (0, 0, 100, 100), RED);
    other.configure(window, &at(20, 200));
    open(&desk, &other, window, "other");
    assert_eq!(seen(&desk, RED), Some([20., 200., 100., 100.]));
    assert_eq!(xwayland(&desk), before);
}

/// The desktop asks nothing of it, so nobody waits.
#[test]
fn an_xwayland_that_stands_still_is_replaced_for_the_next_app() {
    costs_only_x11(1., |desk, _, _| signal(xwayland(desk).unwrap(), Signal::STOP));
}

/// What a client writes about its windows can be anything.
#[test]
fn nonsense_in_every_property_and_message_does_not_end_x11() {
    let desk = Desk::start(&["800x600"]);
    let app = with_a_window(&desk);
    let before = xwayland(&desk);
    let named = app.connection.list_properties(app.root).unwrap().reply().unwrap().atoms;
    let supported = app.property(app.root, "_NET_SUPPORTED");
    let more = ["WM_PROTOCOLS", "WM_STATE", "WM_CHANGE_STATE", "_MOTIF_WM_HINTS", "_NET_WM_USER_TIME", "_NET_WM_PID"];
    let more = more.into_iter().chain(["_GTK_FRAME_EXTENTS", "_NET_WM_WINDOW_TYPE", "_NET_WM_ICON", "UTF8_STRING"]);
    let messages = ["WL_SURFACE_ID", "WL_SURFACE_SERIAL", "_NET_CLOSE_WINDOW", "_NET_MOVERESIZE_WINDOW", "XdndEnter"];
    let more = more.chain(messages).chain(["XdndPosition", "XdndDrop", "XdndSelection"]).map(|name| app.atom(name));
    // The names that every server has are the first ones, those of windows among them.
    let mut names = (1..=68).chain(named).chain(supported).chain(more).collect::<Vec<_>>();
    names.push(app.connection.intern_atom(false, b"\xff\xfe\x80").unwrap().reply().unwrap().atom);
    let text = app.atom("UTF8_STRING");
    let words = [[0; 40], [u32::MAX; 40], [0x8000_0000; 40], [0x7fff_ffff; 40], [1; 40]];
    for (round, words) in words.iter().enumerate() {
        let title = format!("nonsense {round}");
        let window = app.window(&title, (0, 0, 100, 50), RED);
        for shown in [false, true] {
            for name in &names {
                for kind in
                    [AtomEnum::CARDINAL.into(), AtomEnum::ATOM.into(), AtomEnum::WM_SIZE_HINTS.into(), text, *name]
                {
                    for length in [0, 1, 3, 18, 40] {
                        let _ =
                            app.connection.change_property32(PropMode::REPLACE, window, *name, kind, &words[..length]);
                    }
                    let _ = app.connection.change_property8(PropMode::REPLACE, window, *name, kind, b"\xff\xfe\0\x80");
                }
            }
            if !shown {
                app.show(window);
            }
            desk.frame();
        }
        for name in names.iter().filter(|name| **name != app.atom("_NET_CLOSE_WINDOW")) {
            app.message(window, *name, words[..5].try_into().unwrap());
        }
        app.sync();
        desk.frame();
        app.connection.destroy_window(window).unwrap();
        app.sync();
        desk.frame();
        assert!(!desk.log().contains("panicked"), "in round {round}");
    }
    assert_eq!(xwayland(&desk), before);
    assert_eq!(seen(&desk, BLUE).map(|place| [place[2], place[3]]), Some([200., 100.]));
}
