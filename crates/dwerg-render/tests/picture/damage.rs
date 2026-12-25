//! What is drawn again, and that it is right.

use std::time::Duration;

use dwerg_anim::{Curve, Spring, Style};
use dwerg_scene::{Blur, Color, Content, Material, Motion, Node, Rect, Time, Value};

use dwerg_render::{ContentId, Picture, Renderer};
use smithay::{
    backend::{allocator::Fourcc, renderer::ImportMem},
    utils::{Rectangle, Transform},
};

use crate::stage::{Stage, at, color, document, fill, whole, window_shadows};

/// A window that opens, goes off the output and comes back, by real motions at 60 frames a second.
#[test]
fn a_partial_redraw_is_a_full_one_in_every_frame_of_a_motion() {
    let mut stage = Stage::new((240, 160), 1.25, 0xff3d_3846);
    let size = (90, 70);
    let content = stage.picture(size, 2, document((180, 140), true));
    let frame = Node {
        radius: 15.0.into(),
        clip: true,
        shadows: window_shadows().map(Into::into).to_vec(),
        ..Node::new(at(20.3, 30.7, 90., 70.), Content::None)
    };
    let frame = stage.insert(stage.root, frame);
    stage.insert(frame, Node::new(at(0., 0., 90., 70.), whole(content, size)));
    let own = |value: &mut Value, go: &dyn Fn(&mut Motion)| {
        let Value::Own(motion) = value else { unreachable!() };
        go(motion);
    };
    let now = |i: u32| Time::ZERO + Duration::from_secs(1) * i / 60;
    let mut still = 0;
    for i in 0..90 {
        stage.now = now(i);
        let node = stage.scene.node_mut(frame).unwrap();
        match i {
            0 => {
                node.transform.scale = 0.5.into();
                own(&mut node.transform.scale, &|m| m.to(now(0), 1., Style::new(200, Curve::EaseOutExpo)));
            }
            20 => own(&mut node.rect.x, &|m| m.pull(now(20), 400., Spring::MOVE)),
            50 => own(&mut node.rect.x, &|m| m.pull(now(50), 100.6, Spring::MOVE)),
            55 => own(&mut node.rect.x, &|m| m.pull(now(55), 60.2, Spring::QUICK)),
            _ => {}
        }
        let sampled = stage.frame();
        let damage = stage.draw().damage;
        assert!(stage.shown() == stage.afresh(), "frame {i}");
        still += u32::from(!sampled.moving && damage.is_empty());
    }
    assert!(!stage.frame().moving);
    assert!(still > 20, "only {still} of 90 frames were still and cost nothing");
}

/// Two outputs share a renderer, and the blur for one takes textures that the other's has left.
#[test]
fn a_blur_does_not_depend_on_what_was_blurred_before_it() {
    let (large, small) = ((1280, 960), (960, 600));
    let noise = |x: i32, y: i32| {
        let part = |by: i32| ((x / 40 * by) ^ (y / 40 * (by + 6))) as u32 & 0xff;
        0xff00_0000 | part(37) << 16 | part(53) << 8 | part(91)
    };
    let mut different = Vec::new();
    for radius in [30., 37.5, 45., 60.] {
        let blurred = |stage: &mut Stage, size: (i32, i32)| {
            let id = stage.picture(size, 1, noise);
            let source = Rect::new(0., 0., f64::from(size.0), f64::from(size.1));
            let blur = Blur { radius, brightness: 1. };
            let content = Content::Wallpaper { id, source, blur, blurred: 1.0.into() };
            stage.insert(stage.root, Node::new(at(0., 0., source.width, source.height), content))
        };
        let mut stage = Stage::new(small, 1., 0xff18_181b);
        let other = blurred(&mut stage, large);
        let mut frame = stage.frame();
        frame.size = large;
        let mut target = stage.renderer.offscreen(large).unwrap();
        stage.renderer.draw(&frame, &mut target).unwrap();
        stage.scene.remove(other);
        blurred(&mut stage, small);
        let (ours, fresh) = (stage.image(), stage.afresh());
        let count = ours.pixels.iter().zip(&fresh.pixels).filter(|(a, b)| a != b).count();
        different.push((radius, count));
    }
    assert!(different.iter().all(|(_, count)| *count == 0), "{different:?}");
}

#[test]
fn a_scene_that_did_not_change_costs_nothing() {
    let mut stage = Stage::new((200, 150), 2., 0xff3d_3846);
    let frame = Node {
        radius: 15.0.into(),
        shadows: window_shadows().map(Into::into).to_vec(),
        ..Node::new(at(30., 25., 140., 100.), fill(0xffff_ffff))
    };
    stage.insert(stage.root, frame);
    assert_eq!(stage.draw().counters.passes, 1);
    let before = stage.renderer.counters();
    for _ in 0..10 {
        assert!(stage.draw().damage.is_empty());
    }
    assert_eq!(stage.renderer.counters(), before);
}

#[test]
fn a_blinking_cursor_in_a_window_is_the_only_thing_drawn() {
    let mut stage = Stage::new((200, 150), 2., 0xff3d_3846);
    let size = (100, 80);
    let content = stage.picture(size, 2, document((200, 160), true));
    let frame = Node { radius: 15.0.into(), clip: true, ..Node::new(at(30., 25., 100., 80.), Content::None) };
    let frame = stage.insert(stage.root, frame);
    stage.insert(frame, Node::new(at(0., 0., 100., 80.), whole(content, size)));
    stage.draw();
    let page = document((200, 160), true);
    let cursor = move |x: i32, y: i32| if (60..62).contains(&x) && (50..66).contains(&y) { !0 } else { page(x, y) };
    stage.repaint(content, size, 2, Some((60, 50, 2, 16)), cursor);
    let counters = stage.draw().counters;
    assert_eq!((counters.damaged, counters.draws, counters.shaded), (32, 1, 32));
}

#[test]
fn what_a_round_window_hides_is_not_drawn() {
    let mut stage = Stage::new((200, 150), 1., 0xff3d_3846);
    stage.insert(stage.root, Node::new(at(0., 0., 200., 150.), fill(0xff10_1010)));
    let hidden = stage.insert(stage.root, Node::new(at(40., 40., 60., 40.), fill(0xff20_2020)));
    let content = stage.picture((160, 120), 1, document((160, 120), true));
    let frame = Node { radius: 15.0.into(), clip: true, ..Node::new(at(20., 15., 160., 120.), Content::None) };
    let frame = stage.insert(stage.root, frame);
    stage.insert(frame, Node::new(at(0., 0., 160., 120.), whole(content, (160, 120))));
    let counters = stage.draw().counters;
    // The background without the window but for its four corner squares, and the window.
    assert_eq!((counters.draws, counters.shaded), (2, 200 * 150 + 4 * 15 * 15));
    stage.scene.node_mut(hidden).unwrap().shade = 0.5.into();
    assert!(stage.draw().damage.is_empty());
}

/// A client at 1.5 that draws its own shadow: 25 pixels of the surface around the window, in a buffer of 675 for 450.
#[test]
fn a_see_through_margin_of_a_scaled_buffer_hides_nothing() {
    let mut stage = Stage::new((450, 450), 1.5, 0xffff_ffff);
    let margin = |v: i32| !(37..638).contains(&v);
    let shadow = |x: i32, y: i32| -> u32 { if margin(x) || margin(y) { 0x4000_0000 } else { 0xff35_84e4 } };
    let id = ContentId(1);
    let pixels: Vec<u8> = (0..675 * 675).flat_map(|i| shadow(i % 675, i / 675).to_le_bytes()).collect();
    let picture = |renderer: &mut Renderer| {
        let texture = renderer.gles().import_memory(&pixels, Fourcc::Argb8888, (675, 675).into(), false).unwrap();
        let opaque = [Rectangle::new((25, 25).into(), (400, 400).into())];
        let opaque = Picture::regions(&opaque, Rectangle::from_size((675., 675.).into()), (450, 450).into());
        Picture {
            texture,
            size: (675, 675).into(),
            transform: Transform::Normal,
            opaque,
            buffer: None,
            memory: None,
            blank: false,
        }
    };
    stage.show(id, picture, None);
    stage.insert(stage.root, Node::new(at(0., 0., 450., 450.), whole(id, (675, 675))));
    let image = stage.image();
    // A quarter of black on white.
    for x in [2, 20, 30, 36, 645, 670] {
        let is = image.at(x, 300);
        assert!(is[0].abs_diff(191) <= 1, "at {x}: {is:?}");
    }
    assert!(image == stage.afresh());
}

fn clear(radius: f64) -> Node {
    let material = Material { color: Color::default(), blur: Some(Blur { radius, brightness: 1. }), border: None };
    Node { material: Some(material), ..Node::new(at(0., 0., 1., 1.), Content::None) }
}

/// Something in front of a blur hides what the blur sees, and goes away.
#[test]
fn a_blur_has_what_something_in_front_of_it_hides() {
    let mut stage = Stage::new((300, 200), 1., 0xff00_0000);
    stage.insert(stage.root, Node::new(at(105., 60., 40., 60.), fill(0xffff_ffff)));
    stage.insert(stage.root, Node { rect: at(20., 40., 80., 100.), ..clear(30.) });
    let front = stage.insert(stage.root, Node::new(at(102., 50., 60., 80.), fill(0xffff_0000)));
    stage.draw();
    assert!(stage.shown() == stage.afresh(), "hidden");
    stage.scene.node_mut(front).unwrap().rect = at(220., 50., 60., 80.);
    stage.draw();
    assert!(stage.shown() == stage.afresh(), "gone");
}

/// A game over the whole output has no blur of the panel below it to pay for.
#[test]
fn a_blur_that_is_hidden_altogether_costs_nothing() {
    let mut stage = Stage::new((300, 200), 1., 0xff00_0000);
    stage.insert(stage.root, Node::new(at(0., 0., 300., 200.), fill(0xff40_4040)));
    stage.insert(stage.root, Node { rect: at(0., 0., 300., 32.), ..clear(30.) });
    let game = stage.insert(stage.root, Node::new(at(0., 0., 300., 200.), fill(0xffff_0000)));
    let counters = stage.draw().counters;
    assert_eq!((counters.blurs, counters.draws, counters.passes), (0, 1, 1));
    stage.scene.node_mut(game).unwrap().visible = false;
    assert_eq!(stage.draw().counters.blurs, 1);
    assert!(stage.shown() == stage.afresh());
}

#[test]
fn a_blur_has_the_colour_behind_everything() {
    let mut stage = Stage::new((200, 150), 1., 0xff00_0000);
    stage.insert(stage.root, Node { rect: at(40., 30., 100., 80.), ..clear(30.) });
    stage.draw();
    stage.scene.set_output(stage.output, (200, 150), 1., color(0xffff_ffff));
    assert_eq!(stage.image().at(90, 70), [255; 4]);
}

/// A client that draws at 2 for an output at 1.5 or 1.25 stays as sharp as one filter leaves it.
#[test]
fn a_window_at_rest_on_a_fractional_output_has_no_small_copy() {
    for scale in [1.5, 1.25, 1.] {
        let mut stage = Stage::new((200, 150), scale, 0xff00_0000);
        let content = stage.picture((160, 120), 2, document((320, 240), true));
        stage.insert(stage.root, Node::new(at(20., 10., 160., 120.), whole(content, (160, 120))));
        let before = stage.renderer.counters().objects;
        let counters = stage.draw().counters;
        assert_eq!((counters.passes, stage.renderer.counters().objects - before), (1, 0), "scale {scale}");
    }
}

/// The blurred copy of a wallpaper is drawn into a texture that something else was in.
#[test]
fn a_see_through_wallpaper_shows_nothing_of_what_was_in_its_texture() {
    let mut stage = Stage::new((256, 256), 1., 0xff00_0000);
    let source = dwerg_scene::Rect::new(0., 0., 256., 256.);
    let paper = |id| Content::Wallpaper { id, source, blur: Blur { radius: 60., brightness: 1. }, blurred: 1.0.into() };
    let white = stage.picture((256, 256), 1, |_, _| !0);
    let node = stage.insert(stage.root, Node::new(source, paper(white)));
    stage.draw();
    stage.scene.node_mut(node).unwrap().visible = false;
    stage.renderer.remove_picture(white);
    stage.draw();
    let clear = stage.picture((256, 256), 1, |_, _| 0x8000_0000);
    let shown = stage.scene.node_mut(node).unwrap();
    (shown.visible, shown.content) = (true, paper(clear));
    assert_eq!(stage.image().at(128, 128), [0, 0, 0, 255]);
}
