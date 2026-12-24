//! Pictures of frames with synthetic buffers, held against golden images. WP 1B's.
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

use dwerg_render::{Frame, OutputId, Rect, Renderer, Time};
use dwerg_scene::{Color, Content, Node, Scene};
use dwerg_test::Image;

fn frame(size: (i32, i32), fill: impl FnOnce(&mut Scene, dwerg_scene::NodeId)) -> Frame {
    let output = OutputId::new(1).unwrap();
    let mut scene = Scene::new();
    let root = scene.set_output(output, size, 1., Color::from_argb(0xff00_0000));
    fill(&mut scene, root);
    scene.sample(output, Time::ZERO).unwrap()
}

#[test]
fn a_frame_is_drawn_without_a_compositor() {
    let mut renderer = Renderer::software().unwrap();
    let mut target = renderer.offscreen((64, 48)).unwrap();
    let frame = frame((64, 48), |scene, root| {
        let blue = Content::Color(Color::from_argb(0xff35_84e4).into());
        scene.insert(root, Node::new(Rect::new(8., 8., 16., 16.), blue));
    });
    renderer.draw(&frame, &mut target).unwrap();
    let image = Image::from(renderer.read(&mut target).unwrap());
    assert_eq!((image.at(7, 8), image.at(8, 8)), ([0, 0, 0, 255], [0x35, 0x84, 0xe4, 255]));
}
