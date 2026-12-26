//! How windows come, go and are minimized: `docs/research/gnome/windows.md`.

use dwerg_comp::control::Command;
use dwerg_test::{Desk, Image};
use wayland_client::Proxy;
use wayland_protocols_wlr::foreign_toplevel::v1::client::zwlr_foreign_toplevel_manager_v1::ZwlrForeignToplevelManagerV1;

use crate::windows::{
    BLUE, RED, app, click,
    client::{App, Window},
    ms, plain, rgba, shell, window_at,
};

/// Opens a window as an app does, in the middle of the display.
pub fn open(app: &mut App, size: (i32, i32), color: u32, parent: Option<&Window>) -> Window {
    let window = app.bare_window();
    window.toplevel.set_parent(parent.map(|parent| &parent.toplevel));
    app.paint(&window.surface, size, color);
    window.surface.commit();
    app.sync();
    window
}

fn blue(image: &Image) -> Option<[f64; 4]> {
    // While it fades there is more of it than of what is behind.
    let pixels = image.pixels.chunks(4).enumerate().filter(|(_, pixel)| pixel[2] > 0x40 && pixel[2] > pixel[0] + 20);
    let at = pixels.map(|(i, _)| (i as u32 % image.width, i as u32 / image.width));
    let (columns, rows): (Vec<_>, Vec<_>) = at.unzip();
    let (left, top) = (*columns.iter().min()?, *rows.iter().min()?);
    let (right, bottom) = (columns.iter().max()? + 1, rows.iter().max()? + 1);
    Some([left, top, right - left, bottom - top].map(f64::from))
}

#[test]
fn a_window_grows_from_its_lower_edge_and_shrinks_as_it_goes() {
    let desk = Desk::start(&["1280x800"]);
    plain(&desk);
    let mut app = app(&desk);
    let window = open(&mut app, (400, 200), BLUE, None);
    let rest = [440., 300., 400., 200.];
    desk.advance(ms(25));
    let [left, top, width, height] = blue(&desk.capture(1)).unwrap();
    assert!((40. ..399.).contains(&width) && (20. ..199.).contains(&height), "{width} {height}");
    assert!((left + width / 2. - 640.).abs() <= 1. && (top + height - 500.).abs() <= 1., "{left} {top}");
    desk.advance(ms(150));
    assert_eq!(desk.capture(1).bounds(rgba(BLUE)), Some(rest));

    // Its app has let go of everything, and the last picture is still there.
    window.toplevel.destroy();
    window.xdg.destroy();
    window.surface.destroy();
    app.sync();
    desk.advance(ms(75));
    let [left, top, width, height] = blue(&desk.capture(1)).unwrap();
    assert!((320. ..396.).contains(&width) && (160. ..198.).contains(&height), "{width} {height}");
    assert!((left + width / 2. - 640.).abs() <= 1. && (top + height / 2. - 400.).abs() <= 1., "{left} {top}");
    desk.advance(ms(100));
    assert_eq!(blue(&desk.capture(1)), None);
}

#[test]
fn a_window_whose_app_ends_goes_as_well() {
    let desk = Desk::start(&["1280x800"]);
    let mut ends = app(&desk);
    open(&mut ends, (400, 200), BLUE, None);
    desk.advance(ms(200));
    drop(ends);
    desk.until("the window is gone", |report| report.windows.is_empty());
    desk.advance(ms(60));
    assert!(blue(&desk.capture(1)).is_some_and(|[.., height]| height < 200.));
    desk.advance(ms(150));
    assert_eq!(blue(&desk.capture(1)), None);
}

#[test]
fn a_window_that_goes_stays_under_the_one_in_front_of_it() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let lower = open(&mut app, (400, 200), BLUE, None);
    let below = window_at(&desk, &mut app, "below", (400., 250.), (500, 300), RED);
    desk.advance(ms(200));
    assert_eq!(blue(&desk.capture(1)), None, "it is covered");
    lower.toplevel.destroy();
    app.sync();
    desk.advance(ms(75));
    assert_eq!(blue(&desk.capture(1)), None);
    drop(below);
}

#[test]
fn a_dialog_unfolds_from_its_middle() {
    let desk = Desk::start(&["1280x800"]);
    plain(&desk);
    let mut app = app(&desk);
    let parent = window_at(&desk, &mut app, "app", (240., 100.), (800, 600), RED);
    let dialog = open(&mut app, (400, 200), BLUE, Some(&parent));
    desk.advance(ms(40));
    let [left, top, width, height] = blue(&desk.capture(1)).unwrap();
    assert_eq!((left, width), (440., 400.));
    assert!((20. ..199.).contains(&height) && (top + height / 2. - 400.).abs() <= 1., "{top} {height}");
    desk.advance(ms(100));
    assert_eq!(desk.capture(1).bounds(rgba(BLUE)), Some([440., 300., 400., 200.]));
    assert!(dialog.surface.is_alive());
}

#[test]
fn a_minimized_window_goes_to_the_corner_and_comes_back_from_there() {
    let desk = Desk::start(&["1280x800"]);
    plain(&desk);
    let mut app = app(&desk);
    let window = open(&mut app, (400, 200), BLUE, None);
    desk.advance(ms(200));
    window.toplevel.set_minimized();
    app.sync();
    desk.advance(ms(60));
    let [left, top, width, height] = blue(&desk.capture(1)).unwrap();
    assert!(left < 420. && top < 290. && width < 380. && height < 190., "{left} {top} {width} {height}");
    assert!((left / 440. - width / 400.).abs() < 0.02, "it goes straight to the corner: {left} {width}");
    desk.advance(ms(400));
    assert_eq!(blue(&desk.capture(1)), None);

    // It comes back from there, and turns where it is when it is sent away again.
    let mut shell = shell(&desk);
    shell.bind::<ZwlrForeignToplevelManagerV1>();
    shell.sync();
    let handle = shell.heard.listed[0].clone();
    handle.activate(&shell.seat);
    shell.sync();
    desk.advance(ms(60));
    let [left, .., width, _] = blue(&desk.capture(1)).unwrap();
    assert!((1. ..440.).contains(&left) && (10. ..400.).contains(&width), "{left} {width}");
    handle.set_minimized();
    shell.sync();
    let [turned, ..] = blue(&desk.capture(1)).unwrap();
    assert!((turned - left).abs() < 60., "{left} {turned}");
    desk.advance(ms(900));
    assert_eq!(blue(&desk.capture(1)), None);
    handle.activate(&shell.seat);
    shell.sync();
    desk.advance(ms(500));
    assert_eq!(desk.capture(1).bounds(rgba(BLUE)), Some([440., 300., 400., 200.]));
}

#[test]
fn with_reduced_motion_windows_only_fade() {
    let desk = Desk::start(&["1280x800"]);
    desk.control(&Command::Settings { toml: "[motion]\nreduced = true".into() });
    let mut app = app(&desk);
    let window = open(&mut app, (400, 200), BLUE, None);
    let rest = [440., 300., 400., 200.];
    let fades = || {
        desk.advance(ms(40));
        let image = desk.capture(1);
        let full = image.at(640, 400) == rgba(BLUE);
        assert!(!full && blue(&image) == Some(rest), "{:?}", blue(&image));
    };
    fades();
    desk.advance(ms(200));
    window.toplevel.set_minimized();
    app.sync();
    fades();
}

#[test]
fn the_pointer_has_a_window_that_opens_under_it_and_none_that_is_minimized() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    desk.control(&Command::Pointer { x: 460., y: 310. });
    let window = open(&mut app, (400, 200), BLUE, None);
    desk.advance(ms(200));
    app.sync();
    assert_eq!(app.last(&app.pointer, "Enter").map(|_| ()), Some(()), "without a motion");
    app.forget();
    window.toplevel.set_minimized();
    app.sync();
    desk.advance(ms(20));
    let [left, top, ..] = blue(&desk.capture(1)).unwrap();
    click(&desk, left + 20., top + 20.);
    app.sync();
    assert!(app.last(&app.pointer, "Leave").is_some() && app.last(&app.pointer, "Button").is_none());
}

#[test]
fn an_app_hears_where_the_pointer_is_on_its_window_once_that_is_at_rest() {
    // A frame is drawn long before it is seen.
    let desk = Desk::start(&["1280x800+takes=4x6"]);
    let mut app = app(&desk);
    desk.control(&Command::Pointer { x: 500., y: 350. });
    // The motion ends at another moment between two frames each time.
    for _ in 0..6 {
        desk.advance(ms(3));
        app.forget();
        let window = open(&mut app, (400, 200), BLUE, None);
        desk.advance(ms(300));
        app.sync();
        let told = app.told(&app.pointer);
        let last = told.iter().rfind(|event| event.contains("surface_x"));
        assert!(last.is_some_and(|event| event.contains("surface_x: 60.0, surface_y: 50.0")), "{told:?}");
        window.toplevel.destroy();
        window.xdg.destroy();
        window.surface.destroy();
        app.sync();
        desk.advance(ms(300));
    }
}
