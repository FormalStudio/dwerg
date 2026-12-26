//! Corners, lines and shadows.

use dwerg_scene::{Color, Content, Corners, Motion, Node, NodeId, Rect, RectValue, Shadow, Snap, Value};
use dwerg_test::{Image, golden};

use crate::stage::{Stage, at, color, document, fill, name, whole, window_shadows};

/// A window with its frame and content, all corners cut.
fn window(stage: &mut Stage, rect: Rect, dark: bool, scale: f64) -> NodeId {
    let size = (rect.width as i32, rect.height as i32);
    let drawn = scale.ceil() as i32;
    let content = stage.picture(size, drawn, document((size.0 * drawn, size.1 * drawn), dark));
    let frame = Node {
        radius: 15.0.into(),
        clip: true,
        shadows: window_shadows().map(Into::into).to_vec(),
        hairline: Some((color(0x12ff_ffff), 1.)),
        ..Node::new(rect, Content::None)
    };
    let window = stage.insert(stage.root, frame);
    stage.insert(window, Node::new(at(0., 0., rect.width, rect.height), whole(content, size)));
    window
}

fn background(dark: bool) -> u32 {
    if dark { 0xff3d_3846 } else { 0xffde_ddda }
}

#[test]
fn a_window_has_corners_a_frame_and_shadows() {
    for dark in [true, false] {
        for scale in [1., 2.] {
            let mut stage = Stage::new((200, 150), scale, background(dark));
            window(&mut stage, Rect::new(30., 25., 140., 100.), dark, scale);
            golden!("picture", &name("window", dark, scale), &stage.image());
        }
    }
}

/// From none to all four corners cut, and a surface in the window that reaches the last one.
#[test]
fn a_window_is_cut_at_the_corners_it_did_not_draw() {
    let mut stage = Stage::new((430, 110), 2., background(true));
    let size = (70, 80);
    let content = stage.picture(size, 2, document((140, 160), true));
    let part = stage.picture((30, 30), 2, |x, y| if (x / 4 + y / 4) % 2 == 0 { 0xffe0_1b24 } else { 0xfff6_d32d });
    for cut in 0..5 {
        let radius = |corner: usize| Value::from(if corner < cut { 15. } else { 0. });
        let radius =
            Corners { top_left: radius(0), top_right: radius(1), bottom_right: radius(2), bottom_left: radius(3) };
        let rect = Rect::new(15. + 82. * cut as f64, 15., 70., 80.);
        let frame = Node { radius, clip: true, ..Node::new(rect, Content::None) };
        let window = stage.insert(stage.root, frame);
        stage.insert(window, Node::new(at(0., 0., 70., 80.), whole(content, size)));
        stage.insert(window, Node::new(at(45., 55., 30., 30.), whole(part, (30, 30))));
    }
    golden!("picture", "corners-cut", &stage.image());
}

/// A clip that takes the corners only: what is behind it is drawn in the notch, and the picture goes on beyond the sides.
#[test]
fn an_open_clip_takes_nothing_but_the_corners() {
    for scale in [1., 1.25, 2.] {
        let mut stage = Stage::new((120, 120), scale, 0xff00_ff00);
        let frame =
            Node { radius: 15.0.into(), clip: true, open: true, ..Node::new(at(20., 20., 80., 80.), Content::None) };
        let frame = stage.insert(stage.root, frame);
        stage.insert(frame, Node::new(at(-10., -10., 100., 100.), fill(0xffff_0000)));
        let image = stage.image();
        let at = |x: f64, y: f64| image.at((x * scale) as u32, (y * scale) as u32);
        let (behind, picture) = (at(2., 2.), at(60., 60.));
        assert_ne!(behind, picture);
        for (x, y) in [(21., 21.), (98.5, 21.), (98.5, 98.5), (21., 98.5)] {
            assert_eq!(at(x, y), behind, "in the notch at {x}, {y}, scale {scale}");
        }
        for (x, y) in [(60., 15.), (15., 60.), (60., 105.), (105., 60.), (15., 15.), (105., 105.), (27., 27.)] {
            assert_eq!(at(x, y), picture, "at {x}, {y}, scale {scale}");
        }
    }
}

/// A part of a surface on its way between two declared states.
#[test]
fn a_part_between_two_states_keeps_its_corners() {
    let mut stage = Stage::new((420, 110), 1., background(true));
    let progress = stage.scene.add_progress(Motion::at(0.));
    let content = stage.picture((80, 60), 2, document((160, 120), true));
    for (i, share) in [0., 0.25, 0.5, 1.].into_iter().enumerate() {
        let x = 10. + 100. * i as f64;
        let progress = if i == 0 { progress } else { stage.scene.add_progress(Motion::at(share)) };
        let stops = [(0., Rect::new(x, 30., 24., 16.)), (1., Rect::new(x, 15., 90., 80.))];
        let radius = Value::Shared { progress, stops: vec![(0., Motion::at(8.)), (1., Motion::at(18.))] };
        let radius = Corners {
            top_left: radius.clone(),
            top_right: radius.clone(),
            bottom_right: radius.clone(),
            bottom_left: radius,
        };
        let node = Node {
            radius,
            hairline: Some((color(0xffff_ffff), 1.)),
            ..Node::new(RectValue::shared(progress, &stops), whole(content, (80, 60)))
        };
        stage.insert(stage.root, node);
    }
    golden!("picture", "part-between-states", &stage.image());
}

/// How wide a line is around a circle, by the light on rays from its middle. Each is the average over the five degrees
/// around it, two pixels of the smallest circle here: a single ray sees where it goes between the pixels as well.
fn widths(image: &Image, middle: f64, radius: f64) -> Vec<f64> {
    let light = |x: f64, y: f64| {
        // Between the middles of four pixels.
        let (x, y) = (x - 0.5, y - 0.5);
        let (left, top) = (x.floor(), y.floor());
        let (fx, fy) = (x - left, y - top);
        let at = |x: f64, y: f64| f64::from(image.at(x as u32, y as u32)[0]) / 255.;
        let upper = at(left, top) * (1. - fx) + at(left + 1., top) * fx;
        let lower = at(left, top + 1.) * (1. - fx) + at(left + 1., top + 1.) * fx;
        upper * (1. - fy) + lower * fy
    };
    let rays: Vec<f64> = (0..360)
        .map(|degree| {
            let (sin, cos) = f64::from(degree).to_radians().sin_cos();
            let steps = (-600..600).map(|i| radius + f64::from(i) / 100.);
            steps.map(|r| light(middle + r * cos, middle + r * sin) / 100.).sum()
        })
        .collect();
    (0..360).map(|degree| (358..363).map(|by| rays[(degree + by) % 360]).sum::<f64>() / 5.).collect()
}

#[test]
fn a_ring_is_as_wide_everywhere_at_every_scale() {
    for scale in [1., 1.25, 1.5, 2.] {
        for wide in [1., 2., 3.] {
            let mut stage = Stage::new((64, 64), scale, 0xff00_0000);
            let ring = Node {
                radius: 24.0.into(),
                hairline: Some((color(0xffff_ffff), wide)),
                ..Node::new(at(8., 8., 48., 48.), Content::None)
            };
            stage.insert(stage.root, ring);
            let image = stage.image();
            let expected = f64::floor(wide * scale);
            let widths = widths(&image, 32. * scale, 24. * scale - expected / 2.);
            let (least, most) = widths.iter().fold((f64::MAX, 0_f64), |(a, b), w| (a.min(*w), b.max(*w)));
            assert!(
                least > expected * 0.95 && most < expected * 1.05,
                "scale {scale}, {wide} wide: from {least:.3} to {most:.3} and not {expected}"
            );
        }
    }
}

/// A black shadow under a black window on white: along each ray through the corner it only gets darker.
#[test]
fn there_is_no_seam_between_a_round_corner_and_its_shadow() {
    for scale in [1., 1.25, 1.5, 2.] {
        let mut stage = Stage::new((90, 90), scale, 0xffff_ffff);
        let shadow = |blur, spread| Shadow { offset: 0., blur, spread, color: color(0xff00_0000) };
        let window = Node {
            radius: 15.0.into(),
            clip: true,
            shadows: [shadow(0., 1.), shadow(14., 5.)].map(Into::into).to_vec(),
            ..Node::new(at(30., 30., 100., 100.), Content::None)
        };
        let window = stage.insert(stage.root, window);
        stage.insert(window, Node::new(at(0., 0., 100., 100.), fill(0xff00_0000)));
        let image = stage.image();
        let middle = 45. * scale;
        for degree in 0..=90 {
            let (sin, cos) = f64::from(degree).to_radians().sin_cos();
            let mut before = 0;
            for step in 0..(30. * scale) as i32 {
                let r = f64::from(step);
                let light = image.at((middle - r * cos) as u32, (middle - r * sin) as u32)[0];
                assert!(light + 2 >= before, "scale {scale}, {degree} degrees, {step} out: {before} then {light}");
                before = light;
            }
        }
    }
}

/// The edge of a white window with a white line around it on black shows no darker pixel between the two.
#[test]
fn a_line_outside_a_corner_touches_it() {
    for scale in [1., 1.25, 1.5, 2.] {
        let mut stage = Stage::new((90, 90), scale, 0xff00_0000);
        let line = Shadow { offset: 0., blur: 0., spread: 2., color: Color { r: 1., g: 1., b: 1., a: 1. } };
        let window = Node {
            radius: 15.0.into(),
            shadows: vec![line.into()],
            ..Node::new(at(20., 20., 50., 50.), fill(0xffff_ffff))
        };
        stage.insert(stage.root, window);
        let image = stage.image();
        let (middle, edge) = (35. * scale, 15. * scale + f64::floor(2. * scale) - 1.5);
        for degree in 0..=90 {
            let (sin, cos) = f64::from(degree).to_radians().sin_cos();
            for step in 0..=edge as i32 {
                let (x, y) = (middle - f64::from(step) * cos, middle - f64::from(step) * sin);
                let light = image.at(x as u32, y as u32)[0];
                assert!(light >= 253, "scale {scale}, {degree} degrees, {step} out: {light}");
            }
        }
    }
}

/// Between two pixels an edge covers a part of one, on each of the four sides.
#[test]
fn an_edge_between_pixels_is_a_part_of_one() {
    let mut stage = Stage::new((60, 60), 1., 0xff00_0000);
    let rect = at(10.7, 10.7, 30.6, 30.6);
    stage.insert(stage.root, Node { snap: Snap::Off, ..Node::new(rect, fill(0xffff_ffff)) });
    let image = stage.image();
    let light = |x, y| f64::from(image.at(x, y)[0]) / 255.;
    for (side, part) in
        [("left", light(10, 25)), ("top", light(25, 10)), ("right", light(41, 25)), ("bottom", light(25, 41))]
    {
        assert!((part - 0.3).abs() < 0.01, "{side}: {part:.2}");
    }
    assert_eq!((light(9, 25), light(11, 25), light(42, 25)), (0., 1., 0.));
}
