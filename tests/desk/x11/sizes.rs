//! One size of text for displays of different scales: windows are drawn for the largest and shrunk on the others, and a game
//! has the display's own pixels.

use dwerg_comp::control::Command;
use dwerg_test::{Desk, Image};
use x11rb::{
    connection::Connection as _,
    protocol::{
        Event,
        randr::ConnectionExt as _,
        xproto::{ConfigureWindowAux, ConnectionExt as _, CreateGCAux, ImageFormat},
    },
};

use super::{
    at, button,
    client::{Place, X11App, x11_app},
    is_framed, open, pointer,
};
use crate::windows::{BLUE, GREEN, RED, ms, rgba};

/// 400x300 and 640x480 points of the desktop, side by side.
pub(super) const TWICE: [&str; 2] = ["800x600*2", "640x480"];
/// 640x480 each.
pub(super) const QUARTER: [&str; 2] = ["800x600*1.25", "640x480"];

/// The displays that X11 has: name, place, and whether it is the primary one.
pub(super) fn monitors(app: &X11App) -> Vec<(String, Place, bool)> {
    let all = app.connection.randr_get_monitors(app.root, true).unwrap().reply().unwrap().monitors;
    let mut all: Vec<_> = all
        .into_iter()
        .map(|it| {
            let name = app.connection.get_atom_name(it.name).unwrap().reply().unwrap().name;
            (String::from_utf8(name).unwrap(), (it.x, it.y, it.width, it.height), it.primary)
        })
        .collect();
    all.sort();
    all
}

/// Where a colour is on an output, in its pixels. What shines through behind a window can round it by one.
pub(super) fn on(desk: &Desk, output: u32, color: u32) -> Option<[f64; 4]> {
    desk.frame();
    let (mut image, color) = (desk.capture(output), rgba(color));
    for pixel in image.pixels.as_chunks_mut::<4>().0 {
        if pixel.iter().zip(color).all(|(is, wanted)| is.abs_diff(wanted) <= 1) {
            *pixel = color;
        }
    }
    image.bounds(color)
}

pub(super) fn near(is: Option<[f64; 4]>, wanted: [f64; 4], by: f64) -> bool {
    is.is_some_and(|is| is.iter().zip(wanted).all(|(is, wanted)| (is - wanted).abs() <= by))
}

/// Most toolkits read it once, when they start.
#[test]
fn the_first_app_finds_the_size_of_text() {
    let desks = [0; 4].map(|_| Desk::start(&TWICE));
    for desk in &desks {
        let app = x11_app(desk);
        let said = app.property_text(app.root, "RESOURCE_MANAGER");
        assert!(said.contains("Xft.dpi:\t192\n"), "{said:?}");
    }
}

#[test]
fn an_app_inherits_the_desktop_pointer_and_its_changes() {
    use x11rb::protocol::xfixes::ConnectionExt as _;
    let desk = Desk::start(&TWICE);
    let app = x11_app(&desk);
    let window = app.window("pointer", (0, 0, 200, 100), BLUE);
    app.configure(window, &at(100, 100));
    open(&desk, &app, window, "pointer");
    pointer(&desk, 80., 70.);
    app.connection.xfixes_query_version(5, 0).unwrap().reply().unwrap();
    let width = || app.connection.xfixes_get_cursor_image().unwrap().reply().unwrap().width;
    desk.until("the inherited pointer is drawn for scale two", |_| width() >= 40);
    desk.control(&Command::Settings { toml: "appearance.cursor-size = 32\nappearance.cursor = 'Adwaita'".into() });
    desk.until("the app can read the selected pointer theme and size", |_| {
        let resources = app.property_text(app.root, "RESOURCE_MANAGER");
        resources.contains("Xcursor.size:\t64\n") && resources.contains("Xcursor.theme:\tAdwaita\n")
    });
}

#[test]
fn the_primary_display_can_arrive_after_xwayland_has_started() {
    let desk = Desk::start(&[QUARTER[0]]);
    let app = x11_app(&desk);
    let primary = |name| monitors(&app).iter().any(|(output, _, primary)| output == name && *primary);
    desk.until("the first display is primary", |_| primary("HEADLESS-1"));
    desk.control(&Command::Settings { toml: "[[display]]\nmodel = 'Headless 2'\nprimary = true".into() });
    desk.control(&Command::Connect { output: QUARTER[1].into() });
    desk.until("the new display is primary at its own pixels", |_| primary("HEADLESS-2"));
    let window = app.window("game", (0, 0, 640, 480), BLUE);
    open(&desk, &app, window, "game");
    assert_eq!(on(&desk, 2, BLUE), Some([0., 0., 640., 480.]));
    assert_eq!(on(&desk, 1, BLUE), None);
}

#[test]
fn a_display_of_a_smaller_scale_is_there_at_both_sizes() {
    let desk = Desk::start(&TWICE);
    let app = x11_app(&desk);
    desk.until("X11 knows the primary one", |_| monitors(&app).iter().any(|(.., primary)| *primary));
    let wanted = [
        ("HEADLESS-1", (0, 0, 800, 600), true),
        ("HEADLESS-2", (0, 960, 640, 480), false),
        ("HEADLESS-2-windows", (800, 0, 1280, 960), false),
    ];
    assert_eq!(monitors(&app), wanted.map(|(name, place, primary)| (name.to_owned(), place, primary)));
    assert_eq!(app.property(app.root, "_NET_WORKAREA"), [0, 0, 2080, 1440]);
    let resources = app.property_text(app.root, "RESOURCE_MANAGER");
    assert!(resources.contains("Xft.dpi:\t192\n") && resources.contains("Xcursor.size:\t48\n"), "{resources}");
}

/// A picture in which each point differs from the next.
fn pattern(x: u32, y: u32) -> u32 {
    let side = |at: u32| 40 + (at * 37) % 176;
    side(x) << 16 | side(y) << 8 | side(x + 2 * y)
}

fn draws_pattern(app: &X11App, window: u32, (width, height): (u32, u32)) {
    let context = app.connection.generate_id().unwrap();
    app.connection.create_gc(context, window, &CreateGCAux::new()).unwrap();
    for y in 0..height {
        let row: Vec<u8> = (0..width).flat_map(|x| pattern(x, y).to_le_bytes()).collect();
        let (width, y) = (width as u16, y as i16);
        app.connection.put_image(ImageFormat::Z_PIXMAP, window, context, width, 1, 0, y, 0, 24, &row).unwrap();
    }
    app.sync();
}

fn rgb(color: u32) -> [f64; 3] {
    [16, 8, 0].map(|by| f64::from(color >> by & 0xff))
}

fn differs(image: &Image, size: (u32, u32), wanted: impl Fn(u32, u32) -> [f64; 3]) -> f64 {
    let points = (0..size.1).flat_map(|y| (0..size.0).map(move |x| (x, y)));
    let by = points.map(|(x, y)| {
        let is = image.at(x, y);
        wanted(x, y).iter().zip(is).map(|(wanted, is)| (wanted - f64::from(is)).abs()).fold(0., f64::max)
    });
    by.fold(0., f64::max)
}

#[test]
fn a_picture_is_the_apps_own_on_one_display_and_shrunk_once_on_the_other() {
    own_and_shrunk(&Desk::start(&TWICE));
}

#[test]
fn a_picture_that_the_gpu_of_the_smaller_display_cannot_read_is_shrunk_there_too() {
    let desk = Desk::start(&[TWICE[0], "640x480+gpu=1"]);
    desk.control(&Command::Unread(1));
    own_and_shrunk(&desk);
}

/// On the larger scale the picture is what the app drew, and on the smaller one that is shrunk once.
fn own_and_shrunk(desk: &Desk) {
    let app = x11_app(desk);
    let window = app.window("it", (0, 0, 200, 120), BLUE);
    app.configure(window, &at(100, 100));
    open(desk, &app, window, "it");
    draws_pattern(&app, window, (200, 120));
    desk.advance(ms(100));
    // Its corners are round.
    let there = desk.capture(1).part((120, 120, 160, 80));
    assert_eq!(differs(&there, (160, 80), |x, y| rgb(pattern(x + 20, y + 20))), 0.);

    app.configure(window, &at(1000, 200));
    draws_pattern(&app, window, (200, 120));
    desk.advance(ms(500));
    let there = desk.capture(2).part((110, 110, 80, 40));
    let mean = |x: u32, y: u32| {
        let four =
            [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(right, down)| rgb(pattern(20 + 2 * x + right, 20 + 2 * y + down)));
        [0, 1, 2].map(|i| four.iter().map(|color| color[i]).sum::<f64>() / 4.)
    };
    let by = differs(&there, (80, 40), mean);
    assert!(by <= 1., "by {by}");
}

/// Where a menu is that its app opens at a point of X11, by the side of a window that is maximised or not.
#[test]
fn a_menu_is_at_its_window_on_both_displays() {
    for (outputs, scale) in [(TWICE, 2.), (QUARTER, 1.25)] {
        let desk = Desk::start(&outputs);
        let app = x11_app(&desk);
        for (output, own) in [(1, scale), (2, 1.)] {
            let shrinks = scale / own;
            let window = app.window("it", (0, 0, 300, 200), BLUE);
            let left: i16 = if output == 1 { 0 } else { 800 };
            app.configure(window, &at(i32::from(left) + 100, 100));
            open(&desk, &app, window, "it");
            for maximised in [false, true] {
                app.ask_state(window, maximised, ["_NET_WM_STATE_MAXIMIZED_VERT", "_NET_WM_STATE_MAXIMIZED_HORZ"]);
                desk.advance(ms(1000));
                let (x, y, width, height) = app.place(window);
                let (right, below) = (x + width as i16 - 60, y + height as i16 - 40);
                for (x, y) in [(x, y), (right, y), (x, below), (right, below)] {
                    let menu = app.menu("menu", (x, y, 60, 40), GREEN);
                    let wanted = [f64::from(x - left) / shrinks, f64::from(y) / shrinks, 60. / shrinks, 40. / shrinks];
                    desk.until("the menu is there", |_| on(&desk, output, GREEN).is_some());
                    let is = on(&desk, output, GREEN);
                    assert!(near(is, wanted, 1.), "{outputs:?} {output} {maximised}: {is:?} for {wanted:?}");
                    // Its app hears of the pointer where it has drawn.
                    let (from, middle) = (if output == 1 { 0. } else { f64::from(left) / scale }, [30., 20.]);
                    app.events();
                    pointer(
                        &desk,
                        from + (f64::from(x - left) + middle[0]) / scale,
                        (f64::from(y) + middle[1]) / scale,
                    );
                    button(&desk, true);
                    button(&desk, false);
                    desk.settle();
                    let pressed = app.events().into_iter().find_map(|event| match event {
                        Event::ButtonPress(press) => Some((press.event, press.event_x, press.event_y)),
                        _ => None,
                    });
                    assert_eq!(pressed, Some((menu, 30, 20)), "{outputs:?} {output} {maximised}");
                    app.connection.destroy_window(menu).unwrap();
                    app.sync();
                    desk.until("the menu is gone", |_| on(&desk, output, GREEN).is_none());
                }
            }
            app.connection.destroy_window(window).unwrap();
            app.sync();
            desk.advance(ms(1000));
        }
    }
}

#[test]
fn a_window_goes_over_the_border_with_one_size_and_without_a_jump() {
    let desk = Desk::start(&TWICE);
    let app = x11_app(&desk);
    let window = app.window("it", (0, 0, 200, 100), BLUE);
    app.configure(window, &at(500, 100));
    open(&desk, &app, window, "it");
    pointer(&desk, 260., 60.);
    button(&desk, true);
    app.sync();
    app.connection.ungrab_pointer(x11rb::CURRENT_TIME).unwrap();
    app.ask(window, "_NET_WM_MOVERESIZE", [520, 120, 8, 1, 1]);
    for x in (260..=460).step_by(20) {
        pointer(&desk, f64::from(x), 60.);
        desk.advance(ms(50));
        let left = f64::from(x - 10);
        let both = (on(&desk, 1, BLUE), on(&desk, 2, BLUE));
        let seen = |from: f64, to: f64| (from < to).then_some((from, to));
        let first = seen(left * 2., (left * 2. + 200.).min(800.));
        let second = seen((left - 400.).max(0.), left + 100. - 400.);
        assert_eq!(both.0.map(|it| (it[0], it[0] + it[2])), first, "at {x}");
        assert_eq!(both.1.map(|it| (it[0], it[0] + it[2])), second, "at {x}");
        assert!(
            both.0.is_none_or(|it| (it[1], it[3]) == (100., 100.))
                && both.1.is_none_or(|it| (it[1], it[3]) == (50., 50.))
        );
    }
    button(&desk, false);
    desk.advance(ms(500));
    assert_eq!(app.place(window), (900, 100, 200, 100));
}

/// Its picture is larger than the window is on the desktop, which is no shadow of its own.
#[test]
fn a_window_has_a_frame_at_every_scale() {
    for outputs in [TWICE, QUARTER] {
        let desk = Desk::start(&outputs);
        let app = x11_app(&desk);
        let window = app.window("it", (0, 0, 300, 200), BLUE);
        open(&desk, &app, window, "it");
        assert_eq!(is_framed(&desk, app.place(window)), (true, true), "{outputs:?}");
    }
}

/// What an app asks for is the size of its own part, and the place of the whole.
#[test]
fn a_title_bar_is_as_high_as_on_other_windows() {
    for (outputs, scale) in [(TWICE, 2.), (QUARTER, 1.25)] {
        let bar = 46. * scale;
        let desk = Desk::start(&outputs);
        let app = x11_app(&desk);
        let window = app.titled("it", (0, 0, 300, 200), BLUE);
        app.configure(window, &at(100, 60));
        open(&desk, &app, window, "it");
        let is = |x: i16, y: f64, (width, height): (u16, u16)| {
            desk.advance(ms(500));
            app.sync();
            let place = app.place(window);
            assert_eq!((place.0, place.2, place.3), (x, width, height), "{outputs:?}");
            assert!((f64::from(place.1) - y - bar).abs() <= 1., "{place:?} for {outputs:?}");
            assert_eq!(app.property(window, "_NET_FRAME_EXTENTS"), [0, 0, bar.round() as u32, 0]);
            // There is a line inside its edge.
            let wanted = [f64::from(x), y + bar, width.into(), height.into()];
            assert!(near(on(&desk, 1, BLUE), wanted, 2. * scale + 1.), "{:?} for {outputs:?}", on(&desk, 1, BLUE));
            place
        };
        is(100, 60., (300, 200));
        app.configure(window, &at(120, 80).width(320).height(180));
        let place = is(120, 80., (320, 180));
        for width in [330, 340, 351, 320] {
            app.configure(window, &ConfigureWindowAux::new().width(width));
            desk.advance(ms(100));
        }
        assert_eq!(is(120, 80., (320, 180)), place, "it has moved");
    }
}

/// A game is told the display's own pixels, and draws no more.
#[test]
fn a_fullscreen_window_has_the_pixels_of_its_display() {
    const FULL: [&str; 2] = ["_NET_WM_STATE_FULLSCREEN", ""];
    for (outputs, below) in [(TWICE, 960), (QUARTER, 600)] {
        let desk = Desk::start(&outputs);
        let app = x11_app(&desk);
        let window = app.window("game", (0, 0, 320, 240), BLUE);
        app.configure(window, &at(840, 40));
        open(&desk, &app, window, "game");
        let (before, seen) = (app.place(window), on(&desk, 2, BLUE));
        app.ask_state(window, true, FULL);
        desk.advance(ms(1000));
        assert_eq!(app.place(window), (0, below, 640, 480), "{outputs:?}");
        draws_pattern(&app, window, (640, 480));
        desk.advance(ms(100));
        assert_eq!(differs(&desk.capture(2), (640, 480), |x, y| rgb(pattern(x, y))), 0.);

        // Its menu is a part of its picture.
        let menu = app.menu("menu", (100, below + 50, 80, 60), GREEN);
        desk.until("the menu is there", |_| on(&desk, 2, GREEN).is_some());
        assert_eq!(on(&desk, 2, GREEN), Some([100., 50., 80., 60.]));
        app.connection.destroy_window(menu).unwrap();
        app.events();
        pointer(&desk, f64::from(before.0) / 2. + 400., 200.);
        let (offset, y) = (desk.report().pointer.0 - if outputs == TWICE { 400. } else { 640. }, 200);
        button(&desk, true);
        button(&desk, false);
        desk.settle();
        let pressed = app.events().into_iter().find_map(|event| match event {
            Event::ButtonPress(press) => Some((press.event_x, press.event_y)),
            _ => None,
        });
        assert_eq!(pressed, Some((offset as i16, y)));

        app.connection.clear_area(false, window, 0, 0, 0, 0).unwrap();
        app.ask_state(window, false, FULL);
        desk.advance(ms(1000));
        assert_eq!((app.place(window), on(&desk, 2, BLUE)), (before, seen), "{outputs:?}");
    }
}

/// Many a game without decorations asks for no more than the size and the place of a display.
#[test]
fn a_window_that_covers_a_display_by_its_size_is_fullscreen_there() {
    const FULL: &str = "_NET_WM_STATE_FULLSCREEN";
    let desk = Desk::start(&TWICE);
    let app = x11_app(&desk);
    desk.until("X11 knows both", |_| monitors(&app).len() == 3);
    let there = monitors(&app).into_iter().find(|(_, place, _)| (place.2, place.3) == (640, 480)).unwrap().1;
    let all = Some([0., 0., 640., 480.]);
    let covering = at(there.0.into(), there.1.into()).width(640).height(480);

    let window = app.window("covers", there, BLUE);
    open(&desk, &app, window, "covers");
    assert_eq!((app.place(window), on(&desk, 2, BLUE), app.is(window, FULL)), (there, all, true));
    app.connection.destroy_window(window).unwrap();
    app.sync();

    let window = app.window("small", (0, 0, 200, 100), GREEN);
    open(&desk, &app, window, "small");
    assert!(on(&desk, 1, GREEN).is_some() && !app.is(window, FULL));
    app.configure(window, &covering);
    desk.advance(ms(1000));
    assert_eq!((app.place(window), on(&desk, 2, GREEN), app.is(window, FULL)), (there, all, true));
    app.configure(window, &at(100, 100).width(200).height(100));
    desk.advance(ms(1000));
    assert!(!app.is(window, FULL), "it covers none any more");

    // It has the size, and then goes there.
    app.configure(window, &at(100, 100).width(640).height(480));
    desk.advance(ms(1000));
    assert!(!app.is(window, FULL), "it lies on no display");
    app.configure(window, &at(there.0.into(), there.1.into()));
    desk.advance(ms(1000));
    assert_eq!((app.place(window), on(&desk, 2, GREEN), app.is(window, FULL)), (there, all, true));
    app.configure(window, &at(100, 100).width(200).height(100));
    desk.advance(ms(1000));

    app.configure(window, &covering);
    app.ask_state(window, true, [FULL, ""]);
    app.configure(window, &at(100, 100).width(200).height(100));
    desk.advance(ms(1000));
    assert_eq!((app.place(window), app.is(window, FULL)), (there, true), "it has asked for it");
}

/// The primary display is the one for games, and what puts itself there has the size and the corner that it has elsewhere.
#[test]
fn a_toast_in_the_corner_for_games_is_in_the_corner() {
    let desk = Desk::start(&["640x480", "800x600*2"]);
    let app = x11_app(&desk);
    desk.until("X11 knows the primary one", |_| monitors(&app).iter().any(|(.., primary)| *primary));
    let primary = monitors(&app).into_iter().find(|(.., primary)| *primary).unwrap().1;
    assert_eq!(primary, (0, 0, 640, 480));
    app.menu("toast", (640 - 200 - 20, 480 - 100 - 20, 200, 100), RED);
    desk.until("the toast is there", |_| on(&desk, 1, RED).is_some());
    assert_eq!(on(&desk, 1, RED), Some([640. - 110., 480. - 60., 100., 50.]));
    // One that the desktop places is put with the other windows, and hears of that.
    let window = app.window("it", (0, 0, 200, 100), BLUE);
    app.configure(window, &at(20, 20));
    open(&desk, &app, window, "it");
    assert_eq!(on(&desk, 1, BLUE), Some([10., 10., 100., 50.]));
    let (x, y, ..) = app.place(window);
    assert_eq!((x, y), (20, 480 + 20));
}

/// The scale stays while a window is open, since its app has read it, and nothing moves for a link that only drops.
#[test]
fn a_display_that_is_waited_for_stays_in_x11() {
    let desk = Desk::start(&TWICE);
    let app = x11_app(&desk);
    let window = app.window("it", (0, 0, 200, 100), BLUE);
    app.configure(window, &at(900, 100));
    open(&desk, &app, window, "it");
    let (before, place) = (monitors(&app), app.place(window));
    desk.control(&Command::Lose { output: 2 });
    desk.advance(ms(500));
    assert_eq!((monitors(&app), app.place(window)), (before, place));
}

/// Nobody tells a menu that the displays are others now, so it keeps its size and its place in X11. The first display is there
/// at its own pixels as before.
#[test]
fn a_menu_stays_where_it_is_in_x11_when_a_display_comes() {
    let desk = Desk::start(&["640x480"]);
    let app = x11_app(&desk);
    let menu = app.menu("menu", (300, 200, 80, 60), GREEN);
    desk.until("it is there", |_| on(&desk, 1, GREEN) == Some([300., 200., 80., 60.]));
    desk.control(&Command::Connect { output: "800x600*2".into() });
    desk.until("X11 knows both", |_| monitors(&app).len() == 3);
    desk.advance(ms(1000));
    assert_eq!((on(&desk, 1, GREEN), app.place(menu)), (Some([300., 200., 80., 60.]), (300, 200, 80, 60)));
    app.configure(menu, &at(400, 100).width(120).height(40));
    desk.until("it is larger", |_| on(&desk, 1, GREEN) == Some([400., 100., 120., 40.]));
}

/// Xwayland changes no display for an app that wants a smaller mode, and stretches its picture instead.
#[test]
fn a_game_with_a_smaller_mode_fills_the_display() {
    let desk = Desk::start(&["800x600"]);
    let app = x11_app(&desk);
    let randr = |mode_of: (u16, u16)| {
        let all = app.connection.randr_get_screen_resources_current(app.root).unwrap().reply().unwrap();
        let mode = all.modes.iter().find(|mode| (mode.width, mode.height) == mode_of).expect("no such mode").id;
        let rotation = x11rb::protocol::randr::Rotation::ROTATE0;
        app.connection
            .randr_set_crtc_config(all.crtcs[0], 0, all.config_timestamp, 0, 0, mode, rotation, &all.outputs[..1])
            .unwrap()
            .reply()
            .unwrap();
    };
    randr((640, 480));
    let window = app.bare("game", (0, 0, 640, 480), BLUE);
    app.show(window);
    for _ in 0..3 {
        desk.until("it fills the display", |_| on(&desk, 1, BLUE) == Some([0., 0., 800., 600.]));
        app.connection.clear_area(false, window, 0, 0, 0, 0).unwrap();
        app.sync();
        desk.advance(ms(100));
    }
    assert_eq!(app.place(window), (0, 0, 640, 480));
}
