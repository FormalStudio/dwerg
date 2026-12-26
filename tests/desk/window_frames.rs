//! Corners, shadows and hairlines: what an app has not drawn it gets, and what it has drawn stays as it is.

use dwerg_comp::control::{Command, Level};
use dwerg_test::{Desk, Image, golden};
use wayland_protocols::{
    ext::background_effect::v1::client::ext_background_effect_manager_v1::ExtBackgroundEffectManagerV1,
    xdg::shell::client::xdg_toplevel::ResizeEdge,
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
}

const PLAIN: Drawn =
    Drawn { name: "plain", size: SIZE, pixels: |_, _| BLUE, geometry: None, opaque: None, blurred: None, part: None };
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
    let round: fn(i32, i32) -> u32 = |x, y| if outside((x, y), SIZE, [0., 20., 20., 0.]) < 0. { BLUE } else { 0 };
    for pixels in [round, |_, _| faint(BLUE, 0.8), PLAIN.pixels] {
        // In memory, with the only GPU, and with the second one, which has the display of the window.
        let displays: [&[&str]; 3] = [&["480x320"], &["480x320"], &["480x320+gpu=1", "480x320"]];
        let [memory, gpu, second] = [0, 1, 2].map(|way| {
            let desk = Desk::start(displays[way]);
            let mut app = app(&desk);
            if way > 0 {
                desk.control(&Command::CornersByGpu { answers: true });
            }
            open(&desk, &mut app, &Drawn { pixels, ..PLAIN });
            desk.until("the answer of the GPU", |report| report.corners == 1);
            desk.advance(ms(500));
            desk.capture(1)
        });
        assert!(memory == gpu);
        assert!(memory == second);
        let at = |x: i32, y: i32| memory.at(x as u32, y as u32);
        assert_ne!(at(AT.0, AT.1), at(AT.0 + 100, AT.1 + 70), "its square corner is cut");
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
