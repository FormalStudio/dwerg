//! Corners, shadows and hairlines: what an app has not drawn it gets, and what it has drawn stays as it is.

use dwerg_comp::control::{Command, Level};
use dwerg_protocol::client::dwerg_surface_v1::{Attach, Driver, Kind};
use dwerg_test::{Desk, Image, Role, golden};
use wayland_client::protocol::wl_output::Transform;
use wayland_protocols::{
    ext::background_effect::v1::client::ext_background_effect_manager_v1::ExtBackgroundEffectManagerV1,
    wp::viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter},
    xdg::shell::client::xdg_toplevel::ResizeEdge,
};

use crate::{
    tiling::sizes,
    windows::{
        BLUE, GREEN, LEFT, RED, app,
        client::{App, Window},
        ms, rgba, shell, window_at,
    },
};

const SIZE: (i32, i32) = (200, 150);
/// Where the upper left corner of every window here is.
const AT: (i32, i32) = (100, 80);
/// The width of the shadow that some of them draw.
const MARGIN: i32 = 20;

type Part = (i32, i32, i32, i32);
type Pixels = fn(i32, i32) -> u32;
/// Where a pixel of a buffer is in its picture.
type Place = fn(i32, i32) -> (i32, i32);
/// What happens to a window once it is there.
type Then<'a> = &'a dyn Fn(&Desk, &mut App, &Window);
type Rounding = fn(f64) -> f64;

/// A colour that is seen through, multiplied by its alpha.
fn faint(color: u32, alpha: f64) -> u32 {
    let part = |shift: u32| (f64::from((color >> shift) & 0xff) * alpha).round() as u8;
    u32::from_be_bytes([(alpha * 255.).round() as u8, part(16), part(8), part(0)])
}

/// How far a pixel is outside a rectangle with these corner radii, from the upper left one, clockwise.
fn outside((x, y): (i32, i32), (width, height): (i32, i32), radius: [f64; 4]) -> f64 {
    let (w, h) = (f64::from(width) / 2., f64::from(height) / 2.);
    let (x, y) = (f64::from(x) + 0.5 - w, f64::from(y) + 0.5 - h);
    let r = radius[match (x < 0., y < 0.) {
        (true, true) => 0,
        (false, true) => 1,
        (false, false) => 2,
        (true, false) => 3,
    }];
    let (x, y) = (x.abs() - w + r, y.abs() - h + r);
    x.max(0.).hypot(y.max(0.)) + x.max(y).min(0.) - r
}

/// A window with a shadow of its own in a picture that is larger on each side.
fn shadowed(x: i32, y: i32, radius: [f64; 4]) -> u32 {
    match outside((x - MARGIN, y - MARGIN), SIZE, radius) {
        by if by <= -0.5 => BLUE,
        by if by < 0.5 => faint(BLUE, 0.5 - by),
        by => faint(0, (0.4 * (1. - by / f64::from(MARGIN - 1))).max(0.)),
    }
}

/// What an app draws and says of its window.
struct Drawn {
    name: &'static str,
    size: (i32, i32),
    pixels: fn(i32, i32) -> u32,
    geometry: Option<Part>,
    opaque: Option<Part>,
    blurred: Option<Part>,
    /// A second surface in it.
    part: Option<Part>,
    /// How large its picture is shown, when that is not one point for each pixel.
    shown: Option<(i32, i32)>,
}

const PLAIN: Drawn = Drawn {
    name: "plain",
    size: SIZE,
    pixels: |_, _| BLUE,
    geometry: None,
    opaque: None,
    blurred: None,
    part: None,
    shown: None,
};
const WIDE: (i32, i32) = (SIZE.0 + 2 * MARGIN, SIZE.1 + 2 * MARGIN);
const INSET: Option<Part> = Some((MARGIN, MARGIN, SIZE.0, SIZE.1));

fn open(desk: &Desk, app: &mut App, drawn: &Drawn) -> Window {
    desk.control(&Command::Wish {
        app: drawn.name.into(),
        place: Some((AT.0.into(), AT.1.into())),
        level: Level::Normal,
        listed: true,
        focus: true,
    });
    let window = app.bare_window();
    window.toplevel.set_app_id(drawn.name.into());
    let region = |(x, y, width, height): Part| {
        let region = app.compositor.create_region(&app.handle, ());
        region.add(x, y, width, height);
        region
    };
    if let Some((x, y, width, height)) = drawn.geometry {
        window.xdg.set_window_geometry(x, y, width, height);
    }
    if let Some(opaque) = drawn.opaque {
        window.surface.set_opaque_region(Some(&region(opaque)));
    }
    if let Some(blurred) = drawn.blurred {
        let effects: ExtBackgroundEffectManagerV1 = app.bind();
        effects.get_background_effect(&window.surface, &app.handle, ()).set_blur_region(Some(&region(blurred)));
    }
    if let Some((x, y, width, height)) = drawn.part {
        let part = app.surface();
        let role = app.subcompositor.get_subsurface(&part, &window.surface, &app.handle, ());
        role.set_position(x, y);
        app.paint(&part, (width, height), RED);
        part.commit();
    }
    if let Some((width, height)) = drawn.shown {
        let view = app.bind::<WpViewporter>().get_viewport(&window.surface, &app.handle, ());
        view.set_destination(width, height);
    }
    window.surface.attach(Some(&app.buffer(drawn.size, drawn.pixels)), 0, 0);
    window.surface.damage_buffer(0, 0, i32::MAX, i32::MAX);
    window.surface.commit();
    app.sync();
    desk.frame();
    window
}

fn round(desk: &Desk, on: bool) {
    desk.control(&Command::Settings { toml: format!("windows.round-corners = {on}") });
    desk.frame();
}

/// A picture of the desk without any frame, and one with.
fn both(desk: &Desk) -> [Image; 2] {
    [false, true].map(|on| {
        round(desk, on);
        desk.capture(1)
    })
}

/// Whether the outermost pixel of each corner, and one beside the middle of each edge, is different.
fn different([before, after]: &[Image; 2]) -> ([bool; 4], [bool; 4]) {
    let ((left, top), (width, height)) = (AT, SIZE);
    let (right, bottom) = (left + width - 1, top + height - 1);
    let is = |(x, y): (i32, i32)| before.at(x as u32, y as u32) != after.at(x as u32, y as u32);
    let (across, down) = (left + width / 2, top + height / 2);
    let corners = [(left, top), (right, top), (right, bottom), (left, bottom)];
    let beside = [(across, top - 2), (right + 2, down), (across, bottom + 2), (left - 2, down)];
    (corners.map(is), beside.map(is))
}

const ALL: [bool; 4] = [true; 4];
const NONE: [bool; 4] = [false; 4];

#[test]
fn a_window_gets_the_corners_and_the_shadow_that_its_app_did_not_draw() {
    let clients = [
        (PLAIN, ALL, ALL),
        (Drawn { opaque: Some((0, 0, SIZE.0, SIZE.1)), ..PLAIN }, ALL, ALL),
        (Drawn { name: "80%", pixels: |_, _| faint(BLUE, 0.8), ..PLAIN }, ALL, ALL),
        (
            Drawn {
                name: "round with a shadow",
                size: WIDE,
                pixels: |x, y| shadowed(x, y, [15.; 4]),
                geometry: INSET,
                ..PLAIN
            },
            NONE,
            NONE,
        ),
        (
            Drawn {
                name: "round at the top",
                size: WIDE,
                pixels: |x, y| shadowed(x, y, [12., 12., 0., 0.]),
                geometry: INSET,
                ..PLAIN
            },
            ALL,
            ALL,
        ),
        (
            Drawn {
                name: "a little round",
                size: WIDE,
                pixels: |x, y| shadowed(x, y, [4.; 4]),
                geometry: INSET,
                ..PLAIN
            },
            NONE,
            NONE,
        ),
        (
            Drawn {
                name: "a circle",
                pixels: |x, y| if outside((x, y), SIZE, [75.; 4]) < 0. { BLUE } else { 0 },
                ..PLAIN
            },
            NONE,
            NONE,
        ),
        (Drawn { name: "a part in its corner", part: Some((SIZE.0 - 60, SIZE.1 - 50, 60, 50)), ..PLAIN }, ALL, ALL),
        (
            Drawn {
                name: "blur over its own shadow",
                size: WIDE,
                pixels: |x, y| shadowed(x, y, [15.; 4]),
                geometry: INSET,
                blurred: Some((0, 0, WIDE.0, WIDE.1)),
                ..PLAIN
            },
            NONE,
            NONE,
        ),
    ];
    let desk = Desk::start(&["480x320"]);
    let mut app = app(&desk);
    for (drawn, corners, beside) in clients {
        let window = open(&desk, &mut app, &drawn);
        let pictures = both(&desk);
        assert_eq!(different(&pictures), (corners, beside), "{}", drawn.name);
        assert!((corners, beside) != (NONE, NONE) || pictures[0] == pictures[1], "{} is left alone", drawn.name);
        window.toplevel.destroy();
        window.xdg.destroy();
        window.surface.destroy();
        app.sync();
    }
}

/// Its picture is as large as the window it says, so only the middle of its edges tells.
#[test]
fn a_shadow_that_an_app_does_not_tell_of_is_left_alone() {
    let desk = Desk::start(&["480x320"]);
    let mut app = app(&desk);
    open(&desk, &mut app, &Drawn { size: WIDE, pixels: |x, y| shadowed(x, y, [0.; 4]), ..PLAIN });
    let [before, after] = both(&desk);
    assert!(before == after);
}

/// The browser puts a faint border inside its geometry. Its title bar is square just inside that border.
#[test]
fn the_square_title_bar_inside_a_translucent_border_is_rounded() {
    for (display, scale, gpu) in
        [("480x320", 1, false), ("960x640*2", 2, false), ("480x320", 1, true), ("960x640*2", 2, true)]
    {
        let desk = Desk::start(&[display]);
        let mut app = app(&desk);
        if gpu {
            desk.control(&Command::CornersByGpu { answers: true });
        }
        let browser = Drawn {
            size: WIDE,
            pixels: |x, y| {
                let (x, y) = (x - MARGIN, y - MARGIN);
                if (1..SIZE.0 - 1).contains(&x) && (1..SIZE.1 - 1).contains(&y) { BLUE } else { faint(0, 0.18) }
            },
            geometry: INSET,
            ..PLAIN
        };
        open(&desk, &mut app, &browser);
        if gpu {
            desk.until("the answer of the GPU", |report| report.corners == 1);
            desk.advance(ms(500));
        }
        let [before, after] = both(&desk);
        let (right, top) = ((AT.0 + SIZE.0) as u32 * scale, AT.1 as u32 * scale);
        let (x, y) = (right - 2 * scale, top + 2 * scale);
        assert_ne!(before.at(x, y), after.at(x, y), "the browser's title bar is clipped at {scale}x");
        assert_eq!(before.at(x, top + 30 * scale), after.at(x, top + 30 * scale), "the straight edge stays");
    }
}

/// What Helium 0.23 draws with square corners, by the alpha that was measured around them. `QUARTERS` is the scale of its
/// picture, times four.
fn browser<const QUARTERS: i32>(x: i32, y: i32) -> u32 {
    let at = |points: i32| points * QUARTERS / 4;
    match (x, y) {
        _ if (at(16)..at(216)).contains(&x) && (at(12)..at(172)).contains(&y) => BLUE,
        _ if y < at(100) => faint(0, 0.04),
        _ => faint(0, 0.29),
    }
}

/// The GPU mixes neighbouring pixels, and beside the outermost one of a corner is the app's own shadow.
#[test]
fn the_square_corners_of_a_browser_are_cut_at_every_scale_however_they_are_read() {
    let pictures: [(i32, Pixels); 5] =
        [(4, browser::<4>), (5, browser::<5>), (6, browser::<6>), (7, browser::<7>), (8, browser::<8>)];
    for (quarters, own) in pictures {
        let scale = f64::from(quarters) / 4.;
        let desk = Desk::start(&[&format!("{}x{}*{scale}", 480 * quarters / 4, 320 * quarters / 4)]);
        let mut app = app(&desk);
        for by_gpu in [false, true] {
            if by_gpu {
                desk.control(&Command::CornersByGpu { answers: true });
            }
            // One for this display, and one of an app that knows no scale.
            for (of, pixels) in [(quarters, own), (4, browser::<4> as Pixels)] {
                let reads = desk.report().corners;
                let window = open(
                    &desk,
                    &mut app,
                    &Drawn {
                        size: (232 * of / 4, 204 * of / 4),
                        shown: Some((232, 204)),
                        geometry: Some((16, 12, 200, 160)),
                        pixels,
                        ..PLAIN
                    },
                );
                desk.until("a reading", |report| report.corners > reads);
                desk.advance(ms(500));
                let [before, after] = both(&desk);
                let on = |points: i32| (points * quarters / 4) as u32;
                let (left, top, right, bottom) = (on(AT.0), on(AT.1), on(AT.0 + 200) - 1, on(AT.1 + 160) - 1);
                let what = format!("a picture of scale {} at {scale}, by the GPU: {by_gpu}", f64::from(of) / 4.);
                for (x, y) in [(left, top), (right, top), (right, bottom), (left, bottom)] {
                    assert_ne!(before.at(x, y), after.at(x, y), "the corner at {x}, {y} of {what}");
                }
                let middle = (left + right) / 2;
                assert_eq!(before.at(middle, top), after.at(middle, top), "the edge of {what}");
                window.toplevel.destroy();
                window.xdg.destroy();
                window.surface.destroy();
                app.sync();
                desk.frame();
            }
        }
    }
}

/// What `drawn` looks like after `then`, on a display whose scale is this many quarters.
fn look_of(quarters: i32, drawn: &Drawn, then: Then) -> Image {
    let desk = Desk::start(&[&format!("{}x{}*{}", 480 * quarters / 4, 320 * quarters / 4, f64::from(quarters) / 4.)]);
    let mut app = app(&desk);
    let window = open(&desk, &mut app, drawn);
    desk.advance(ms(500));
    then(&desk, &mut app, &window);
    desk.advance(ms(1000));
    desk.capture(1)
}

/// Asserts that two pictures are the same wherever a window of this radius is not.
fn assert_same_around([one, other]: [&Image; 2], (x, y, width, height): Part, radius: f64, what: &str) {
    for (px, py) in (0..one.height as i32).flat_map(|py| (0..one.width as i32).map(move |px| (px, py))) {
        if outside((px - x, py - y), (width, height), [radius; 4]) >= 1. {
            let [one, other] = [one, other].map(|image| image.at(px as u32, py as u32));
            assert_eq!(one, other, "{px}, {py} of {what}");
        }
    }
}

/// The alpha around Helium is that of a square window. Once its corners are cut there is one shadow, the same as around a
/// window that draws none.
#[test]
fn a_browser_whose_corners_are_cut_has_the_shadow_of_a_window_without_one() {
    let pictures: [(i32, Pixels); 5] =
        [(4, browser::<4>), (5, browser::<5>), (6, browser::<6>), (7, browser::<7>), (8, browser::<8>)];
    let focused = |_: &Desk, _: &mut App, _: &Window| {};
    let unfocused = |desk: &Desk, app: &mut App, _: &Window| {
        window_at(desk, app, "other", (340., 20.), (120, 110), RED);
    };
    for (quarters, pixels) in pictures {
        let on = |points: i32| points * quarters / 4;
        let own = Drawn {
            size: (on(232), on(204)),
            shown: Some((232, 204)),
            geometry: Some((16, 12, 200, 160)),
            pixels,
            ..PLAIN
        };
        let plain = Drawn { size: (200, 160), ..PLAIN };
        let states: [(&str, Then); 2] = [("in use", &focused), ("not in use", &unfocused)];
        for (state, then) in states {
            let [browser, plain] = [&own, &plain].map(|drawn| look_of(quarters, drawn, then));
            let place = (on(AT.0), on(AT.1), on(200), on(160));
            let what = format!("a browser {state} at {}", f64::from(quarters) / 4.);
            assert_same_around([&browser, &plain], place, 15. * f64::from(quarters) / 4., &what);
        }
    }
}

/// In the notch of a corner that the app rounded is a piece of its shadow, so the window has one radius all round.
#[test]
fn a_window_that_rounds_only_some_of_its_corners_gets_one_shape_and_one_shadow() {
    let own = Drawn { size: WIDE, pixels: |x, y| shadowed(x, y, [12., 12., 0., 0.]), geometry: INSET, ..PLAIN };
    let [own, plain] = [&own, &PLAIN].map(|drawn| look_of(4, drawn, &|_, _, _| {}));
    assert_same_around([&own, &plain], (AT.0, AT.1, SIZE.0, SIZE.1), 15., "a window that is round at the top");
}

/// Puts two windows into tiles with a gap around them, which `draw` draws in the size that is asked of them.
fn in_tiles(desk: &Desk, app: &mut App, gap: i32, draw: impl Fn(&App, &Window, (i32, i32))) {
    let toml = format!("tiling.layout = \"scrolling\"\ntiling.gap = {gap}\ntiling.outer-gap = {gap}");
    desk.control(&Command::Settings { toml });
    let mut windows = Vec::new();
    // The first one fills the desk until the second is there, and is drawn again after that.
    for opens in [true, true, false] {
        if opens {
            windows.push((app.bare_window(), 0));
        }
        for (window, answered) in &mut windows {
            let sizes = sizes(app, window);
            if sizes.len() == *answered {
                continue;
            }
            if *answered > 0 {
                app.ack(&window.xdg);
            }
            *answered = sizes.len();
            // Nothing is asked of one that may choose.
            let size = sizes.last().copied().filter(|size| *size != (0, 0));
            draw(app, window, size.unwrap_or((300, 300)));
            window.surface.commit();
        }
        app.sync();
        desk.advance(ms(2000));
    }
}

/// A browser is not told that it is a tile when there is space around it, and goes on drawing its shadow.
#[test]
fn a_browser_in_a_tile_has_the_shadow_of_a_window_without_one() {
    for scale in [1, 2] {
        let tiles = [true, false].map(|draws_shadow| {
            let desk = Desk::start(&[&format!("{}x{}*{scale}", 640 * scale, 400 * scale)]);
            let mut app = app(&desk);
            in_tiles(&desk, &mut app, 16, |app, window, (width, height)| {
                if draws_shadow {
                    window.xdg.set_window_geometry(16, 12, width, height);
                    app.paint_with(&window.surface, (width + 32, height + 44), |x, y| {
                        let inside = (16..16 + width).contains(&x) && (12..12 + height).contains(&y);
                        if inside { BLUE } else { faint(0, 0.29) }
                    });
                } else {
                    app.paint(&window.surface, (width, height), BLUE);
                }
            });
            (desk.capture(1), desk.report().places)
        });
        let [(browser, places), (plain, others)] = &tiles;
        assert_eq!(places, others);
        assert!(places.iter().all(|(_, place)| place[2] == 296.), "{places:?}");
        let radius = 15. * f64::from(scale);
        let places = places.iter().map(|(_, place)| place.map(|side| side as i32 * scale)).collect::<Vec<_>>();
        for (x, y) in (0..browser.height as i32).flat_map(|y| (0..browser.width as i32).map(move |x| (x, y))) {
            let is_around = |[left, top, width, height]: &[i32; 4]| {
                outside((x - left, y - top), (*width, *height), [radius; 4]) >= 1.
            };
            if places.iter().all(is_around) {
                let at = (x as u32, y as u32);
                assert_eq!(browser.at(at.0, at.1), plain.at(at.0, at.1), "{x}, {y} at {scale}");
            }
        }
    }
}

/// A red shadow, which nothing else on these desks is: Dwerg's own only takes light away.
fn red_around((x, y): (i32, i32), (left, top, right, bottom): Part) -> u32 {
    if (left..right).contains(&x) && (top..bottom).contains(&y) { BLUE } else { faint(0xffff_0000, 0.3) }
}

fn assert_nothing_red(image: &Image, what: &str) {
    let most = rgba(BLUE)[0].max(rgba(GREEN)[0]) + 2;
    for (x, y) in (0..image.height).flat_map(|y| (0..image.width).map(move |x| (x, y))) {
        assert!(image.at(x, y)[0] <= most, "the app's shadow at {x}, {y} of {what}");
    }
}

/// A browser whose tabs go a pixel further out than the rest where an edge lies between two, as its parts are each rounded
/// to pixels by themselves. Here that is so on every such side, and the tabs go over the middle of it.
fn tabs_around((x, y): (i32, i32), edges: Part, between: [bool; 4]) -> u32 {
    let (left, top, right, bottom) = edges;
    let is_tab = |at: i32, from: i32, to: i32| at < from + (to - from) * 3 / 5;
    let (across, down) = (is_tab(x, left, right), is_tab(y, top, bottom));
    let beside = [(x == left, down), (y == top, across), (x == right - 1, down), (y == bottom - 1, across)];
    let is_left = beside.iter().zip(between).any(|((is_last, is_tab), between)| between && *is_last && !is_tab);
    if is_left { faint(0xffff_0000, 0.3) } else { red_around((x, y), edges) }
}

/// The pixels of a picture that is stretched over `shown` points, and where the window in it is, each edge rounded to the
/// pixel that holds a part of it. The last is whether that edge lies between two pixels, from the left one, clockwise.
fn on_display(scale: f64, shown: (i32, i32), (x, y, width, height): Part) -> ((i32, i32), Part, [bool; 4]) {
    let on = |points: i32| f64::from(points) * scale;
    let (left, top) = (on(x).floor() as i32, on(y).floor() as i32);
    let (right, bottom) = (on(x + width).ceil() as i32, on(y + height).ceil() as i32);
    let between = [x, y, x + width, y + height].map(|edge| on(edge).fract() != 0.);
    ((on(shown.0).round() as i32, on(shown.1).round() as i32), (left, top, right, bottom), between)
}

/// Asserts that a window has Dwerg's shadow right beside each of its edges, and nothing of what is behind it.
fn assert_no_gap(image: &Image, behind: [u8; 4], (left, top, right, bottom): Part, what: &str) {
    let (across, down) = ((left + right) / 2, (top + bottom) / 2);
    for (dx, dy, edge) in [(-1, 0, across - left), (1, 0, right - across), (0, -1, down - top), (0, 1, bottom - down)] {
        let at = |by: i32| image.at((across + dx * by) as u32, (down + dy * by) as u32);
        // The shadow of the window beside it can lie on it, and makes it a little darker.
        let first = (0..).find(|by| at(*by)[2] < 175).unwrap();
        assert!((edge - 1..=edge + 2).contains(&first), "the edge at {dx}, {dy} of {what} is {first} away, not {edge}");
        let (beside, light) = (at(first), |color: [u8; 4]| color[..3].iter().map(|part| i32::from(*part)).sum::<i32>());
        assert!(light(beside) < light(behind), "{beside:?} beside the edge at {dx}, {dy} of {what}");
    }
}

/// The top of this window is at 16.25 pixels on a display at 125%. The app fills that row under its tabs only.
#[test]
fn no_part_of_a_row_of_an_apps_shadow_is_left_beside_its_tabs() {
    for quarters in [5, 6, 7] {
        let scale = f64::from(quarters) / 4.;
        let desk = Desk::start(&[&format!("{}x{}*{scale}", 480 * quarters / 4, 320 * quarters / 4)]);
        let mut app = app(&desk);
        window_at(&desk, &mut app, "behind", (-60., -60.), (600, 440), GREEN);
        for by_gpu in [false, true] {
            if by_gpu {
                desk.control(&Command::CornersByGpu { answers: true });
            }
            for (inset, more) in [(13, 0), (13, 1), (14, 2), (15, 3)] {
                let (width, height) = (202 + more, 150 + more);
                let (shown, geometry) = ((width + 32, height + 32), (inset, inset, width, height));
                let window = open(&desk, &mut app, &Drawn { size: shown, geometry: Some(geometry), ..PLAIN });
                let view = app.bind::<WpViewporter>().get_viewport(&window.surface, &app.handle, ());
                view.set_destination(shown.0, shown.1);
                let (size, edges, between) = on_display(scale, shown, geometry);
                app.paint_with(&window.surface, size, |x, y| tabs_around((x, y), edges, between));
                window.surface.commit();
                app.sync();
                desk.advance(ms(1500));
                let what = format!("{width}x{height} from {inset} at {scale}, by the GPU: {by_gpu}");
                let image = desk.capture(1);
                assert_nothing_red(&image, &what);
                let on = |points: i32| (f64::from(points) * scale).round() as i32;
                let (left, top) = (on(AT.0), on(AT.1));
                assert_no_gap(&image, rgba(GREEN), (left, top, left + on(width), top + on(height)), &what);
                window.toplevel.destroy();
                window.xdg.destroy();
                window.surface.destroy();
                app.sync();
                desk.advance(ms(500));
            }
        }
    }
}

/// A window of 202 by 150 points, 13 from the corner of its picture, with something green behind it. At 125% each of its
/// edges lies between two pixels, and the upper one goes through row 100 of the display.
const BETWEEN: ((i32, i32), Part) = ((234, 182), (13, 13, 202, 150));

fn between(desk: &Desk, app: &mut App) -> (Window, WpViewport) {
    window_at(desk, app, "behind", (-60., -60.), (600, 440), GREEN);
    let (shown, geometry) = BETWEEN;
    let window = open(desk, app, &Drawn { size: shown, geometry: Some(geometry), ..PLAIN });
    let view = app.bind::<WpViewporter>().get_viewport(&window.surface, &app.handle, ());
    view.set_destination(shown.0, shown.1);
    (window, view)
}

/// Draws a picture of which one part is said to be different.
fn redraw(app: &mut App, window: &Window, size: (i32, i32), pixels: impl Fn(i32, i32) -> u32, part: Part) {
    window.surface.attach(Some(&app.buffer(size, pixels)), 0, 0);
    window.surface.damage_buffer(part.0, part.1, part.2, part.3);
    window.surface.commit();
    app.sync();
}

/// The same when what was filled from one end to the other is so no more. It is left out at once, and shown again once it
/// is filled and its app has stopped drawing there. How often it is read stays as it was.
#[test]
fn a_row_that_an_app_gives_back_to_its_shadow_is_left_out_at_once() {
    for by_gpu in [false, true] {
        let desk = Desk::start(&["600x400*1.25"]);
        let mut app = app(&desk);
        if by_gpu {
            desk.control(&Command::CornersByGpu { answers: true });
        }
        let (window, _view) = between(&desk, &mut app);
        let (size, edges, _) = on_display(1.25, BETWEEN.0, BETWEEN.1);
        let filled = |x, y| red_around((x, y), edges);
        // Right of the middle, where none of the points is.
        let tabs = |x, y| tabs_around((x, y), edges, [false, true, false, false]);
        let (whole, row) = ((0, 0, size.0, size.1), (edges.0, edges.1, edges.2 - edges.0, 1));
        let is_shown = |image: &Image| image.at(300, 100) == rgba(BLUE);
        let what = |when: &str| format!("the window {when}, by the GPU: {by_gpu}");
        redraw(&mut app, &window, size, filled, whole);
        desk.advance(ms(1500));
        let reads = desk.report().corners;
        redraw(&mut app, &window, size, filled, whole);
        desk.until("a reading", |report| report.corners > reads);
        desk.advance(ms(200));
        let image = desk.capture(1);
        assert!(is_shown(&image), "the row that the app filled is its own, by the GPU: {by_gpu}");
        assert_nothing_red(&image, &what("that is filled"));

        let reads = desk.report().corners;
        redraw(&mut app, &window, size, tabs, row);
        desk.frame();
        assert_nothing_red(&desk.capture(1), &what("in the next frame"));
        assert_eq!(desk.report().corners, reads, "it is too soon to read it");
        desk.advance(ms(1500));
        assert_nothing_red(&desk.capture(1), &what("later"));
        assert_eq!(desk.report().corners, reads + 1);

        redraw(&mut app, &window, size, filled, row);
        desk.advance(ms(2500));
        assert!(is_shown(&desk.capture(1)), "it is filled again, by the GPU: {by_gpu}");
        let reads = desk.report().corners;
        desk.advance(ms(3000));
        assert_eq!(desk.report().corners, reads, "none at rest");

        for frame in 0..80 {
            redraw(&mut app, &window, size, filled, whole);
            desk.frame();
            if frame > 10 {
                assert!(!is_shown(&desk.capture(1)), "it blinks in frame {frame}, by the GPU: {by_gpu}");
            }
        }
        desk.advance(ms(2500));
        assert!(is_shown(&desk.capture(1)), "it is quiet, by the GPU: {by_gpu}");
        assert!((2..=4).contains(&(desk.report().corners - reads)), "{} readings", desk.report().corners - reads);
    }
}

/// The edges of these sizes are equally far from whole pixels, so the GPU reads the same of each. The new geometry is known
/// before the new picture is laid, and only a smaller window is filled in the old one as well.
#[test]
fn a_row_that_an_app_fills_is_shown_after_a_resize_without_another_commit() {
    let desk = Desk::start(&["600x400*1.25"]);
    let mut app = app(&desk);
    desk.control(&Command::CornersByGpu { answers: true });
    let (window, view) = between(&desk, &mut app);
    for width in [202, 206, 202] {
        let (shown, geometry) = ((width + 32, 182), (13, 13, width, 150));
        let (size, edges, _) = on_display(1.25, shown, geometry);
        let reads = desk.report().corners;
        window.xdg.set_window_geometry(13, 13, width, 150);
        view.set_destination(shown.0, shown.1);
        redraw(&mut app, &window, size, |x, y| red_around((x, y), edges), (0, 0, size.0, size.1));
        desk.until("a reading", |report| report.corners > reads);
        desk.advance(ms(1500));
        let image = desk.capture(1);
        assert_eq!(image.at(300, 100), rgba(BLUE), "the row that the app filled, {width} wide");
        assert_nothing_red(&image, &format!("the window {width} wide"));
    }
}

/// One pixel of this picture is two of the display, whose row at the edge is mixed from rows 7 and 8 of it. In a buffer that
/// is turned those can be columns, and be counted from the other side.
#[test]
fn a_row_is_looked_at_again_when_any_pixel_that_is_mixed_into_it_was_drawn() {
    const WIDE: i32 = 150;
    const HIGH: i32 = 115;
    const TURNS: [(Transform, Place); 8] = [
        (Transform::Normal, |x, y| (x, y)),
        (Transform::_90, |x, y| (WIDE - 1 - y, x)),
        (Transform::_180, |x, y| (WIDE - 1 - x, HIGH - 1 - y)),
        (Transform::_270, |x, y| (y, HIGH - 1 - x)),
        (Transform::Flipped, |x, y| (WIDE - 1 - x, y)),
        (Transform::Flipped90, |x, y| (y, x)),
        (Transform::Flipped180, |x, y| (x, HIGH - 1 - y)),
        (Transform::Flipped270, |x, y| (WIDE - 1 - y, HIGH - 1 - x)),
    ];
    for (by_gpu, (turn, place)) in [false, true].into_iter().flat_map(|by_gpu| TURNS.map(|turn| (by_gpu, turn))) {
        let desk = Desk::start(&["600x400*1.25"]);
        let mut app = app(&desk);
        if by_gpu {
            desk.control(&Command::CornersByGpu { answers: true });
        }
        window_at(&desk, &mut app, "behind", (-60., -60.), (600, 440), GREEN);
        let geometry = Some((13, 13, 206, 155));
        let window = open(&desk, &mut app, &Drawn { size: (240, 184), geometry, ..PLAIN });
        let view = app.bind::<WpViewporter>().get_viewport(&window.surface, &app.handle, ());
        view.set_destination(240, 184);
        window.surface.set_buffer_transform(turn);
        let size = if place(0, 1).0 == place(0, 0).0 { (WIDE, HIGH) } else { (HIGH, WIDE) };
        let filled = |x, y| red_around((x, y), (7, 7, 138, 106));
        let is_less = |x, y| y == 7 && (90..120).contains(&x);
        let less = |x, y| if is_less(x, y) { faint(0xffff_0000, 0.3) } else { filled(x, y) };
        let pixels = (0..size.1).flat_map(|y| (0..size.0).map(move |x| (x, y)));
        let changed: Vec<_> = pixels
            .filter(|(x, y)| {
                let (x, y) = place(*x, *y);
                is_less(x, y)
            })
            .collect();
        let (from, to) = (changed[0], changed[changed.len() - 1]);
        let part = (from.0, from.1, to.0 - from.0 + 1, to.1 - from.1 + 1);
        let what = format!("turned by {turn:?}, by the GPU: {by_gpu}");
        let turned = |pixels: &dyn Fn(i32, i32) -> u32, x, y| {
            let (x, y) = place(x, y);
            pixels(x, y)
        };
        redraw(&mut app, &window, size, |x, y| turned(&filled, x, y), (0, 0, size.0, size.1));
        desk.advance(ms(1500));
        let image = desk.capture(1);
        assert_eq!(image.at(300, 100), rgba(BLUE), "the row that the app filled is its own, {what}");
        assert_nothing_red(&image, &format!("the filled window, {what}"));
        redraw(&mut app, &window, size, |x, y| turned(&less, x, y), part);
        desk.advance(ms(1500));
        assert_nothing_red(&desk.capture(1), &format!("the window with shadow in a part of row 7, {what}"));
    }
}

/// Nothing is drawn: the app's shadow was under the tab from the beginning.
#[test]
fn a_row_is_looked_at_again_when_a_tab_moves_along_it() {
    let desk = Desk::start(&["600x400*1.25"]);
    let mut app = app(&desk);
    let (window, _view) = between(&desk, &mut app);
    let (size, edges, _) = on_display(1.25, BETWEEN.0, BETWEEN.1);
    let tab = app.surface();
    let role = app.subcompositor.get_subsurface(&tab, &window.surface, &app.handle, ());
    role.set_position(128, 12);
    app.paint(&tab, (32, 5), BLUE);
    tab.commit();
    let under = |x, y| {
        let is_under = y == edges.1 && (161..199).contains(&x);
        if is_under { faint(0xffff_0000, 0.3) } else { red_around((x, y), edges) }
    };
    redraw(&mut app, &window, size, under, (0, 0, size.0, size.1));
    desk.advance(ms(1500));
    let image = desk.capture(1);
    assert_eq!(image.at(280, 100), rgba(BLUE), "the row that the tab is in is the window's");
    assert_nothing_red(&image, "the window with its tab");
    role.set_position(144, 12);
    window.surface.commit();
    app.sync();
    desk.advance(ms(1500));
    assert_nothing_red(&desk.capture(1), "the window whose tab has moved");
}

/// The preview is laid while the app fills the row, and has to leave it out as the window does.
#[test]
fn a_preview_of_a_window_leaves_out_the_same_rows() {
    let desk = Desk::start(&["600x400*1.25"]);
    let mut app = app(&desk);
    let (window, _view) = between(&desk, &mut app);
    let (size, edges, between) = on_display(1.25, BETWEEN.0, BETWEEN.1);
    let whole = (0, 0, size.0, size.1);
    redraw(&mut app, &window, size, |x, y| red_around((x, y), edges), whole);
    desk.advance(ms(1500));
    let mut shell = shell(&desk);
    let popup = shell.part(Role::Popup, "calendar", None, (200, 100));
    shell.paint(&popup.surface, (200, 100), GREEN);
    popup.role.add_part(Kind::Preview, Attach::Surface, 2, Driver::Track, 0, 0., 0.);
    popup.role.add_stop(0, 0., 0., 0., 0., 200., 84., 0., 0., 0., 1., 0);
    popup.role.open();
    popup.surface.commit();
    shell.sync();
    desk.advance(ms(1500));
    // In the middle of the popup, which is above the window.
    let is_there = |image: &Image| image.at(300, 60) == rgba(BLUE);
    assert!(is_there(&desk.capture(1)), "the preview is there");
    redraw(&mut app, &window, size, |x, y| tabs_around((x, y), edges, between), whole);
    desk.advance(ms(1500));
    let image = desk.capture(1);
    assert!(is_there(&image));
    assert_nothing_red(&image, "the window or its preview");
}

/// A red shadow around a window with these radii, in pixels.
fn red_outside((x, y): (i32, i32), (left, top, right, bottom): Part, radius: [f64; 4]) -> u32 {
    let share = (0.5 - outside((x - left, y - top), (right - left, bottom - top), radius)).clamp(0., 1.);
    let own = BLUE.to_be_bytes().map(f64::from);
    let around = [0.3, 0.3, 0., 0.].map(|part| part * 255.);
    u32::from_be_bytes(std::array::from_fn(|i| (own[i] * share + around[i] * (1. - share)).round() as u8))
}

/// Asserts that no pixel has more of the app's shadow than the smooth edge of an arc can have, which is two in a hundred, or
/// a half of it where a filter mixes what is on both sides of a straight edge.
fn assert_hardly_red(image: &Image, is_mixed: impl Fn(i32, i32) -> bool, what: &str) {
    let most = rgba(BLUE)[0].max(rgba(GREEN)[0]);
    for (x, y) in (0..image.height).flat_map(|y| (0..image.width).map(move |x| (x, y))) {
        let most = most + if is_mixed(x as i32, y as i32) { 40 } else { 5 };
        assert!(image.at(x, y)[0] <= most, "{:?}, the app's shadow, at {x}, {y} of {what}", image.at(x, y));
    }
}

/// How an app draws its window.
#[derive(Clone, Copy)]
struct Shape<'a> {
    /// How many pixels its picture has for a point. None is as many as the display.
    dense: Option<f64>,
    radii: &'a [[f64; 4]],
    /// A pixel of the window, from its upper left corner, and how opaque it is.
    but: Option<((i32, i32), f64)>,
}

/// Opens a window with a red shadow that its app rounds like this, and asserts that what is seen of it has one outline: no
/// wider than Dwerg's in a square corner, and little wider than the app's own in a round one.
fn assert_one_outline(desk: &Desk, app: &mut App, scale: f64, radius: [f64; 4], shape: Shape<'_>, what: &str) {
    let (shown, geometry) = BETWEEN;
    let window = open(desk, app, &Drawn { size: shown, geometry: Some(geometry), ..PLAIN });
    let view = app.bind::<WpViewporter>().get_viewport(&window.surface, &app.handle, ());
    view.set_destination(shown.0, shown.1);
    let dense = shape.dense.unwrap_or(scale);
    let (size, edges, _) = on_display(dense, shown, geometry);
    let radii = radius.map(|radius| radius * dense);
    app.paint_with(&window.surface, size, |x, y| match shape.but {
        Some((at, alpha)) if at == (x - edges.0, y - edges.1) => faint(BLUE, alpha),
        _ => red_outside((x, y), edges, radii),
    });
    window.surface.commit();
    app.sync();
    desk.advance(ms(1500));
    let what = format!("{radius:?} at {scale} of a picture at {dense}, {what}");
    let image = desk.capture(1);
    let on = |points: i32| (f64::from(points) * scale).round() as i32;
    let (left, top, width, height) = (on(AT.0), on(AT.1), on(geometry.2), on(geometry.3));
    // Of its own pixels one is as wide as this many of the display. Half of one is mixed into the next.
    let pixel = scale / dense;
    let mixed = if pixel > 1. { (pixel / 2.).ceil() as i32 } else { 0 };
    let is_mixed = |x: i32, y: i32| {
        let (x, y) = (x - left, y - top);
        let is_in = (0..width).contains(&x) && (0..height).contains(&y);
        is_in && !((mixed..width - mixed).contains(&x) && (mixed..height - mixed).contains(&y))
    };
    assert_hardly_red(&image, is_mixed, &what);
    let more = if pixel > 1. { 1. + 3.5 * pixel } else { 1. };
    let cut = radius.map(|own| if own == 0. { 15. * scale } else { (own * 1.1 + 2.) * scale + more });
    for (x, y) in (0..height).flat_map(|y| (0..width).map(move |x| (x, y))) {
        if outside((x, y), (width, height), cut) < -2. && shape.but.is_none_or(|(at, _)| at != (x, y)) {
            let at = image.at((left + x) as u32, (top + y) as u32);
            assert_eq!(at, rgba(BLUE), "{x}, {y} in the window of {what}");
        }
    }
    window.toplevel.destroy();
    window.xdg.destroy();
    window.surface.destroy();
    app.sync();
    desk.advance(ms(500));
}

fn assert_outlines(quarters: &[i32], shape: Shape<'_>) {
    for quarters in quarters {
        let scale = f64::from(*quarters) / 4.;
        let desk = Desk::start(&[&format!("{}x{}*{scale}", 480 * quarters / 4, 320 * quarters / 4)]);
        let mut app = app(&desk);
        window_at(&desk, &mut app, "behind", (-60., -60.), (600, 440), GREEN);
        for by_gpu in [false, true] {
            if by_gpu {
                desk.control(&Command::CornersByGpu { answers: true });
            }
            for radius in shape.radii {
                assert_one_outline(&desk, &mut app, scale, *radius, shape, &format!("by the GPU: {by_gpu}"));
            }
        }
    }
}

/// An arc that is wider than Dwerg's leaves a piece of the app's shadow between the two, inside of what Dwerg cuts.
#[test]
fn nothing_of_an_apps_shadow_is_left_inside_a_corner_that_it_rounds_more() {
    let radii = &[[24., 24., 0., 0.], [0., 18., 30., 0.], [20., 0., 0., 33.]];
    assert_outlines(&[4, 5, 6, 7, 8], Shape { dense: None, radii, but: None });
}

/// Both points of the corner are in the shadow then, and are about as opaque as each other.
#[test]
fn a_corner_whose_arc_goes_round_both_of_its_points_is_not_a_square_one() {
    assert_outlines(&[4, 5, 8], Shape { dense: None, radii: &[[37., 37., 0., 0.], [0., 40., 36., 0.]], but: None });
}

/// A button, or a line of text, that is not opaque is no part of the cutout.
#[test]
fn a_pixel_that_is_seen_through_beside_a_wide_corner_does_not_keep_the_apps_shadow() {
    assert_outlines(&[4], Shape { dense: None, radii: &[[24., 24., 0., 0.]], but: Some(((30, 30), 0.8)) });
}

/// The pixel is where the corner is looked at inside of Dwerg's arc. It is as faint as the shadow in the notch, or is in a
/// corner that is square.
#[test]
fn a_pixel_that_is_seen_through_where_a_corner_is_looked_at_does_not_make_it_a_square_one() {
    let radii = &[[24., 24., 0., 0.], [18., 30., 0., 0.], [0., 24., 0., 0.]];
    assert_outlines(&[4], Shape { dense: None, radii, but: Some(((10, 10), 0.3)) });
}

/// Of an app that does not know of the scale, a pixel is stretched over some of the display, and those beside an edge have
/// some of the shadow beyond it.
#[test]
fn a_window_whose_picture_is_stretched_has_one_outline() {
    let radii = &[[12., 12., 0., 0.], [24., 0., 0., 20.]];
    assert_outlines(&[6, 7, 8, 12], Shape { dense: Some(1.), radii, but: None });
}

/// With a gap around them, two browsers in tiles whose edges come to lie between pixels.
#[test]
fn nothing_of_a_browsers_shadow_is_left_in_a_tile_whose_edges_are_between_pixels() {
    for quarters in [5, 6, 7] {
        let scale = f64::from(quarters) / 4.;
        for (gap, more) in [(16, 0), (13, 3), (7, 6)] {
            let desk = Desk::start(&[&format!("{}x{}*{scale}", 160 * quarters + more, 100 * quarters + more)]);
            let mut app = app(&desk);
            desk.frame();
            let behind = desk.capture(1).at(2, 200);
            let view_of =
                |app: &App, window: &Window| app.bind::<WpViewporter>().get_viewport(&window.surface, &app.handle, ());
            let views = std::cell::RefCell::new(Vec::new());
            in_tiles(&desk, &mut app, gap, |app, window, (width, height)| {
                let (shown, geometry) = ((width + 32, height + 32), (13, 13, width, height));
                let mut views = views.borrow_mut();
                let known = views.iter().position(|(surface, _)| *surface == window.surface);
                let known = known.unwrap_or_else(|| {
                    views.push((window.surface.clone(), view_of(app, window)));
                    views.len() - 1
                });
                window.xdg.set_window_geometry(13, 13, width, height);
                views[known].1.set_destination(shown.0, shown.1);
                let (size, edges, between) = on_display(scale, shown, geometry);
                app.paint_with(&window.surface, size, |x, y| tabs_around((x, y), edges, between));
            });
            let what = format!("tiles {gap} apart at {scale} on a display {more} pixels larger");
            let (image, places) = (desk.capture(1), desk.report().places);
            assert_eq!(places.len(), 2);
            assert_nothing_red(&image, &what);
            for (_, place) in places {
                let [left, top, width, height] = place.map(|side| (side * scale).round() as i32);
                assert_no_gap(&image, behind, (left, top, left + width, top + height), &format!("{what}, {place:?}"));
            }
        }
    }
}

/// An edge between two pixels is rounded up by one app and down by another, and the place and the size of a window are each
/// rounded too. So a row of the app's shadow can come to lie inside the window.
#[test]
fn no_row_of_an_apps_shadow_is_left_where_an_edge_lies_between_pixels() {
    const WAYS: [(&str, Rounding); 3] = [("down", f64::floor), ("to the nearest", f64::round), ("up", f64::ceil)];
    for quarters in [5, 6, 7] {
        let scale = f64::from(quarters) / 4.;
        let desk = Desk::start(&[&format!("{}x{}*{scale}", 480 * quarters / 4, 320 * quarters / 4)]);
        let mut app = app(&desk);
        window_at(&desk, &mut app, "behind", (-60., -60.), (600, 440), GREEN);
        for by in 0..4 {
            for (way, round) in WAYS {
                let (x, y, width, height) = (16 + by, 10 + by, 200 + by, 152 + by);
                let shown = (x + width + 16, y + height + 20);
                let geometry = Some((x, y, width, height));
                let window = open(&desk, &mut app, &Drawn { size: shown, geometry, ..PLAIN });
                let view = app.bind::<WpViewporter>().get_viewport(&window.surface, &app.handle, ());
                view.set_destination(shown.0, shown.1);
                let on = |points: i32| round(f64::from(points) * scale) as i32;
                let edges = (on(x), on(y), on(x + width), on(y + height));
                let size = [shown.0, shown.1].map(|side| (f64::from(side) * scale).round() as i32);
                app.paint_with(&window.surface, (size[0], size[1]), |x, y| red_around((x, y), edges));
                window.surface.commit();
                app.sync();
                desk.advance(ms(1500));
                let what = format!("{width}x{height} at {scale}, edges rounded {way}");
                let image = desk.capture(1);
                assert_nothing_red(&image, &what);
                let middle = [f64::from(AT.0 + 100), f64::from(AT.1 + 70)].map(|at| (at * scale) as u32);
                assert_eq!(image.at(middle[0], middle[1]), rgba(BLUE), "{what} is there");
                window.toplevel.destroy();
                window.xdg.destroy();
                window.surface.destroy();
                app.sync();
                desk.advance(ms(500));
            }
        }
    }
}

/// Nothing is read meanwhile, and at a fractional scale the edge comes to another part of a pixel with every size.
#[test]
fn no_shadow_of_the_app_is_seen_while_its_window_is_resized() {
    for quarters in [4, 5, 6, 7, 8] {
        let scale = f64::from(quarters) / 4.;
        let desk = Desk::start(&[&format!("{}x{}*{scale}", 480 * quarters / 4, 320 * quarters / 4)]);
        let mut app = app(&desk);
        window_at(&desk, &mut app, "behind", (-60., -60.), (600, 440), GREEN);
        let window = open(&desk, &mut app, &Drawn { geometry: Some((16, 12, 200, 152)), size: (232, 184), ..PLAIN });
        let view = app.bind::<WpViewporter>().get_viewport(&window.surface, &app.handle, ());
        let draw = |app: &mut App, width: i32, height: i32| {
            let on = |points: i32| (f64::from(points) * scale).floor() as i32;
            let edges = (on(16), on(12), on(16 + width), on(12 + height));
            let shown = (width + 32, height + 32);
            window.xdg.set_window_geometry(16, 12, width, height);
            view.set_destination(shown.0, shown.1);
            let size = [shown.0, shown.1].map(|side| (f64::from(side) * scale).round() as i32);
            app.paint_with(&window.surface, (size[0], size[1]), |x, y| red_around((x, y), edges));
            window.surface.commit();
            app.sync();
        };
        draw(&mut app, 200, 152);
        desk.advance(ms(1500));
        assert_nothing_red(&desk.capture(1), &format!("the window before, at {scale}"));
        let reads = desk.report().corners;
        let (x, y) = (f64::from(AT.0 + 195), f64::from(AT.1 + 147));
        desk.control(&Command::Pointer { x, y });
        desk.control(&Command::Button { code: LEFT, pressed: true });
        app.sync();
        window.toplevel.resize(&app.seat, app.serial(&app.pointer), ResizeEdge::BottomRight);
        app.sync();
        for step in 1..=9 {
            desk.control(&Command::Pointer { x: x + f64::from(step), y: y + f64::from(step) });
            desk.frame();
            app.sync();
            app.ack(&window.xdg);
            draw(&mut app, 200 + step, 152 + step);
            desk.frame();
            assert_nothing_red(&desk.capture(1), &format!("the window {step} larger, at {scale}"));
        }
        assert_eq!(desk.report().corners, reads, "nothing is read meanwhile");
        desk.control(&Command::Button { code: LEFT, pressed: false });
        app.sync();
        app.ack(&window.xdg);
        draw(&mut app, 209, 161);
        desk.advance(ms(1500));
        assert_nothing_red(&desk.capture(1), &format!("the window afterwards, at {scale}"));
    }
}

/// The arc of the corner beside an edge that moves comes to another part of a pixel as well. The lower right one does so
/// both ways.
#[test]
fn no_shadow_is_seen_inside_a_wide_corner_while_its_window_is_resized() {
    const ROUND: [[f64; 4]; 2] = [[24., 24., 0., 0.], [0., 0., 24., 24.]];
    for (quarters, radius) in [4, 5, 6, 7].into_iter().flat_map(|quarters| ROUND.map(|radius| (quarters, radius))) {
        let scale = f64::from(quarters) / 4.;
        let desk = Desk::start(&[&format!("{}x{}*{scale}", 480 * quarters / 4, 320 * quarters / 4)]);
        let mut app = app(&desk);
        window_at(&desk, &mut app, "behind", (-60., -60.), (600, 440), GREEN);
        let window = open(&desk, &mut app, &Drawn { geometry: Some((16, 12, 201, 153)), size: (233, 185), ..PLAIN });
        let view = app.bind::<WpViewporter>().get_viewport(&window.surface, &app.handle, ());
        let draw = |app: &mut App, width: i32, height: i32| {
            let (shown, geometry) = ((width + 32, height + 32), (16, 12, width, height));
            window.xdg.set_window_geometry(16, 12, width, height);
            view.set_destination(shown.0, shown.1);
            let (size, edges, _) = on_display(scale, shown, geometry);
            let radii = radius.map(|radius| radius * scale);
            app.paint_with(&window.surface, size, |x, y| red_outside((x, y), edges, radii));
            window.surface.commit();
            app.sync();
        };
        draw(&mut app, 201, 153);
        desk.advance(ms(1500));
        assert_hardly_red(&desk.capture(1), |_, _| false, &format!("the window with {radius:?} before, at {scale}"));
        let (x, y) = (f64::from(AT.0 + 196), f64::from(AT.1 + 148));
        desk.control(&Command::Pointer { x, y });
        desk.control(&Command::Button { code: LEFT, pressed: true });
        app.sync();
        window.toplevel.resize(&app.seat, app.serial(&app.pointer), ResizeEdge::BottomRight);
        app.sync();
        for step in 1..=8 {
            desk.control(&Command::Pointer { x: x + f64::from(step), y: y + f64::from(step) });
            desk.frame();
            app.sync();
            app.ack(&window.xdg);
            draw(&mut app, 201 + step, 153 + step);
            desk.frame();
            let what = format!("the window with {radius:?} {step} larger, at {scale}");
            assert_hardly_red(&desk.capture(1), |_, _| false, &what);
        }
        desk.control(&Command::Button { code: LEFT, pressed: false });
    }
}

/// The app's own border to resize by lies in the shadow that is gone. Dwerg's is there instead.
#[test]
fn a_browser_whose_shadow_is_gone_is_still_pulled_from_outside() {
    let desk = Desk::start(&["480x320"]);
    let mut app = app(&desk);
    let own = Drawn { size: (232, 204), geometry: Some((16, 12, 200, 160)), pixels: browser::<4>, ..PLAIN };
    open(&desk, &mut app, &own);
    desk.advance(ms(500));
    let width = || desk.report().places[0].1[2];
    assert_eq!(width(), 200.);
    desk.control(&Command::Pointer { x: f64::from(AT.0 + 205), y: 150. });
    desk.control(&Command::Button { code: LEFT, pressed: true });
    desk.control(&Command::Pointer { x: f64::from(AT.0 + 235), y: 150. });
    desk.frame();
    assert_eq!(width(), 230.);
    desk.control(&Command::Button { code: LEFT, pressed: false });
}

/// A menu is a surface of its own, with square corners and a shadow that stay, also where it leaves the window. This shadow
/// is opaque, so that it looks the same over all that is below.
#[test]
fn the_menu_of_a_browser_keeps_what_it_draws() {
    let desk = Desk::start(&["480x320"]);
    let mut app = app(&desk);
    let own = Drawn { size: (232, 204), geometry: Some((16, 12, 200, 160)), pixels: browser::<4>, ..PLAIN };
    let window = open(&desk, &mut app, &own);
    let popup = app.bare_popup(Some(&window.xdg), &app.below((120, 60), (150, 100, 10, 10)));
    popup.xdg.set_window_geometry(10, 10, 120, 60);
    popup.surface.commit();
    app.sync();
    app.ack(&popup.xdg);
    app.paint_with(&popup.surface, (140, 80), |x, y| {
        let inside = (10..130).contains(&x) && (10..70).contains(&y);
        if inside { GREEN } else { RED }
    });
    popup.surface.commit();
    app.sync();
    desk.advance(ms(1000));
    for image in both(&desk) {
        assert_eq!(image.bounds(rgba(GREEN)), Some([250., 190., 120., 60.]));
        let around = [(240, 180), (379, 180), (379, 259), (240, 259)];
        assert_eq!(around.map(|(x, y)| image.at(x, y)), [rgba(RED); 4]);
    }
}

/// The upper, right and lower edge of this window are in the middle of a pixel, which an app counts to its window or to the
/// shadow around it. A browser does both: its tabs begin a pixel above the rest, where the window does not reach.
#[test]
fn no_corner_is_left_of_a_window_whose_edges_are_between_pixels() {
    fn filled(x: i32, y: i32, (top, right, bottom): (i32, i32, i32)) -> u32 {
        let is_tab = x < 240 && y >= top;
        let is_in = (20..right).contains(&x) && y < bottom && (y >= 13 || is_tab);
        if is_in { BLUE } else { faint(0, 0.2) }
    }
    let less: fn(i32, i32) -> u32 = |x, y| filled(x, y, (12, 272, 202));
    let more: fn(i32, i32) -> u32 = |x, y| filled(x, y, (13, 273, 203));
    for (pixels, (left, top, right, bottom)) in [(less, (125, 100, 377, 289)), (more, (125, 100, 378, 290))] {
        let desk = Desk::start(&["600x400*1.25"]);
        let mut app = app(&desk);
        let shown = Some((236, 184));
        open(&desk, &mut app, &Drawn { size: (295, 230), shown, pixels, geometry: Some((16, 10, 202, 152)), ..PLAIN });
        let [before, after] = both(&desk);
        let blue = before.at(250, 200);
        for (x, y) in (0..600).flat_map(|x| (0..400).map(move |y| (x, y))) {
            let is_blue = |image: &Image| image.at(x as u32, y as u32) == blue;
            let by = outside((x - left, y - top), (right - left, bottom - top), [15. * 1.25; 4]);
            if is_blue(&before) && by.abs() > 1.5 {
                assert_eq!(is_blue(&after), by < 0., "at {x}, {y} of {left}, {top} to {right}, {bottom}");
            }
        }
        let above = top as u32 - 1;
        assert!(
            (170..330).all(|x| after.at(x, above) == after.at(170, above)),
            "one shadow above the tabs and the rest"
        );
    }
}

/// The app draws at twice the size, and its picture is 297.5 pixels wide on the display, which makes 298 of it. That moves
/// the right edge of its picture into the pixel after the window.
#[test]
fn no_corner_is_left_of_a_window_that_is_drawn_for_a_whole_scale() {
    let desk = Desk::start(&["600x400*1.25"]);
    let mut app = app(&desk);
    let pixels: fn(i32, i32) -> u32 =
        |x, y| if (32..434).contains(&x) && (24..328).contains(&y) { BLUE } else { faint(0, 0.2) };
    let (shown, geometry) = (Some((238, 184)), Some((16, 12, 201, 152)));
    open(&desk, &mut app, &Drawn { size: (476, 368), shown, pixels, geometry, ..PLAIN });
    let [before, after] = both(&desk);
    let (last, top, bottom) = (375, 100, 289);
    for y in [top, bottom] {
        assert_ne!(before.at(last, y), after.at(last, y), "the corner in row {y} is cut");
    }
    assert_eq!(before.at(last, 200), after.at(last, 200), "the edge between them is the app's");
    assert_ne!(before.at(last + 1, 200), after.at(last + 1, 200), "nothing of the picture is left beside it");
}

/// The picture that is there first has its shadow where the one for the new scale has its right edge.
#[test]
fn a_window_is_read_again_when_its_app_has_drawn_it_for_another_scale() {
    let desk = Desk::start(&["600x400"]);
    let mut app = app(&desk);
    fn filled((x, y): (i32, i32), (left, top, right, bottom): Part) -> u32 {
        if (left..right).contains(&x) && (top..bottom).contains(&y) { BLUE } else { faint(0, 0.2) }
    }
    let (geometry, pixels): (_, fn(i32, i32) -> u32) =
        (Some((16, 11, 202, 152)), |x, y| filled((x, y), (16, 11, 218, 163)));
    let window = open(&desk, &mut app, &Drawn { size: (236, 184), pixels, geometry, ..PLAIN });
    desk.control(&Command::Settings { toml: "[[display]]\nconnector = \"HEADLESS-1\"\nscale = 1.25".into() });
    desk.frame();
    app.sync();
    let view = app.bind::<WpViewporter>().get_viewport(&window.surface, &app.handle, ());
    view.set_destination(236, 184);
    app.paint_with(&window.surface, (295, 230), |x, y| filled((x, y), (20, 13, 273, 204)));
    window.surface.commit();
    app.sync();
    desk.frame();
    let after = desk.capture(1);
    let blue = after.at(250, 200);
    assert_eq!(after.at(377, 200), blue, "the pixel that its right edge goes through is its own");
    assert_ne!(after.at(377, 101), blue, "nothing of it is left beside the notch");
}

/// The old picture can reach the new display first. The browser then redraws its title bar
/// at a new width, keeping the same shadow margins and the same opaque regions.
#[test]
fn the_browser_can_lose_its_own_rounding_after_a_display_change() {
    let desk = Desk::start(&["960x640*2"]);
    let mut app = app(&desk);
    let rounded = Drawn { size: WIDE, pixels: |x, y| shadowed(x, y, [12.; 4]), geometry: INSET, ..PLAIN };
    let window = open(&desk, &mut app, &rounded);
    desk.control(&Command::Swap { output: 1, by: "640x400".into() });
    desk.frame();
    app.sync();
    let before = desk.report().corners;
    let width = SIZE.0 - 40;
    window.xdg.set_window_geometry(MARGIN, MARGIN, width, SIZE.1);
    app.paint_with(&window.surface, (width + 2 * MARGIN, WIDE.1), |x, y| {
        if (MARGIN..MARGIN + width).contains(&x) && (MARGIN..MARGIN + SIZE.1).contains(&y) {
            BLUE
        } else {
            faint(0, 0.1)
        }
    });
    window.surface.commit();
    app.sync();
    desk.frame();
    let picture = desk.capture(2);
    let (_, [x, y, w, _]) = desk.report().places[0];
    let (right, top) = ((x + w) as u32, y as u32);
    assert_ne!(picture.at(right - 2, top + 2), picture.at(right - 20, top + 2), "the square corner is cut");
    window.surface.commit();
    app.sync();
    assert_eq!(desk.report().corners, before + 1, "read the new size once");
}

/// The window ends with a whole pixel first, and then its right edge goes through the last one, which the app has filled.
#[test]
fn a_window_is_read_again_when_its_app_makes_it_another_part_of_a_pixel_wider() {
    let desk = Desk::start(&["600x400*1.25"]);
    let mut app = app(&desk);
    let window = open(&desk, &mut app, &Drawn { size: (237, 184), geometry: Some((17, 12, 200, 152)), ..PLAIN });
    let view = app.bind::<WpViewporter>().get_viewport(&window.surface, &app.handle, ());
    let mut draw = |width: i32, picture: i32, right: i32| {
        window.xdg.set_window_geometry(17, 12, width, 152);
        view.set_destination(width + 37, 184);
        app.paint_with(&window.surface, (picture, 230), |x, y| {
            if (21..right).contains(&x) && (15..205).contains(&y) { BLUE } else { faint(0, 0.2) }
        });
        window.surface.commit();
        app.sync();
        desk.frame();
        desk.capture(1)
    };
    draw(200, 296, 271);
    let after = draw(202, 299, 274);
    let blue = after.at(250, 200);
    assert_eq!(after.at(377, 200), blue, "the pixel that its right edge goes through is its own");
    assert_ne!(after.at(377, 100), blue, "nothing of it is left beside the notch");
}

/// An app with a sidebar that is seen through, which has the blur up to the edge.
#[test]
fn a_blurred_sidebar_is_a_part_of_the_window_from_the_first_frame_on() {
    let desk = Desk::start(&["480x320"]);
    let mut app = app(&desk);
    let pixels = |x: i32, _| if x < 60 { faint(BLUE, 0.1) } else { BLUE };
    let whole = (60, 0, SIZE.0 - 60, SIZE.1);
    let sidebar = Drawn { name: "sidebar", pixels, opaque: Some(whole), blurred: Some((0, 0, 60, SIZE.1)), ..PLAIN };
    let window = open(&desk, &mut app, &sidebar);
    let first = desk.capture(1);
    assert_eq!(desk.report().corners, 0, "no pixel is read");
    let pictures = both(&desk);
    assert!(first == pictures[1], "it was so from the first frame on");
    assert_eq!(different(&pictures), (ALL, ALL));
    drop(window);
}

#[test]
fn the_gpu_reads_the_same() {
    let round = |x, y| if outside((x, y), SIZE, [0., 20., 20., 0.]) < 0. { BLUE } else { 0 };
    let own_shadow = Drawn { size: WIDE, geometry: INSET, ..PLAIN };
    for drawn in [
        Drawn { pixels: round, ..PLAIN },
        Drawn { pixels: |_, _| faint(BLUE, 0.8), ..PLAIN },
        PLAIN,
        Drawn { pixels: |x, y| shadowed(x, y, [0.; 4]), ..own_shadow },
        Drawn { pixels: |x, y| shadowed(x, y, [8., 8., 0., 0.]), ..own_shadow },
    ] {
        // In memory, with the only GPU, and with the second one, which has the display of the window.
        let displays: [&[&str]; 3] = [&["480x320"], &["480x320"], &["480x320+gpu=1", "480x320"]];
        let [memory, gpu, second] = [0, 1, 2].map(|way| {
            let desk = Desk::start(displays[way]);
            let mut app = app(&desk);
            if way > 0 {
                desk.control(&Command::CornersByGpu { answers: true });
            }
            open(&desk, &mut app, &drawn);
            desk.until("the answer of the GPU", |report| report.corners == 1);
            desk.advance(ms(500));
            desk.capture(1)
        });
        assert!(memory == gpu);
        assert!(memory == second);
        let at = |x: i32, y: i32| memory.at(x as u32, y as u32);
        assert_ne!(at(AT.0, AT.1 + SIZE.1 - 1), at(AT.0 + 100, AT.1 + 70), "its square corner is cut");
    }
}

#[test]
fn a_window_waits_for_the_gpu_no_longer_than_three_frames() {
    let desk = Desk::start(&["480x320@60"]);
    desk.control(&Command::CornersByGpu { answers: false });
    let mut app = app(&desk);
    desk.advance(ms(500));
    let bare = desk.capture(1);
    open(&desk, &mut app, &PLAIN);
    desk.advance(ms(28));
    assert!(desk.capture(1) == bare, "it is not seen before it is known how");
    desk.advance(ms(20));
    let shown = desk.capture(1);
    assert_eq!(different(&[bare, shown]).1, ALL, "it has a shadow, as a square one");
}

#[test]
fn no_corner_is_read_while_a_window_is_resized() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (100., 80.), SIZE, BLUE);
    assert_eq!(desk.report().corners, 1);
    let (x, y) = (f64::from(AT.0 + SIZE.0 - 5), f64::from(AT.1 + SIZE.1 - 5));
    desk.control(&Command::Pointer { x, y });
    desk.control(&Command::Button { code: LEFT, pressed: true });
    app.sync();
    window.toplevel.resize(&app.seat, app.serial(&app.pointer), ResizeEdge::BottomRight);
    app.sync();
    let mut size = SIZE;
    for step in 1..=10 {
        desk.control(&Command::Pointer { x: x + f64::from(step * 10), y });
        desk.frame();
        app.sync();
        size = (SIZE.0 + step * 10, SIZE.1);
        app.ack(&window.xdg);
        app.paint(&window.surface, size, BLUE);
        window.surface.commit();
        app.sync();
        desk.frame();
        assert_eq!(desk.report().corners, 1, "at {size:?}");
        let corner = ((AT.0 + size.0 - 1) as u32, AT.1 as u32);
        assert_ne!(desk.capture(1).at(corner.0, corner.1)[2], 0xe4, "its corner is cut meanwhile");
    }
    desk.control(&Command::Button { code: LEFT, pressed: false });
    app.sync();
    app.ack(&window.xdg);
    app.paint(&window.surface, size, BLUE);
    window.surface.commit();
    app.sync();
    assert_eq!(desk.report().corners, 2, "once when it has ended");
    window.surface.commit();
    app.sync();
    assert_eq!(desk.report().corners, 2);
}

/// A browser whose user turns its round frame on or off says nothing of it: size, scale and regions stay.
#[test]
fn a_window_is_read_again_when_its_app_draws_other_corners() {
    let square: Pixels = |x, y| shadowed(x, y, [0.; 4]);
    let round: Pixels = |x, y| shadowed(x, y, [12.; 4]);
    for by_gpu in [false, true] {
        let desk = Desk::start(&["480x320"]);
        let mut app = app(&desk);
        if by_gpu {
            desk.control(&Command::CornersByGpu { answers: true });
        }
        let window = open(&desk, &mut app, &Drawn { size: WIDE, pixels: square, geometry: INSET, ..PLAIN });
        let mut draw = |pixels: Pixels, (x, y, width, height): Part| {
            window.surface.attach(Some(&app.buffer(WIDE, pixels)), 0, 0);
            window.surface.damage_buffer(x, y, width, height);
            window.surface.commit();
            app.sync();
            desk.frame();
        };
        let corner = (MARGIN, MARGIN, 14, 14);
        let whole = (0, 0, WIDE.0, WIDE.1);
        // The app's round corner is smaller than the one that Dwerg cuts, so this pixel is the window's only then.
        let is_cut = || desk.capture(1).at(AT.0 as u32 + 4, AT.1 as u32 + 3) != desk.capture(1).at(200, 150);
        desk.advance(ms(1500));
        assert!(is_cut(), "square, by the GPU: {by_gpu}");
        assert_eq!(desk.report().corners, 1);

        draw(round, whole);
        desk.advance(ms(500));
        assert!(!is_cut(), "round, by the GPU: {by_gpu}");
        assert_eq!(desk.report().corners, 2);

        // Too soon after that, and it is not forgotten.
        draw(square, whole);
        assert_eq!(desk.report().corners, 2);
        desk.advance(ms(1500));
        assert!(is_cut(), "square again, by the GPU: {by_gpu}");
        assert_eq!(desk.report().corners, 3);

        for _ in 0..30 {
            draw(square, (MARGIN + 40, MARGIN + 40, 60, 60));
        }
        desk.advance(ms(1500));
        assert_eq!(desk.report().corners, 3, "nothing that was read is different");

        // Two seconds of something that moves in the corner.
        for _ in 0..112 {
            draw(square, corner);
        }
        desk.advance(ms(1500));
        let reads = desk.report().corners - 3;
        assert!((2..=4).contains(&reads), "{reads} readings in two seconds");
        desk.advance(ms(3000));
        assert_eq!(desk.report().corners - 3, reads, "none at rest");
    }
}

#[test]
fn the_clients_rounded_corners_close_only_where_the_tiles_meet() {
    const HALF: (i32, i32) = (640, 800);
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let snap = |app: &mut App, name, arrow| {
        let window = window_at(&desk, app, name, (100., 80.), SIZE, BLUE);
        for (code, pressed) in [(125, true), (arrow, true), (arrow, false), (125, false)] {
            desk.control(&Command::Key { code, pressed });
        }
        app.sync();
        app.ack(&window.xdg);
        app.paint_with(&window.surface, HALF, |x, y| if outside((x, y), HALF, [10.; 4]) <= 0. { BLUE } else { 0 });
        window.surface.commit();
        app.sync();
        desk.advance(ms(1000));
        window
    };
    let right = snap(&mut app, "right", 106);
    let alone = desk.capture(1);
    assert_ne!(alone.at(640, 0), alone.at(660, 0));
    let left = snap(&mut app, "left", 105);
    app.ack(&right.xdg);
    right.surface.commit();
    app.sync();
    desk.advance(ms(1000));
    for color in [BLUE, RED] {
        app.paint_with(&left.surface, HALF, |x, y| if outside((x, y), HALF, [10.; 4]) <= 0. { color } else { 0 });
        left.surface.commit();
        app.sync();
        desk.advance(ms(100));
        let image = desk.capture(1);
        for y in [0, 799] {
            assert_eq!(image.at(639, y), crate::windows::rgba(color));
            // The front window casts a one-pixel hairline on the other one.
            assert_eq!(image.at(641, y), crate::windows::rgba(BLUE));
            assert_ne!(image.at(0, y), image.at(20, y));
            assert_ne!(image.at(1279, y), image.at(1259, y));
        }
    }
}

#[test]
fn a_quarter_tile_closes_only_the_corner_it_touches() {
    use crate::wm::{button, grab, pointer};

    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let snap = |app: &mut App, name, (x, y), size| {
        let window = window_at(&desk, app, name, (400., 300.), SIZE, BLUE);
        grab(&desk, app, &window, 450., 320.);
        pointer(&desk, 600., 300.);
        pointer(&desk, x, y);
        button(&desk, false);
        app.sync();
        app.ack(&window.xdg);
        app.paint_with(&window.surface, size, |x, y| if outside((x, y), size, [10.; 4]) <= 0. { BLUE } else { 0 });
        window.surface.commit();
        app.sync();
        desk.advance(ms(1000));
        window
    };
    let quarter = snap(&mut app, "top-right", (1279., 10.), (640, 400));
    let lower = snap(&mut app, "bottom-right", (1279., 790.), (640, 400));
    let _half = snap(&mut app, "left", (0., 400.), (640, 800));
    app.ack(&quarter.xdg);
    quarter.surface.commit();
    app.sync();
    desk.advance(ms(1000));
    assert_eq!(desk.capture(1).at(639, 799), crate::windows::rgba(BLUE));
    lower.toplevel.destroy();
    lower.xdg.destroy();
    lower.surface.destroy();
    app.sync();
    desk.advance(ms(1000));
    let image = desk.capture(1);
    assert_eq!(image.at(639, 0), crate::windows::rgba(BLUE));
    assert_ne!(image.at(639, 799), crate::windows::rgba(BLUE));
    assert_eq!(image.at(619, 799), crate::windows::rgba(BLUE));
}

#[test]
fn a_window_that_is_tiled_or_maximized_has_no_round_corners() {
    const SUPER: u32 = 125;
    const LEFT_KEY: u32 = 105;
    const UP_KEY: u32 = 103;
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (100., 80.), SIZE, BLUE);
    let mut press = |arrow: u32, size: (i32, i32)| {
        for (code, pressed) in [(SUPER, true), (arrow, true), (arrow, false), (SUPER, false)] {
            desk.control(&Command::Key { code, pressed });
        }
        app.sync();
        app.ack(&window.xdg);
        app.paint(&window.surface, size, BLUE);
        window.surface.commit();
        app.sync();
        desk.advance(ms(1000));
        both(&desk)
    };
    let [bare, tiled] = press(LEFT_KEY, (640, 800));
    let changed: Vec<_> = (0..1280).filter(|x| bare.at(*x, 400) != tiled.at(*x, 400)).collect();
    assert_eq!(changed, [640], "a line at its free edge");
    assert_eq!(bare.at(639, 0), tiled.at(639, 0));
    let [bare, maximized] = press(UP_KEY, (1280, 800));
    assert!(bare == maximized);
}

/// Two windows of an app that draws nothing around them, the second one in use.
#[test]
fn a_window_looks_like_one_of_gnome() {
    for (style, ground, fill) in [("dark", 0xff3d_3846_u32, 0xff22_2226), ("light", 0xffde_ddda, 0xffff_ffff)] {
        for scale in [1, 2] {
            let desk = Desk::start(&[&format!("{}x{}*{scale}", 400 * scale, 190 * scale)]);
            desk.control(&Command::Settings { toml: format!("appearance.style = \"{style}\"") });
            let mut app = app(&desk);
            window_at(&desk, &mut app, "ground", (-50., -50.), (500, 290), ground);
            window_at(&desk, &mut app, "other", (30., 30.), (150, 130), fill);
            window_at(&desk, &mut app, "used", (220., 30.), (150, 130), fill);
            desk.advance(ms(1000));
            golden!("frames", &format!("corners-{style}-{scale}"), &desk.capture(1));
        }
    }
}
