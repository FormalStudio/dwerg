//! Several outputs at once, turned, with buffers of any age: what is on each is what a renderer draws that starts anew.

use dwerg_scene::{Blur, Color, Content, ContentId, Level, Material, Node, NodeId, OutputId, Rect};
use dwerg_test::Image;
use smithay::utils::Transform;

use crate::{
    screen::{Screen, Wrong},
    stage::{Stage, at, color, document, fill, whole, window_shadows},
};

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

    fn of(&mut self, all: &[NodeId]) -> NodeId {
        all[self.below(all.len() as u64) as usize]
    }
}

const SIZE: (i32, i32) = (240, 160);
const WINDOW: (i32, i32) = (90, 70);

/// What there is on one output.
struct Things {
    wallpaper: NodeId,
    windows: Vec<NodeId>,
    /// Blurs, two alone and one in a group.
    glass: Vec<NodeId>,
    /// Opaque, half see-through, and with a soft edge.
    plain: Vec<NodeId>,
}

fn glass(radius: f64) -> Node {
    let blur = Some(Blur { radius, brightness: 0.8 });
    let material = Material { color: color(0x8024_2424), blur, border: Some((color(0x30ff_ffff), 1.)) };
    Node { material: Some(material), radius: 12.0.into(), ..Node::new(Rect::default(), Content::None) }
}

fn furnish(stage: &mut Stage, root: NodeId, wallpaper: ContentId, windows: &[ContentId]) -> Things {
    let all = Rect::new(0., 0., 240., 160.);
    let blur = Blur { radius: 24., brightness: 0.6 };
    let paper = Content::Wallpaper { id: wallpaper, source: all, blur, blurred: 0.0.into() };
    let wallpaper = stage.insert(root, Node::new(all, paper));
    let plain = [0xffc0_1c28, 0x8026_a269, 0xffe5_a50a];
    let plain = (0..3).map(|i| {
        let fade = if i == 2 { (8.0.into(), 8.0.into()) } else { (0.0.into(), 0.0.into()) };
        let rect = at(15. + 70. * f64::from(i), 100., 60., 45.);
        stage.insert(root, Node { fade, ..Node::new(rect, fill(plain[i as usize])) })
    });
    let plain = plain.collect();
    let windows = windows.iter().zip(0..).map(|(content, i)| {
        let frame = Node {
            radius: 15.0.into(),
            clip: true,
            shadows: window_shadows().map(Into::into).to_vec(),
            hairline: Some((color(0x40ff_ffff), 1.)),
            ..Node::new(at(20. + 40. * f64::from(i), 10. + 25. * f64::from(i), 90., 70.), Content::None)
        };
        let frame = stage.insert(root, frame);
        stage.insert(frame, Node::new(at(0., 0., 90., 70.), whole(*content, WINDOW)));
        let part = Node { fade: (6.0.into(), 6.0.into()), ..Node::new(at(50., 40., 50., 40.), fill(0x80ff_0000)) };
        stage.insert(frame, part);
        frame
    });
    let windows = windows.collect();
    let menu = stage.insert(root, Node { rect: at(130., 20., 70., 60.), group: true, ..glass(12.) });
    stage.insert(menu, Node::new(at(10., 10., 50., 12.), fill(0xffff_ffff)));
    let low = stage.insert(root, Node { rect: at(30., 70., 80., 50.), ..glass(20.) });
    let high = stage.insert(root, Node { rect: at(80., 60., 60., 60.), ..glass(8.) });
    Things { wallpaper, windows, glass: vec![menu, low, high], plain }
}

/// Changes one thing of an output.
fn change(numbers: &mut Numbers, stage: &mut Stage, output: OutputId, things: &Things, scale: f64) -> String {
    let all: Vec<NodeId> = [&things.windows, &things.glass, &things.plain].into_iter().flatten().copied().collect();
    let node = numbers.of(&all);
    let what = numbers.below(14);
    match what {
        0..=2 => {
            let (x, y) = (numbers.between(-100., 240.), numbers.between(-80., 170.));
            let rect = &mut stage.scene.node_mut(node).unwrap().rect;
            (rect.x, rect.y) = (x.into(), y.into());
        }
        3 => stage.scene.node_mut(node).unwrap().rect.width = numbers.between(20., 200.).into(),
        4 => stage.scene.node_mut(node).unwrap().transform.scale = numbers.between(0.2, 1.3).into(),
        5 => {
            let opacity = if numbers.below(2) == 0 { 1. } else { numbers.between(0., 1.) };
            stage.scene.node_mut(node).unwrap().opacity = opacity.into();
        }
        6 => stage.scene.node_mut(node).unwrap().shade = numbers.between(0., 1.).into(),
        7 => stage.scene.restack(node, None),
        8 => {
            let other = numbers.of(&all);
            stage.scene.restack(node, Some(other));
        }
        9 => {
            let shown = stage.scene.node_mut(node).unwrap();
            shown.level = if shown.level == Level::Normal { Level::Above } else { Level::Normal };
            stage.scene.restack(node, None);
        }
        10 => {
            let shown = stage.scene.node_mut(node).unwrap();
            shown.visible = !shown.visible;
        }
        11 => stage.scene.node_mut(node).unwrap().radius = numbers.between(0., 30.).into(),
        12 => {
            let strength = [0., 0.5, 1.][numbers.below(3) as usize];
            let paper = stage.scene.node_mut(things.wallpaper).unwrap();
            if let Content::Wallpaper { blurred, .. } = &mut paper.content {
                *blurred = strength.into();
            }
            stage.scene.node_mut(numbers.of(&things.glass)).unwrap().blurred = strength.into();
        }
        _ => {
            let size = ((240. * scale) as i32, (160. * scale) as i32);
            let gray = numbers.between(0., 1.) as f32;
            stage.scene.set_output(output, size, scale, Color { r: gray, g: gray, b: gray, a: 1. });
            // The colour shows only without a wallpaper.
            let paper = stage.scene.node_mut(things.wallpaper).unwrap();
            paper.visible = numbers.below(2) == 0;
        }
    }
    format!("{what} of {node:?}")
}

fn repaint(numbers: &mut Numbers, stage: &mut Stage, content: ContentId) -> String {
    let (x, y) = (numbers.below(120) as i32, numbers.below(100) as i32);
    let (w, h) = (1 + numbers.below(40) as i32, 1 + numbers.below(30) as i32);
    let page = document((180, 140), numbers.below(2) == 0);
    // Only what is in the damage is different, as a client promises.
    let old = stage.picture_of(content);
    let new = move |px: i32, py: i32| {
        let inside = px >= x && py >= y && px < x + w && py < y + h;
        if inside { page(px, py) ^ 0x0030_3030 } else { old[(py * 180 + px) as usize] }
    };
    stage.repaint(content, WINDOW, 2, Some((x, y, w, h)), new);
    "new pixels".into()
}

fn save(name: &str, (width, height): (u32, u32), pixels: &[u8]) {
    let path = dwerg_test::root().join("artifacts").join(format!("{name}.png"));
    dwerg_test::golden::write(&path, &Image { width, height, pixels: pixels.to_vec() }).unwrap();
}

fn wide(name: &str, seed: u64, outputs: &[(f64, Transform)], buffers: usize, steps: u32) {
    let mut numbers = Numbers(seed);
    // The stage's own output shows nothing.
    let mut stage = Stage::new((8, 8), 1., 0xff00_0000);
    let wallpaper = stage.picture(SIZE, 1, |x, y| 0xff00_0000 | ((x * 255 / 240) << 16 | (y * 255 / 160) << 8) as u32);
    let windows: Vec<ContentId> = (0..3).map(|i| stage.picture(WINDOW, 2, document((180, 140), i % 2 == 0))).collect();
    let mut screens = Vec::new();
    for (i, (scale, transform)) in outputs.iter().enumerate() {
        let size = ((240. * scale) as i32, (160. * scale) as i32);
        let screen = Screen::new(&mut stage, i as u32 + 2, (size, *scale, *transform), buffers);
        let things = furnish(&mut stage, screen.root, wallpaper, &windows);
        screens.push((screen, things, *scale));
    }
    let mut partial = 0;
    for step in 0..steps {
        let mut done = Vec::new();
        for _ in 0..=numbers.below(2) {
            if numbers.below(6) == 0 {
                let content = windows[numbers.below(3) as usize];
                done.push(repaint(&mut numbers, &mut stage, content));
            } else {
                let (screen, things, scale) = &screens[numbers.below(screens.len() as u64) as usize];
                done.push(change(&mut numbers, &mut stage, screen.output, things, *scale));
            }
        }
        for (i, (screen, _, scale)) in screens.iter_mut().enumerate() {
            let drawn = screen.draw(&mut stage, numbers.below(buffers as u64) as usize);
            partial += u32::from(drawn < (240. * *scale * 160. * *scale) as u64);
            if let Some(Wrong { what, shown, truth }) = screen.compare(&mut stage) {
                let mode = screen.mode(&stage);
                save(&format!("{name}-partial"), mode, &shown);
                save(&format!("{name}-full"), mode, &truth);
                panic!("output {i}, step {step}, {done:?}: {what}, see artifacts/{name}-*.png");
            }
        }
    }
    assert!(partial > steps / 3, "only {partial} of {steps} frames were partial");
}

#[test]
fn one_output_in_one_buffer() {
    wide("one", 7, &[(1., Transform::Normal)], 1, 150);
}

#[test]
fn two_outputs_with_two_buffers() {
    wide("two", 11, &[(1.5, Transform::Normal), (2., Transform::Normal)], 2, 60);
}

#[test]
fn a_turned_output_with_three_buffers() {
    wide("turned", 13, &[(1.25, Transform::_90)], 3, 100);
}

#[test]
fn turned_and_mirrored_outputs() {
    wide("mirrored", 17, &[(1., Transform::_270), (1.25, Transform::Flipped)], 3, 70);
}

/// Displays that come and go leave nothing behind.
#[test]
fn an_output_that_is_gone_takes_its_blurs_with_it() {
    let mut stage = Stage::new((200, 150), 1., 0xff20_2020);
    let mut warm = 0;
    for turn in 0..100 {
        let output = OutputId::new(2 + turn).unwrap();
        let root = stage.scene.set_output(output, (200, 150), 1., color(0xff40_4040));
        stage.insert(root, Node { rect: at(20., 20., 90., 70.), ..glass(20.) });
        let menu = Node { rect: at(90., 20., 90., 70.), group: true, opacity: 0.5.into(), ..glass(20.) };
        let menu = stage.insert(root, menu);
        stage.insert(menu, Node::new(at(10., 10., 50., 12.), fill(0xffff_ffff)));
        let frame = stage.scene.sample(output, stage.now).unwrap();
        let mut target = stage.renderer.offscreen(frame.size).unwrap();
        stage.renderer.draw(&frame, &mut target).unwrap();
        stage.scene.remove_output(output);
        stage.renderer.forget_output(output);
        if turn == 0 {
            warm = stage.renderer.counters().objects;
        }
    }
    assert_eq!(stage.renderer.counters().objects, warm);
}

/// By hand, as the protocol says it: mirrored from left to right, and then turned counter clockwise.
#[test]
fn a_picture_of_a_turned_display_is_the_pixels_of_its_panel() {
    // Red is above on the left, green is above on the right and blue is below on the left.
    let corners = [
        (Transform::Normal, [[0, 0], [2, 0], [0, 1]]),
        (Transform::_90, [[0, 2], [0, 0], [1, 2]]),
        (Transform::_180, [[2, 1], [0, 1], [2, 0]]),
        (Transform::_270, [[1, 0], [1, 2], [0, 0]]),
        (Transform::Flipped, [[2, 0], [0, 0], [2, 1]]),
        (Transform::Flipped90, [[0, 0], [0, 2], [1, 0]]),
        (Transform::Flipped180, [[0, 1], [2, 1], [0, 0]]),
        (Transform::Flipped270, [[1, 2], [1, 0], [0, 2]]),
    ];
    let mut stage = Stage::new((3, 2), 1., 0xff00_0000);
    let colors = [0xffff_0000, 0xff00_ff00, 0xff00_00ff];
    for ((x, y), argb) in [(0., 0.), (2., 0.), (0., 1.)].into_iter().zip(colors) {
        stage.insert(stage.root, Node::new(at(x, y, 1., 1.), fill(argb)));
    }
    for (at, (transform, places)) in corners.into_iter().enumerate() {
        let mut target = stage.renderer.offscreen_turned((3, 2), transform).unwrap();
        stage.renderer.draw(&stage.frame(), &mut target).unwrap();
        let panel: Image = stage.renderer.read(&mut target).unwrap().into();
        assert_eq!((panel.width, panel.height), if at % 2 == 1 { (2, 3) } else { (3, 2) }, "{transform:?}");
        for ([x, y], argb) in places.into_iter().zip(colors) {
            let [_, r, g, b] = u32::to_be_bytes(argb);
            assert_eq!(panel.at(x, y), [r, g, b, 255], "{transform:?}");
        }
    }
}
