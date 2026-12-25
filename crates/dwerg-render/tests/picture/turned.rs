//! Buffers that a client turned, and textures that are upside down.

use dwerg_render::{ContentId, Picture, Renderer};
use dwerg_scene::{Content, Node, NodeId, Rect, Snap};
use dwerg_test::Image;
use smithay::{
    backend::{allocator::Fourcc, renderer::ImportMem},
    utils::{Rectangle, Transform},
};

use crate::stage::Stage;

const ALL: [Transform; 8] = [
    Transform::Normal,
    Transform::_90,
    Transform::_180,
    Transform::_270,
    Transform::Flipped,
    Transform::Flipped90,
    Transform::Flipped180,
    Transform::Flipped270,
];

/// The size of the buffer, which is the picture's or that turned by a quarter.
const BUFFER: (i32, i32) = (64, 40);
const TURNED: ContentId = ContentId(1);
const UPRIGHT: ContentId = ContentId(2);

/// Soft, so that a filter's rounding is small, and different in each corner.
fn soft(x: i32, y: i32) -> u32 {
    let (x, y) = (x * 255 / BUFFER.0, y * 255 / BUFFER.1);
    0xff00_0000 | (x << 16 | y << 8 | (x * y / 255)) as u32
}

fn upright(transform: Transform) -> (i32, i32) {
    let size = transform.invert().transform_size(smithay::utils::Size::<i32, smithay::utils::Buffer>::from(BUFFER));
    (size.w, size.h)
}

fn picture(
    renderer: &mut Renderer,
    buffer: (i32, i32),
    transform: Transform,
    flipped: bool,
    pixel: impl Fn(i32, i32) -> u32,
) -> Picture {
    // An upside down texture has the last row first.
    let row = |y: i32| if flipped { buffer.1 - 1 - y } else { y };
    let pixels: Vec<u8> =
        (0..buffer.0 * buffer.1).flat_map(|i| pixel(i % buffer.0, row(i / buffer.0)).to_le_bytes()).collect();
    let texture = renderer.gles().import_memory(&pixels, Fourcc::Argb8888, buffer.into(), flipped).unwrap();
    let size = transform.invert().transform_size(smithay::utils::Size::from(buffer));
    Picture {
        texture,
        context: renderer.context(),
        size,
        transform,
        opaque: vec![Rectangle::from_size(size.to_f64())],
        buffer: None,
        memory: None,
        blank: false,
    }
}

fn show(stage: &mut Stage, node: Option<NodeId>, content: ContentId, source: Rect, rect: Rect, radius: f64) -> NodeId {
    if let Some(node) = node {
        stage.scene.remove(node);
    }
    let content = Content::Picture { id: content, source: source.into() };
    let node = Node { radius: radius.into(), snap: Snap::Off, ..Node::new(rect, content) };
    stage.insert(stage.root, node)
}

fn apart(a: &Image, b: &Image) -> u8 {
    a.pixels.iter().zip(&b.pixels).map(|(a, b)| a.abs_diff(*b)).max().unwrap()
}

/// By the protocol the buffer holds the picture as the transform leaves it, and 90 is a quarter counter clockwise.
#[test]
fn a_quarter_turn_is_counter_clockwise() {
    let mut stage = Stage::new((100, 100), 1., 0xff00_0000);
    let (w, h) = upright(Transform::_90);
    stage.show(TURNED, |renderer| picture(renderer, BUFFER, Transform::_90, false, soft), None);
    let all = Rect::new(0., 0., f64::from(w), f64::from(h));
    // Corners take it through the shader.
    show(&mut stage, None, TURNED, all, all, 3.);
    let image = stage.image();
    for (x, y) in [(5, 6), (30, 6), (5, 50), (33, 58)] {
        let [r, g, b, _] = image.at(x as u32, y as u32).map(u32::from);
        assert_eq!(0xff00_0000 | r << 16 | g << 8 | b, soft(y, w - 1 - x), "at {x},{y}");
    }
}

#[test]
fn a_turned_buffer_looks_like_an_upright_one() {
    let mut stage = Stage::new((100, 100), 1., 0xff00_0000);
    let mut node = None;
    for transform in ALL {
        for flipped in [false, true] {
            let what = format!("{transform:?}, flipped {flipped}");
            let (w, h) = upright(transform);
            let (width, height) = (f64::from(w), f64::from(h));
            stage.show(TURNED, |renderer| picture(renderer, BUFFER, transform, flipped, soft), None);
            let all = Rect::new(0., 0., width, height);

            // In its own size without corners, Smithay draws it without a shader of ours.
            node = Some(show(&mut stage, node, TURNED, all, Rect::new(0., 0., width, height), 0.));
            let plain = stage.image();
            let pixel = |x: i32, y: i32| {
                let [r, g, b, _] = plain.at(x as u32, y as u32).map(u32::from);
                0xff00_0000 | r << 16 | g << 8 | b
            };
            stage.show(UPRIGHT, |renderer| picture(renderer, (w, h), Transform::Normal, false, pixel), None);

            let piece = Rect::new(8., 4., width - 20., height - 14.);
            let looks = [
                (all, Rect::new(10., 12., width, height), 9.),
                (all, Rect::new(3.3, 5.7, width * 1.3, height * 1.3), 9.),
                (all, Rect::new(10., 12., width * 0.4, height * 0.4), 4.),
                (piece, Rect::new(10., 12., piece.width, piece.height), 0.),
                (piece, Rect::new(3.5, 5.5, piece.width * 1.2, piece.height * 1.2), 6.),
            ];
            for (source, rect, radius) in looks {
                node = Some(show(&mut stage, node, TURNED, source, rect, radius));
                let ours = stage.image();
                node = Some(show(&mut stage, node, UPRIGHT, source, rect, radius));
                let expected = stage.image();
                let apart = apart(&ours, &expected);
                assert!(apart <= 3, "{what}, {source:?} in {rect:?}: {apart} levels apart");
            }
        }
    }
}

#[test]
fn damage_of_a_turned_buffer_is_where_its_pixels_are() {
    let damage = (10, 5, 7, 9);
    let mut stage = Stage::new((100, 100), 1., 0xff00_0000);
    let mut node = None;
    for transform in ALL {
        for flipped in [false, true] {
            for (scale, radius) in [(1., 0.), (1.3, 8.), (0.4, 0.)] {
                stage.show(TURNED, |renderer| picture(renderer, BUFFER, transform, flipped, soft), None);
                let (width, height) = upright(transform);
                let (width, height) = (f64::from(width), f64::from(height));
                let all = Rect::new(0., 0., width, height);
                let rect = Rect::new(6., 7., width * scale, height * scale);
                node = Some(show(&mut stage, node, TURNED, all, rect, radius));
                stage.draw();
                let (x, y, w, h) = damage;
                let inside = |px: i32, py: i32| px >= x && py >= y && px < x + w && py < y + h;
                let changed = |px: i32, py: i32| if inside(px, py) { !0 } else { soft(px, py) };
                let after = |renderer: &mut Renderer| picture(renderer, BUFFER, transform, flipped, changed);
                stage.show(TURNED, after, Some([x, y, w, h]));
                let damaged = stage.draw().counters.damaged;
                let what = format!("{transform:?}, flipped {flipped}, scale {scale}");
                assert!(stage.shown() == stage.afresh(), "{what}");
                if scale == 1. {
                    assert_eq!(damaged, (w * h) as u64, "{what}");
                }
            }
        }
    }
}

/// Stretched along one axis a buffer has a pixel of the screen for each of its own along the other, and the filter still
/// mixes along the first. From the mipmaps it mixes over many pixels along the axis that is not made smaller.
#[test]
fn a_buffer_stretched_along_one_axis_is_drawn_in_pieces_as_it_is_whole() {
    let buffer = (200, 160);
    let margin = 40;
    for transform in ALL {
        for (width, height) in [(200., 320.), (400., 160.), (200., 340.5), (30., 160.), (200., 20.)] {
            let mut stage = Stage::new((420, 350), 1., 0xffff_ffff);
            let show_with = |stage: &mut Stage, spot: u32, damage| {
                let pixel = |x: i32, y: i32| {
                    let shadow = x.min(buffer.0 - 1 - x).min(y).min(buffer.1 - 1 - y) < margin;
                    let changes = (90..100).contains(&x) && (70..78).contains(&y);
                    if shadow {
                        0x4000_0000
                    } else if changes {
                        spot
                    } else {
                        0xff35_84e4
                    }
                };
                let make = |renderer: &mut Renderer| {
                    let mut picture = picture(renderer, buffer, transform, false, pixel);
                    let size = picture.size - (2 * margin, 2 * margin).into();
                    picture.opaque = vec![Rectangle::new((margin, margin).into(), size).to_f64()];
                    picture
                };
                stage.show(TURNED, make, damage);
            };
            show_with(&mut stage, 0xff35_84e4, None);
            let size =
                transform.invert().transform_size(smithay::utils::Size::<i32, smithay::utils::Buffer>::from(buffer));
            let source = Rect::new(0., 0., f64::from(size.w), f64::from(size.h));
            let rect = Rect::new(10., 5., width, height);
            show(&mut stage, None, TURNED, source, rect, 0.);
            assert!(stage.image() == stage.afresh(), "{transform:?} at {width}x{height}: what it hides");
            show_with(&mut stage, 0xffff_0000, Some([90, 70, 10, 8]));
            assert!(stage.image() == stage.afresh(), "{transform:?} at {width}x{height}: the change");
        }
    }
}
