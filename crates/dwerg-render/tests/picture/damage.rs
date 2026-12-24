//! What is drawn again, and that it is right.

use dwerg_scene::{Content, Level, Node, Rect};

use crate::stage::{Stage, at, color, document, fill, whole, window_shadows};

/// Numbers that look random and are the same on every run.
struct Numbers(u64);

impl Numbers {
    fn below(&mut self, limit: u64) -> u64 {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) % limit
    }

    fn between(&mut self, from: f64, to: f64) -> f64 {
        from + (to - from) * self.below(1 << 20) as f64 / f64::from(1 << 20)
    }
}

#[test]
fn a_partial_redraw_is_a_full_one() {
    for scale in [1., 1.5, 2.] {
        let mut numbers = Numbers(7);
        let mut stage = Stage::new((240, 160), scale, 0xff3d_3846);
        let size = (90, 70);
        let mut windows = Vec::new();
        for i in 0..4 {
            let content = stage.picture(size, 2, document((180, 140), i % 2 == 0));
            let frame = Node {
                radius: 15.0.into(),
                clip: true,
                shadows: window_shadows().map(Into::into).to_vec(),
                hairline: Some((color(0x40ff_ffff), 1.)),
                ..Node::new(at(20. + 30. * f64::from(i), 10. + 20. * f64::from(i), 90., 70.), Content::None)
            };
            let frame = stage.insert(stage.root, frame);
            let picture = stage.insert(frame, Node::new(at(0., 0., 90., 70.), whole(content, size)));
            let part = Node { fade: (6.0.into(), 6.0.into()), ..Node::new(at(50., 40., 50., 40.), fill(0x80ff_0000)) };
            stage.insert(frame, part);
            windows.push((frame, picture, content));
        }
        stage.draw();
        let mut partial = 0;
        for step in 0..60 {
            let (frame, picture, content) = windows[numbers.below(4) as usize];
            match numbers.below(8) {
                0 => {
                    let rect = Rect::new(numbers.between(-40., 200.), numbers.between(-40., 130.), 90., 70.);
                    stage.scene.node_mut(frame).unwrap().rect = rect.into();
                }
                1 => stage.scene.node_mut(frame).unwrap().transform.scale = numbers.between(0.3, 1.2).into(),
                2 => stage.scene.node_mut(frame).unwrap().opacity = numbers.between(0., 1.).into(),
                3 => stage.scene.node_mut(picture).unwrap().shade = numbers.between(0., 1.).into(),
                4 => stage.scene.restack(frame, None),
                5 => {
                    let node = stage.scene.node_mut(frame).unwrap();
                    node.level = if node.level == Level::Normal { Level::Above } else { Level::Normal };
                    stage.scene.restack(frame, None);
                }
                6 => stage.scene.node_mut(frame).unwrap().radius = numbers.between(0., 30.).into(),
                _ => {
                    let (x, y) = (numbers.below(120) as i32, numbers.below(100) as i32);
                    let (w, h) = (1 + numbers.below(40) as i32, 1 + numbers.below(30) as i32);
                    let dark = numbers.below(2) == 0;
                    let page = document((180, 140), dark);
                    // Only what is in the damage is different, as a client promises.
                    let old = stage.picture_of(content);
                    let new = move |px: i32, py: i32| {
                        let inside = px >= x && py >= y && px < x + w && py < y + h;
                        if inside { page(px, py) ^ 0x0030_3030 } else { old[(py * 180 + px) as usize] }
                    };
                    stage.repaint(content, size, 2, Some((x, y, w, h)), new);
                }
            }
            let drawn = stage.draw();
            let all = (240. * scale * 160. * scale) as u64;
            partial += u32::from(drawn.counters.damaged < all);
            let (shown, whole) = (stage.shown(), stage.afresh());
            if shown != whole {
                dwerg_test::golden::write(&dwerg_test::root().join("artifacts/partial.png"), &shown).unwrap();
                dwerg_test::golden::write(&dwerg_test::root().join("artifacts/full.png"), &whole).unwrap();
            }
            assert!(shown == whole, "scale {scale}, step {step}: see artifacts/partial.png and artifacts/full.png");
        }
        assert!(partial > 40, "only {partial} of 60 frames were partial");
    }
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
