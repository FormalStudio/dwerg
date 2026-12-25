//! Pictures of frames with synthetic buffers, held against golden images. WP 1B's.
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

mod damage;
mod look;
mod outputs;
mod pool;
#[allow(clippy::disallowed_methods, reason = "it draws as a window does, and counts nothing")]
mod screen;
mod shapes;
mod stage;
mod turned;

use dwerg_scene::Node;
use stage::{Stage, at, fill};

#[test]
fn a_frame_is_drawn_without_a_compositor() {
    let mut stage = Stage::new((64, 48), 1., 0xff00_0000);
    stage.insert(stage.root, Node::new(at(8., 8., 16., 16.), fill(0xff35_84e4)));
    let image = stage.image();
    assert_eq!((image.at(7, 8), image.at(8, 8)), ([0, 0, 0, 255], [0x35, 0x84, 0xe4, 255]));
}
