//! The textures of blurs and groups, used again for whatever comes next.

use dwerg_scene::{Blur, Color, Content, Material, Node, NodeId, Rect};

use crate::stage::{Stage, at, fill, noise, whole};

const SIZE: (i32, i32) = (640, 400);

/// An output with much to see behind a blur.
fn stage() -> Stage {
    let mut stage = Stage::new(SIZE, 1., 0xff00_0000);
    let picture = stage.picture(SIZE, 1, noise);
    stage.insert(stage.root, Node::new(at(0., 0., 640., 400.), whole(picture, SIZE)));
    stage
}

fn glass(rect: Rect) -> Node {
    let blur = Some(Blur { radius: 30., brightness: 1. });
    let material = Some(Material { color: Color::default(), blur, border: None });
    Node { material, ..Node::new(rect, Content::None) }
}

/// A menu that is see-through as one picture, with a blur in it.
fn menu(stage: &mut Stage, rect: Rect) -> NodeId {
    let menu = stage.insert(stage.root, Node { group: true, opacity: 0.6.into(), ..glass(rect) });
    stage.insert(menu, Node::new(at(4., 4., 40., 12.), fill(0xffff_0000)));
    menu
}

/// The width and the height change on their own, as those of a window that somebody resizes.
fn between(step: i32) -> Rect {
    let share = |steps: i32| f64::from((step % (2 * steps) - steps).abs()) / f64::from(steps);
    Rect::new(20., 20., 40. + 560. * share(40), 40. + 320. * share(25))
}

#[test]
fn what_gets_smaller_and_larger_again_makes_no_texture() {
    for grouped in [false, true] {
        let mut stage = stage();
        let largest = between(0);
        let node = if grouped { menu(&mut stage, largest) } else { stage.insert(stage.root, glass(largest)) };
        assert!(stage.draw().counters.objects > 0);
        for step in 1..200 {
            stage.scene.node_mut(node).unwrap().rect = between(step).into();
            assert_eq!(stage.draw().counters.objects, 0, "grouped: {grouped}, step {step}");
        }
    }
}

/// What a blur reads is cut off at the edge of the output.
#[test]
fn a_blur_that_is_dragged_over_an_edge_makes_no_texture() {
    let mut stage = stage();
    let place = |step: i32| Rect::new(200. + 6. * f64::from(step), 100. + 4. * f64::from(step), 300., 200.);
    let window = stage.insert(stage.root, glass(place(0)));
    stage.draw();
    for step in (1..80).chain((0..80).rev()) {
        stage.scene.node_mut(window).unwrap().rect = place(step).into();
        assert_eq!(stage.draw().counters.objects, 0, "step {step}");
    }
}

/// What opens is small at first. It makes textures as often as it doubles, and not at every step.
#[test]
fn what_gets_larger_makes_few_textures() {
    let mut stage = stage();
    let place = |step: i32| Rect::new(10., 10., 3. * f64::from(step), 1.9 * f64::from(step));
    let window = stage.insert(stage.root, glass(place(1)));
    let made = (1..200).filter(|step| {
        stage.scene.node_mut(window).unwrap().rect = place(*step).into();
        stage.draw().counters.objects > 0
    });
    let made = made.count();
    assert!(made <= 6, "{made} of 200 frames made one");
}

#[test]
fn a_picture_does_not_depend_on_which_texture_it_got() {
    let mut stage = stage();
    let glass = stage.insert(stage.root, glass(between(0)));
    let menu = menu(&mut stage, between(0));
    for step in (0..100).step_by(3) {
        stage.scene.node_mut(glass).unwrap().rect = between(step).into();
        stage.scene.node_mut(menu).unwrap().rect = between(step + 30).into();
        assert!(stage.image() == stage.afresh(), "step {step}");
    }
}
