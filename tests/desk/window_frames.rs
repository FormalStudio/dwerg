//! Corners, shadows and hairlines: what an app has not drawn it gets, and what it has drawn stays as it is.

use dwerg_comp::control::{Command, Level};
use dwerg_test::{Desk, Image, golden};
use wayland_protocols::{
    ext::background_effect::v1::client::ext_background_effect_manager_v1::ExtBackgroundEffectManagerV1,
    wp::viewporter::client::wp_viewporter::WpViewporter, xdg::shell::client::xdg_toplevel::ResizeEdge,
};

use crate::windows::{
    BLUE, LEFT, RED, app,
    client::{App, Window},
    ms, window_at,
};

const SIZE: (i32, i32) = (200, 150);
/// Where the upper left corner of every window here is.
const AT: (i32, i32) = (100, 80);
/// The width of the shadow that some of them draw.
const MARGIN: i32 = 20;

type Part = (i32, i32, i32, i32);
type Pixels = fn(i32, i32) -> u32;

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
            [false, false, true, true],
            NONE,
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
        assert_eq!(before.at(right + 1, y), after.at(right + 1, y), "the shadow stays");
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

/// The shadow that is left of a corner stays, and there is some where the corner was.
#[test]
fn only_the_corner_is_cut_from_a_window_with_its_own_shadow() {
    let desk = Desk::start(&["480x320"]);
    let mut app = app(&desk);
    let own = Drawn { size: WIDE, pixels: |x, y| shadowed(x, y, [12., 12., 0., 0.]), geometry: INSET, ..PLAIN };
    open(&desk, &mut app, &own);
    let [before, after] = both(&desk);
    let (left, bottom) = (AT.0 as u32, (AT.1 + SIZE.1) as u32);
    let corner = (left..left + 15, bottom - 15..bottom);
    let changed: Vec<_> = (0..480)
        .flat_map(|x| (0..320).map(move |y| (x, y)))
        .filter(|(x, y)| *x < 200 && before.at(*x, *y) != after.at(*x, *y))
        .collect();
    assert!(!changed.is_empty() && changed.iter().all(|(x, y)| corner.0.contains(x) && corner.1.contains(y)));
    let bare = after.at(10, 10);
    assert!(after.at(left, bottom - 1)[0] < bare[0], "no light speck");
}

/// The upper, right and lower edge of this window are in the middle of a pixel, which an app counts to its window or to the
/// shadow around it. A browser does both: its tabs begin a pixel above the rest.
#[test]
fn no_corner_is_left_of_a_window_whose_edges_are_between_pixels() {
    fn filled(x: i32, y: i32, (top, right, bottom): (i32, i32, i32)) -> u32 {
        let is_tab = x < 240 && y >= top;
        let is_in = (20..right).contains(&x) && y < bottom && (y >= 13 || is_tab);
        if is_in { BLUE } else { faint(0, 0.2) }
    }
    let less: fn(i32, i32) -> u32 = |x, y| filled(x, y, (12, 272, 202));
    let more: fn(i32, i32) -> u32 = |x, y| filled(x, y, (13, 273, 203));
    for (pixels, (left, top, right, bottom)) in [(less, (125, 99, 377, 289)), (more, (125, 100, 378, 290))] {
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
        assert!((0..600).all(|x| before.at(x, above) == after.at(x, above)), "the app's shadow stays");
    }
}

/// The app draws at twice the size, and its picture is 297.5 pixels wide on the display, which makes 298 of it. That moves
/// the right edge of the window into the pixel after it.
#[test]
fn no_corner_is_left_of_a_window_that_is_drawn_for_a_whole_scale() {
    let desk = Desk::start(&["600x400*1.25"]);
    let mut app = app(&desk);
    let pixels: fn(i32, i32) -> u32 =
        |x, y| if (32..434).contains(&x) && (24..328).contains(&y) { BLUE } else { faint(0, 0.2) };
    let (shown, geometry) = (Some((238, 184)), Some((16, 12, 201, 152)));
    open(&desk, &mut app, &Drawn { size: (476, 368), shown, pixels, geometry, ..PLAIN });
    let [before, after] = both(&desk);
    let (last, top, bottom) = (376, 100, 289);
    for y in [top, bottom] {
        assert_ne!(before.at(last, y), after.at(last, y), "the corner in row {y} is cut in its last column too");
    }
    assert_eq!(before.at(last, 200), after.at(last, 200), "the edge between them is the app's");
    assert!((0..400).all(|y| before.at(last + 1, y) == after.at(last + 1, y)), "the app's shadow stays");
}

/// The picture that is there first has nothing where the one for the new scale has its upper edge.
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
    assert_eq!(after.at(250, 99), blue, "the pixel that its upper edge goes through is its own");
    assert_ne!(after.at(126, 99), blue, "nothing of it is left over the notch");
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

/// The right edge is at 271.25 pixels first, and then at 272.5: the app has it on the pixel before, and then on the one after.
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
    let after = draw(201, 298, 273);
    let blue = after.at(250, 200);
    assert_eq!(after.at(376, 200), blue, "the pixel that its right edge goes through is its own");
    assert_ne!(after.at(376, 100), blue, "nothing of it is left beside the notch");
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
        // The app's round corner is smaller than the one that Dwerg cuts, so this pixel is the window's only then.
        let is_cut = || desk.capture(1).at(AT.0 as u32 + 4, AT.1 as u32 + 3) != desk.capture(1).at(200, 150);
        desk.advance(ms(1500));
        assert!(is_cut(), "square, by the GPU: {by_gpu}");
        assert_eq!(desk.report().corners, 1);

        draw(round, corner);
        desk.advance(ms(500));
        assert!(!is_cut(), "round, by the GPU: {by_gpu}");
        assert_eq!(desk.report().corners, 2);

        // Too soon after that, and it is not forgotten.
        draw(square, corner);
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
