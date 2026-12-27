//! What places itself: toasts as Steam makes them, and other programs that pick their own spot.

use dwerg_test::Desk;
use x11rb::protocol::{
    Event,
    xproto::{AtomEnum, ConfigureWindowAux, ConnectionExt as _},
};

use super::{
    KEY_A, at,
    client::{Place, X11App, x11_app},
    key, number, open,
    sizes::{QUARTER, TWICE, monitors, near, on},
};
use crate::windows::{BLUE, GREEN, RED, app, client, ms, window_at};

const YELLOW: u32 = 0xffe5_a50a;
const FULL: [&str; 2] = ["_NET_WM_STATE_FULLSCREEN", ""];
/// The size of a toast, how far it is from the edges, and how far from the next, in points of X11.
const TOAST: (i32, i32) = (120, 40);
const MARGIN: i32 = 10;
const GAP: i32 = 6;

/// What the toasts are over.
#[derive(Clone, Copy, PartialEq)]
enum Over {
    Desktop,
    X11,
    Wayland,
}

/// One of the displays that X11 has.
struct Monitor {
    place: Place,
    /// The number of the output, its size in pixels, and how many of them one point of X11 is.
    output: u32,
    size: (f64, f64),
    pixels: f64,
}

/// The first display has the largest scale, and the second is in X11 twice.
fn all(app: &X11App, desk: &Desk, scale: f64) -> Vec<Monitor> {
    desk.until("X11 knows both", |_| monitors(app).len() == 3);
    let there = monitors(app).into_iter().map(|(_, place, _)| {
        let first = (place.0, place.1) == (0, 0);
        let (output, size) = if first { (1, (800., 600.)) } else { (2, (640., 480.)) };
        Monitor { place, output, size, pixels: if first { 1. } else { 1. / scale } }
    });
    there.collect()
}

/// Whether a corner is at the right, and whether it is at the bottom.
type Corner = (bool, bool);

/// The place in X11 of a toast that has this many others below it, or above it at the top, and is so high by now.
fn corner(on: &Monitor, (right, bottom): Corner, others: i32, height: i32) -> [i32; 4] {
    let (left, top, width, whole) = on.place;
    let [left, top] = [left, top].map(i32::from);
    let [width, whole] = [width, whole].map(i32::from);
    let away = MARGIN + others * (TOAST.1 + GAP);
    let x = if right { left + width - MARGIN - TOAST.0 } else { left + MARGIN };
    let y = if bottom { top + whole - away - height } else { top + away };
    [x, y, TOAST.0, height]
}

/// The same on the output, in its pixels: as far from its edges.
fn shown(on: &Monitor, (right, bottom): Corner, others: i32, height: i32) -> [f64; 4] {
    let [width, height, margin, away] =
        [TOAST.0, height, MARGIN, MARGIN + others * (TOAST.1 + GAP)].map(|side| f64::from(side) * on.pixels);
    let x = if right { on.size.0 - margin - width } else { margin };
    let y = if bottom { on.size.1 - away - height } else { away };
    [x, y, width, height]
}

/// Shows what they are over, which has the keyboard, and gives the Wayland windows of it.
fn lies_below(desk: &Desk, game: &X11App, wayland: &mut client::App, scale: f64, over: Over) -> Vec<client::Window> {
    let places = [(20., (800. / scale) as i32, (600. / scale) as i32), (800. / scale + 20., 640, 480)];
    if over == Over::Wayland {
        return places
            .map(|(x, width, height)| {
                let window = window_at(desk, wayland, "wayland", (x, 20.), (100, 100), BLUE);
                window.toplevel.set_fullscreen(None);
                wayland.sync();
                wayland.ack(&window.xdg);
                wayland.paint(&window.surface, (width, height), BLUE);
                window.surface.commit();
                wayland.sync();
                desk.advance(ms(1000));
                window
            })
            .into();
    }
    for (title, (x, ..)) in ["left", "right"].into_iter().zip(places) {
        let window = game.window(title, (0, 0, 100, 100), BLUE);
        game.configure(window, &at((x * scale) as i32, 150));
        open(desk, game, window, title);
        if over == Over::X11 {
            game.ask_state(window, true, FULL);
            desk.advance(ms(1000));
        }
    }
    Vec::new()
}

/// Steam says that its toasts take no keyboard and are above, in no list, and shows them small and out of place first.
fn toast(app: &X11App, managed: bool, color: u32) -> u32 {
    if !managed {
        return app.menu("toast", (0, 0, 10, 10), color);
    }
    let window = app.window("toast", (0, 0, 10, 10), color);
    app.numbers(window, AtomEnum::WM_HINTS.into(), AtomEnum::WM_HINTS, &[1, 0, 0, 0, 0, 0, 0, 0, 0]);
    let states = ["_NET_WM_STATE_ABOVE", "_NET_WM_STATE_SKIP_TASKBAR", "_NET_WM_STATE_SKIP_PAGER"];
    app.atoms(window, "_NET_WM_STATE", &states);
    app.show(window);
    window
}

/// Three toasts go from corner to corner. The last one of them slides in, and its edge that is at the others stays.
fn toasts_are_in_their_corners(over: Over, outputs: [&str; 2], scale: f64) {
    let desk = Desk::start(&outputs);
    let (steam, game, mut wayland) = (x11_app(&desk), x11_app(&desk), app(&desk));
    let monitors = all(&steam, &desk, scale);
    let _below = lies_below(&desk, &game, &mut wayland, scale, over);
    let windows = desk.report().windows;
    for managed in [true, false] {
        let colors = [RED, GREEN, YELLOW];
        let toasts = colors.map(|color| toast(&steam, managed, color));
        for monitor in &monitors {
            for to in [(false, false), (true, false), (false, true), (true, true)] {
                let goes = |others: usize, height: i32| {
                    let [x, y, width, height] = corner(monitor, to, others as i32, height);
                    let place = ConfigureWindowAux::new().x(x).y(y).width(width as u32).height(height as u32);
                    steam.configure(toasts[others], &place);
                    let wanted = shown(monitor, to, others as i32, height);
                    let what = format!(
                        "toast {others} at {wanted:?} of output {} for {:?} in X11, managed: {managed}, {outputs:?}",
                        monitor.output, monitor.place
                    );
                    desk.until(&what, |_| near(on(&desk, monitor.output, colors[others]), wanted, 2.));
                    assert_eq!(steam.place(toasts[others]), (x as i16, y as i16, width as u16, height as u16));
                };
                goes(0, TOAST.1);
                goes(1, TOAST.1);
                for height in [8, 24, TOAST.1] {
                    goes(2, height);
                }
            }
        }
        steam.events();
        game.events();
        key(&desk, KEY_A);
        let heard = steam.events();
        assert!(!heard.iter().any(|event| matches!(event, Event::KeyPress(_) | Event::FocusIn(_))), "{heard:?}");
        let types = game.events().iter().any(|event| matches!(event, Event::KeyPress(_)));
        assert_eq!(types, over != Over::Wayland, "the keyboard is where it was");
        assert_eq!(number(&desk, "toast"), None);
        assert_eq!(desk.report().windows, windows, "it is in no list, and the others are in their order");
        for toast in toasts {
            steam.connection.destroy_window(toast).unwrap();
        }
        steam.sync();
        desk.settle();
    }
}

#[test]
fn toasts_are_in_their_corners_on_the_desktop_at_twice_the_scale() {
    toasts_are_in_their_corners(Over::Desktop, TWICE, 2.);
}

#[test]
fn toasts_are_in_their_corners_over_a_fullscreen_x11_window_at_twice_the_scale() {
    toasts_are_in_their_corners(Over::X11, TWICE, 2.);
}

#[test]
fn toasts_are_in_their_corners_over_a_fullscreen_wayland_window_at_twice_the_scale() {
    toasts_are_in_their_corners(Over::Wayland, TWICE, 2.);
}

#[test]
fn toasts_are_in_their_corners_on_the_desktop_at_a_quarter_more() {
    toasts_are_in_their_corners(Over::Desktop, QUARTER, 1.25);
}

#[test]
fn toasts_are_in_their_corners_over_a_fullscreen_x11_window_at_a_quarter_more() {
    toasts_are_in_their_corners(Over::X11, QUARTER, 1.25);
}

#[test]
fn toasts_are_in_their_corners_over_a_fullscreen_wayland_window_at_a_quarter_more() {
    toasts_are_in_their_corners(Over::Wayland, QUARTER, 1.25);
}

/// What says by its type or by itself that it is no ordinary window is where it puts itself, never has the keyboard, and has
/// nothing around it.
#[test]
fn programs_that_place_themselves_are_where_they_want_to_be() {
    let desk = Desk::start(&["800x600"]);
    let app = x11_app(&desk);
    let window = app.window("it", (0, 0, 200, 100), BLUE);
    app.configure(window, &at(50, 60));
    open(&desk, &app, window, "it");
    for (name, kind, bare) in [
        ("splash", "_NET_WM_WINDOW_TYPE_SPLASH", false),
        ("conky", "_NET_WM_WINDOW_TYPE_DOCK", false),
        ("widget", "_NET_WM_WINDOW_TYPE_DESKTOP", false),
        ("pet", "_NET_WM_WINDOW_TYPE_NORMAL", true),
        ("tray menu", "_NET_WM_WINDOW_TYPE_POPUP_MENU", true),
    ] {
        let its = if bare {
            app.menu(name, (400, 300, 100, 80), GREEN)
        } else {
            let its = app.window(name, (0, 0, 100, 80), GREEN);
            app.atoms(its, "_NET_WM_WINDOW_TYPE", &[kind]);
            app.configure(its, &at(400, 300));
            app.show(its);
            its
        };
        for step in 0..6 {
            let (x, y) = (400 + 13 * step, 300 + 7 * step);
            app.configure(its, &at(x, y));
            let wanted = Some([f64::from(x), f64::from(y), 100., 80.]);
            desk.until(&format!("the {name} is at {wanted:?}"), |_| on(&desk, 1, GREEN) == wanted);
        }
        app.events();
        key(&desk, KEY_A);
        let typed = app.events().into_iter().find_map(|event| match event {
            Event::KeyPress(key) => Some(key.event),
            _ => None,
        });
        assert_eq!((typed, number(&desk, name)), (Some(window), None), "{name}");
        app.connection.destroy_window(its).unwrap();
        app.sync();
        desk.until("it is gone", |_| on(&desk, 1, GREEN).is_none());
    }
}
