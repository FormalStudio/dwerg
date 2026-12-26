//! Displays that stand on their side or on their head, or are seen in a mirror.

use dwerg_comp::control::Command;
use dwerg_protocol::client::dwerg_shell_v1::Role;
use dwerg_test::{Desk, Image};
use wayland_client::protocol::wl_output::Transform;
use wayland_protocols::xdg::xdg_output::zv1::client::zxdg_output_manager_v1::ZxdgOutputManagerV1;

use super::{
    BLUE,
    comes::{GREEN, PAPER, come, outputs, pictures, stage},
    ms, on, two,
};
use crate::windows::{app, rgba, shell, window_at};

/// What the settings call each, by the protocol's number.
pub(super) const TURNS: [(&str, Transform); 8] = [
    ("normal", Transform::Normal),
    ("90", Transform::_90),
    ("180", Transform::_180),
    ("270", Transform::_270),
    ("flipped", Transform::Flipped),
    ("flipped-90", Transform::Flipped90),
    ("flipped-180", Transform::Flipped180),
    ("flipped-270", Transform::Flipped270),
];

fn say(desk: &Desk, toml: &str) {
    desk.control(&Command::Settings { toml: toml.into() });
}

fn turn(desk: &Desk, number: u32, how: &str) {
    say(desk, &format!("[[display]]\nmodel = 'Headless {number}'\ntransform = '{how}'"));
}

fn size(image: &Image) -> (u32, u32) {
    (image.width, image.height)
}

/// The largest difference of two pictures in one colour of one pixel. A line is not cut into pixels the same way from
/// each side.
fn apart(one: &Image, other: &Image) -> u8 {
    assert_eq!(size(one), size(other));
    one.pixels.iter().zip(&other.pixels).map(|(one, other)| one.abs_diff(*other)).max().unwrap()
}

/// A panel with something behind it that is blurred, a window with round corners, and the pointer.
#[test]
fn a_turned_display_shows_what_one_does_that_is_made_like_that() {
    let shown = |mode: &str, how: &str| {
        let desk = Desk::start(&[mode]);
        say(&desk, &format!("[[display]]\nmodel = 'Headless 1'\ntransform = '{how}'"));
        let mut app = app(&desk);
        let window = window_at(&desk, &mut app, "app", (60., 90.), (200, 120), BLUE);
        let corner = |x, y, there| if x < 40 && y < 20 { there } else { BLUE };
        let mut shell = shell(&desk);
        let panel = shell.part(Role::Panel, "", Some(0), (0, 32));
        shell.fill(&panel, (if mode.starts_with("400") { 400 } else { 480 }, 32), 0x8020_3040);
        desk.control(&Command::Pointer { x: 300., y: 200. });
        desk.advance(ms(1000));
        [GREEN, PAPER].map(|there| {
            app.paint_with(&window.surface, (200, 120), |x, y| corner(x, y, there));
            window.surface.commit();
            app.sync();
            desk.advance(ms(100));
            desk.capture(1)
        })
    };
    let [wide, high] = ["480x400", "400x480"].map(|mode| shown(mode, "normal"));
    assert!(apart(&wide[0], &wide[1]) > 100);
    for (at, (how, _)) in TURNS.into_iter().enumerate().skip(1) {
        let made = if at % 2 == 1 { &high } else { &wide };
        for (made, turned) in made.iter().zip(shown("480x400", how)) {
            let apart = apart(made, &turned);
            assert!(apart <= 2, "{how}: {apart}");
        }
    }
}

#[test]
fn an_app_is_told_how_a_display_is_turned() {
    let desk = Desk::start(&["1280x800*2"]);
    let mut app = app(&desk);
    let window = app.window((200, 100), BLUE);
    let output = app.output(0);
    let logical = app.bind::<ZxdgOutputManagerV1>().get_xdg_output(&output, &app.handle, ());
    // Also from each to one of the same size.
    for at in [2, 6, 4, 0, 1, 3, 7, 5, 0] {
        let (how, transform) = TURNS[at];
        turn(&desk, 1, how);
        app.sync();
        let geometry = app.last(&output, "Geometry").unwrap();
        assert!(geometry.contains(&format!("transform: Value({transform:?})")), "{geometry}");
        let mode = app.last(&output, "Mode").unwrap();
        assert!(mode.contains("width: 1280, height: 800"), "{mode}");
        let size = if at % 2 == 1 { "width: 400, height: 640" } else { "width: 640, height: 400" };
        let said = app.last(&logical, "LogicalSize").unwrap();
        assert!(said.contains(size), "{how}: {said}");
        let wanted = app.last(&window.surface, "PreferredBufferTransform").unwrap();
        assert!(wanted.contains(&format!("Value({transform:?})")), "{how}: {wanted}");
    }
}

#[test]
fn a_display_that_comes_is_turned_from_its_first_picture() {
    let (desk, _shell) = stage();
    say(&desk, "appearance.wallpaper = \"#203040\"\n[[display]]\nmodel = 'Headless 2'\ntransform = '90'");
    come(&desk, "800x600");
    desk.advance(ms(600));
    assert_eq!(pictures(&desk), [(2, true)]);
    let first = desk.capture(2);
    assert_eq!((size(&first), first.at(300, 700)), ((600, 800), rgba(PAPER)));
    desk.control(&Command::Lit { output: 2 });
    desk.advance(ms(1000));
    assert_eq!((outputs(&desk), size(&desk.capture(2))), (vec![1, 2], (600, 800)));
    // One that comes back can have been turned since.
    desk.control(&Command::Lose { output: 2 });
    say(&desk, "");
    desk.advance(ms(2000));
    desk.control(&Command::Return { output: 2 });
    desk.advance(ms(1000));
    assert_eq!(size(&desk.capture(2)), (800, 600));
    desk.control(&Command::Lose { output: 2 });
    say(&desk, "appearance.wallpaper = \"#203040\"\n[[display]]\nmodel = 'Headless 2'\ntransform = '90'");
    desk.advance(ms(2000));
    desk.control(&Command::ComeBack { output: 2 });
    desk.advance(ms(600));
    assert_eq!(pictures(&desk), [(2, true); 2]);
    let first = desk.capture(2);
    assert_eq!((size(&first), first.at(300, 700)), ((600, 800), rgba(PAPER)));
}

#[test]
fn a_turned_mirror_is_black_above_and_below_the_picture() {
    let (desk, _app, _window) = two();
    say(
        &desk,
        "windows.round-corners = false\nappearance.wallpaper = \"#203040\"\n\
         [[display]]\nmodel = 'Headless 2'\nuse = 'mirror'\ntransform = '270'",
    );
    desk.advance(ms(1000));
    assert_eq!((outputs(&desk), on(&desk)), (vec![1], 1));
    let [one, two] = [1, 2].map(|output| desk.capture(output));
    assert_eq!([size(&one), size(&two)], [(1280, 800), (800, 1280)]);
    // 800 wide is 500 high.
    let black = rgba(0xff00_0000);
    assert_eq!([389, 391, 888, 891].map(|y| two.at(4, y)), [black, rgba(PAPER), rgba(PAPER), black]);
    let [x, y, width, height] = one.bounds(rgba(BLUE)).unwrap();
    let seen = two.bounds(rgba(BLUE)).unwrap();
    for (seen, there) in seen.into_iter().zip([x * 0.625, 390. + y * 0.625, width * 0.625, height * 0.625]) {
        assert!((seen - there).abs() <= 1., "{seen} is not {there}");
    }
}

#[test]
fn a_window_that_fills_a_display_fills_it_when_that_is_turned() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let window = app.bare_window();
    window.toplevel.set_maximized();
    window.surface.commit();
    app.sync();
    app.ack(&window.xdg);
    app.paint(&window.surface, (1280, 800), BLUE);
    window.surface.commit();
    app.sync();
    app.forget();
    turn(&desk, 1, "90");
    desk.advance(ms(1000));
    app.sync();
    let size = app.last(&window.toplevel, "Configure ").unwrap();
    assert!(size.contains("width: 800, height: 1280"), "{size}");
    assert_eq!(desk.report().places[0].1, [0., 0., 800., 1280.]);
}
