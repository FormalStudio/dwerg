//! What the pointer looks like, and where.

use std::{fs, path::Path, time::Duration};

use dwerg_comp::control::{Command, Touch};
use dwerg_test::{Desk, Image};
use wayland_protocols::wp::cursor_shape::v1::client::{
    wp_cursor_shape_device_v1::Shape, wp_cursor_shape_manager_v1::WpCursorShapeManagerV1,
};

use crate::windows::{BLUE, GREEN, RED, app, ms, rgba, window_at};

pub const WHITE: u32 = 0xffff_ffff;

/// A file of a theme with pictures of 8 by 8, each of one colour, for a nominal size of 24. The hotspot is at 2 and 3.
pub fn write_shape(theme: &Path, name: &str, colors: &[u32], delay: u32) {
    let words = |words: &[u32]| words.iter().flat_map(|word| word.to_le_bytes()).collect::<Vec<_>>();
    let count = colors.len() as u32;
    let mut file = b"Xcur".to_vec();
    file.extend(words(&[16, 0x1_0000, count]));
    let size = 36 + 8 * 8 * 4;
    (0..count).for_each(|i| file.extend(words(&[0xfffd_0002, 24, 16 + 12 * count + size * i])));
    for color in colors {
        file.extend(words(&[36, 0xfffd_0002, 24, 1, 8, 8, 2, 3, delay]));
        file.extend(words(&[*color; 64]));
    }
    fs::create_dir_all(theme.join("cursors")).unwrap();
    fs::write(theme.join("cursors").join(name), file).unwrap();
}

/// A desk that draws the pointer: red as it is by itself, green and then blue over text, and white with something in the
/// hand.
pub fn with_pointer(outputs: &[&str]) -> Desk {
    let shapes: [(&str, &[u32], u32); 3] =
        [("default", &[RED], 0), ("text", &[GREEN, BLUE], 100), ("grabbing", &[WHITE], 0)];
    with_shapes(outputs, &shapes)
}

/// The same with shapes of a test's own: name, colours and how long each of them stays.
pub fn with_shapes(outputs: &[&str], shapes: &[(&str, &[u32], u32)]) -> Desk {
    let desk = Desk::start(outputs);
    let theme = desk.dir().join("theme");
    shapes.iter().for_each(|(name, colors, delay)| write_shape(&theme, name, colors, *delay));
    desk.control(&Command::Settings { toml: format!("[appearance]\ncursor = {theme:?}\n") });
    desk.control(&Command::ShowPointer);
    desk
}

pub fn point(desk: &Desk, x: f64, y: f64) {
    desk.control(&Command::Pointer { x, y });
}

/// Waits for a picture whose shape is read by another thread, which the clock of the test knows nothing of.
pub fn once(desk: &Desk, output: u32, so: impl Fn(&Image) -> bool) -> Image {
    for _ in 0..500 {
        desk.frame();
        let image = desk.capture(output);
        if so(&image) {
            return image;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the pointer does not look like that")
}

fn at(image: &Image, color: u32) -> Option<[f64; 4]> {
    image.bounds(rgba(color))
}

#[test]
fn the_pointer_shows_once_it_moves_and_not_while_a_finger_is_used() {
    let desk = with_pointer(&["640x480"]);
    desk.frame();
    assert_eq!(at(&desk.capture(1), RED), None);
    point(&desk, 100., 50.);
    let image = once(&desk, 1, |image| at(image, RED).is_some());
    assert_eq!(at(&image, RED), Some([98., 47., 8., 8.]));
    desk.touch(Touch::Down { finger: 0, x: 300., y: 300. });
    desk.frame();
    assert_eq!(at(&desk.capture(1), RED), None);
    point(&desk, 200., 50.);
    desk.frame();
    assert_eq!(at(&desk.capture(1), RED), Some([198., 47., 8., 8.]));
}

#[test]
fn near_a_border_the_pointer_shows_on_both_sides_of_it() {
    let desk = with_pointer(&["640x480", "640x480"]);
    point(&desk, 640., 50.);
    let left = once(&desk, 1, |image| at(image, RED).is_some());
    assert_eq!(at(&left, RED), Some([638., 47., 2., 8.]));
    assert_eq!(at(&desk.capture(2), RED), Some([0., 47., 6., 8.]));
    point(&desk, 700., 50.);
    desk.frame();
    assert_eq!(at(&desk.capture(1), RED), None);
}

#[test]
fn an_app_names_the_shape_and_a_moving_one_moves() {
    let desk = with_pointer(&["640x480"]);
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (0., 0.), (300, 300), WHITE);
    let shapes: WpCursorShapeManagerV1 = app.bind();
    let device = shapes.get_pointer(&app.pointer, &app.handle, ());
    point(&desk, 100., 50.);
    app.sync();
    device.set_shape(app.serial(&app.pointer), Shape::Text);
    app.sync();
    let image = once(&desk, 1, |image| at(image, GREEN).or(at(image, BLUE)).is_some());
    assert_eq!(at(&image, GREEN).or(at(&image, BLUE)), Some([98., 47., 8., 8.]));
    let seen = |color| at(&desk.capture(1), color).is_some();
    let mut order = Vec::new();
    for _ in 0..8 {
        order.push(seen(GREEN));
        assert_ne!(seen(GREEN), seen(BLUE));
        desk.advance(ms(50));
    }
    order.dedup();
    assert!((4..=5).contains(&order.len()), "{order:?}");
    // It is the app's only over the app.
    point(&desk, 500., 50.);
    once(&desk, 1, |image| at(image, RED).is_some());
}

#[test]
fn an_apps_own_picture_is_the_pointer_and_takes_no_input() {
    let desk = with_pointer(&["640x480", "1280x960*2"]);
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (0., 0.), (640, 400), WHITE);
    point(&desk, 100., 50.);
    app.sync();
    let surface = app.surface();
    app.pointer.set_cursor(app.serial(&app.pointer), Some(&surface), 5, 5);
    app.paint(&surface, (10, 10), GREEN);
    surface.commit();
    app.sync();
    desk.frame();
    assert_eq!(at(&desk.capture(1), GREEN), Some([95., 45., 10., 10.]));
    assert!(app.last(&surface, "Enter").is_some());
    // The point the user points with stays where it is when the picture grows on the side of its corner.
    surface.attach(Some(&app.buffer((20, 20), |_, _| GREEN)), 0, 0);
    surface.offset(-10, -10);
    surface.damage_buffer(0, 0, 20, 20);
    surface.commit();
    app.sync();
    desk.frame();
    assert_eq!(at(&desk.capture(1), GREEN), Some([85., 35., 20., 20.]));
    app.forget();
    point(&desk, 101., 50.);
    app.sync();
    assert!(app.last(&app.pointer, "Leave").is_none(), "it is over its own picture");
    assert!(app.last(&app.pointer, "Motion").is_some());

    point(&desk, 639., 50.);
    desk.frame();
    assert_eq!(at(&desk.capture(2), GREEN), Some([0., 70., 8., 40.]), "in the pixels of the other output");

    app.pointer.set_cursor(app.serial(&app.pointer), None, 0, 0);
    app.sync();
    desk.frame();
    assert_eq!(at(&desk.capture(1), GREEN), None);
    app.pointer.set_cursor(app.serial(&app.pointer), Some(&surface), 0, 0);
    app.sync();
    desk.frame();
    assert!(at(&desk.capture(1), GREEN).is_some());
    surface.destroy();
    app.sync();
    desk.frame();
    assert_eq!(at(&desk.capture(1), GREEN), None);
}

#[test]
fn a_pointer_that_moves_draws_its_own_two_places_only() {
    let desk = with_pointer(&["640x480@60"]);
    point(&desk, 100., 50.);
    once(&desk, 1, |image| at(image, RED).is_some());
    desk.advance(ms(100));
    let cost = desk.cost(|| {
        for i in 0..5 {
            point(&desk, 200. + f64::from(i), 50.);
        }
        desk.advance(ms(100));
    });
    assert_eq!(cost.frames.len(), 1, "one frame however often it moved");
    assert!(cost.damaged() <= 4 * 100, "{} pixels", cost.damaged());
}
