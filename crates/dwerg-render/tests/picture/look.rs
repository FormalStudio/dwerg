//! Blurs, groups and small copies: everything that takes a pass of its own.

use std::time::Duration;

use dwerg_anim::{Carry, Hand, Over, Pace, Way};
use dwerg_scene::{
    Blur, Carried, Color, Content, Material, Motion, Node, NodeId, Paint, Point, Rect, Size, Snap, Time, Value,
};
use dwerg_test::{budget, golden};

use crate::stage::{Stage, at, color, document, fill, name, whole, window_shadows};

/// The owner's values: `docs/design/shared/spec.md`, "Material".
fn material(dark: bool) -> Material {
    let (color, brightness) = if dark { (color(0xcc24_2424), 0.6) } else { (color(0xdbfa_fafa), 1.) };
    Material { color, blur: Some(Blur { radius: 30., brightness }), border: Some((self::color(0x1aff_ffff), 1.)) }
}

fn popup(dark: bool) -> Node {
    Node { radius: 18.0.into(), material: Some(material(dark)), ..Node::new(Rect::default(), Content::None) }
}

fn stripes(x: i32, y: i32) -> u32 {
    let colors = [0xffe0_1b24, 0xfff6_d32d, 0xff33_d17a, 0xff35_84e4, 0xffff_ffff, 0xff24_1f31];
    colors[((x + y / 2) / 40).rem_euclid(6) as usize]
}

/// A wallpaper, and the node that shows it.
fn wallpaper(stage: &mut Stage, size: (i32, i32), scale: i32) -> NodeId {
    let picture = stage.picture(size, scale, stripes);
    stage.insert(stage.root, Node::new(at(0., 0., f64::from(size.0), f64::from(size.1)), whole(picture, size)))
}

#[test]
fn a_material_blurs_what_is_behind_it() {
    for dark in [true, false] {
        for scale in [1, 2] {
            let mut stage = Stage::new((240, 160), f64::from(scale), 0xff00_0000);
            wallpaper(&mut stage, (240, 160), scale);
            let shadows = window_shadows().map(Into::into).to_vec();
            stage.insert(stage.root, Node { rect: at(50., 30., 140., 100.), shadows, ..popup(dark) });
            golden!("picture", &name("material", dark, f64::from(scale)), &stage.image());
        }
    }
}

/// Black beside white, blurred: across the edge that is the integral of a Gaussian.
#[test]
fn a_blur_is_a_gaussian_of_its_radius() {
    for (scale, radius) in [(1., 30.), (1.25, 30.), (1.5, 30.), (2., 30.), (1., 60.), (1., 16.)] {
        let mut stage = Stage::new((400, 128), scale, 0xff00_0000);
        stage.insert(stage.root, Node::new(at(200., 0., 200., 128.), fill(0xffff_ffff)));
        let blur = Some(Blur { radius, brightness: 1. });
        let clear = Material { color: Color::default(), blur, border: None };
        let all = Node { material: Some(clear), ..Node::new(at(0., 0., 400., 128.), Content::None) };
        stage.insert(stage.root, all);
        let image = stage.image();
        let sigma = radius * scale / 2.;
        // The integral, from the edge on, in steps of a tenth of a pixel.
        let bell = |x: f64| (-x * x / (2. * sigma * sigma)).exp() / (sigma * std::f64::consts::TAU.sqrt());
        let (mut sum, mut worst) = (0.5, 0_f64);
        for step in 0..(3. * sigma) as u32 {
            // The middle of a pixel is half a pixel from the edge.
            let from = if step == 0 { 0. } else { f64::from(step) - 0.5 };
            let to = f64::from(step) + 0.5;
            sum +=
                (0..10).map(|i| bell(from + (to - from) * (f64::from(i) + 0.5) / 10.)).sum::<f64>() * (to - from) / 10.;
            let light = f64::from(image.at((200. * scale) as u32 + step, (64. * scale) as u32)[0]) / 255.;
            worst = worst.max((light - sum).abs());
        }
        assert!(worst < 0.025, "scale {scale}, radius {radius}: {worst:.3} from a Gaussian");
    }
}

#[test]
fn a_blur_comes_in_by_its_strength() {
    let mut stage = Stage::new((200, 100), 1., 0xff00_0000);
    stage.insert(stage.root, Node::new(at(100., 0., 100., 100.), fill(0xffff_ffff)));
    let clear = Material { color: Color::default(), blur: Some(Blur { radius: 30., brightness: 1. }), border: None };
    let over = Node { material: Some(clear), ..Node::new(at(0., 0., 200., 100.), Content::None) };
    let over = stage.insert(stage.root, over);
    let mut light = |blurred: f64| {
        stage.scene.node_mut(over).unwrap().blurred = blurred.into();
        i32::from(stage.image().at(105, 50)[0])
    };
    let (none, half, all) = (light(0.), light(0.5), light(1.));
    assert_eq!(none, 255);
    assert!(all < 180 && (half - (none + all) / 2).abs() <= 1, "{none}, {half}, {all}");
}

/// A popup that slides over something still: what is behind it does not flicker.
#[test]
fn a_blur_stays_still_under_a_surface_that_moves() {
    let mut stage = Stage::new((300, 140), 1., 0xff00_0000);
    wallpaper(&mut stage, (300, 140), 1);
    let popup = stage.insert(stage.root, Node { snap: Snap::Off, ..popup(true) });
    let mut before = None;
    for step in 0..40 {
        stage.scene.node_mut(popup).unwrap().rect = at(60. + f64::from(step) * 0.7, 20., 160., 100.);
        let image = stage.image();
        let now: Vec<u8> = (100..210).map(|x| image.at(x, 70)[1]).collect();
        if let Some(before) = before.replace(now.clone()) {
            let most = now.iter().zip(&before).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
            assert!(most <= 1, "step {step}: {most} levels from one frame to the next");
        }
    }
}

#[test]
fn a_blur_is_made_again_only_for_a_change_behind_it() {
    let mut stage = Stage::new((400, 300), 1., 0xff00_0000);
    let wallpaper = wallpaper(&mut stage, (400, 300), 1);
    let near = stage.insert(stage.root, Node::new(at(130., 40., 20., 20.), fill(0xffff_ffff)));
    let far = stage.insert(stage.root, Node::new(at(300., 250., 20., 20.), fill(0xffff_ffff)));
    let popup = stage.insert(stage.root, Node { rect: at(20., 20., 100., 80.), ..popup(true) });
    let front = stage.insert(stage.root, Node::new(at(40., 40., 10., 10.), fill(0xffff_ffff)));
    let mut blurs = |change: &dyn Fn(&mut Stage)| {
        change(&mut stage);
        let blurs = stage.draw().counters.blurs;
        assert!(stage.shown() == stage.afresh(), "a partial redraw is not a full one");
        blurs
    };
    let paint = |id: NodeId, argb: u32| move |stage: &mut Stage| stage.scene.node_mut(id).unwrap().content = fill(argb);
    assert_eq!(blurs(&|_| ()), 1);
    assert_eq!(blurs(&paint(far, 0xffff_0000)), 0, "far away");
    assert_eq!(blurs(&paint(front, 0xffff_0000)), 0, "in front");
    assert_eq!(blurs(&|stage| stage.scene.node_mut(popup).unwrap().opacity = 0.5.into()), 0, "its opacity");
    assert_eq!(blurs(&paint(near, 0xffff_0000)), 1, "within its reach");
    assert_eq!(blurs(&|stage| stage.scene.node_mut(wallpaper).unwrap().shade = 0.5.into()), 1, "behind it");
    assert_eq!(blurs(&|stage| stage.scene.remove(near)), 1, "gone");
}

/// The overview as it opens: the blurred wallpaper comes in behind, the workspace with its windows gets smaller, and
/// everything follows one progress. With a material, the windows are see-through and have it behind their left half.
fn overview(stage: &mut Stage, size: (i32, i32), windows: i32, sidebar: Option<Material>) -> dwerg_scene::ProgressId {
    let progress = stage.scene.add_progress(Motion::at(0.));
    let (w, h) = (f64::from(size.0), f64::from(size.1));
    let shared =
        |from: f64, to: f64| Value::Shared { progress, stops: vec![(0., Motion::at(from)), (1., Motion::at(to))] };
    let picture = stage.picture(size, 1, stripes);
    let source = Rect::new(0., 0., w, h);
    let blur = Blur { radius: 60., brightness: 0.6 };
    let backdrop = Content::Wallpaper { id: picture, source, blur, blurred: shared(0., 1.) };
    stage.insert(stage.root, Node::new(source, backdrop));
    let mut workspace = Node {
        radius: dwerg_scene::Corners { top_left: 0., top_right: 0., bottom_right: 0., bottom_left: 0. }
            .map(|_: &f64| shared(0., 30.)),
        clip: true,
        ..Node::new(source, whole(picture, size))
    };
    workspace.transform.scale = shared(1., 0.7);
    let workspace = stage.insert(stage.root, workspace);
    for i in 0..windows {
        let (x, y) = (f64::from(i % 3), f64::from(i / 3));
        let content = stage.picture((300, 200), 1, document((300, 200), i % 2 == 0));
        let mut window = Node {
            radius: 15.0.into(),
            clip: true,
            shadows: window_shadows().map(Into::into).to_vec(),
            ..Node::new(at(30. + 110. * x, 30. + 60. * y, 300., 200.), Content::None)
        };
        window.transform.scale = shared(1., 0.6);
        window.transform.x = shared(0., 60. * x - 60.);
        let window = stage.insert(workspace, window);
        let content = if sidebar.is_some() { Content::None } else { whole(content, (300, 200)) };
        let region = sidebar.map(|_| [Rect::new(0., 0., 150., 200.)].into());
        stage.insert(window, Node { material: sidebar, region, ..Node::new(at(0., 0., 300., 200.), content) });
    }
    progress
}

#[test]
fn a_wallpaper_is_blurred_once_for_the_overview() {
    let size = (640, 400);
    let mut stage = Stage::new(size, 1., 0xff00_0000);
    let progress = overview(&mut stage, size, 6, None);
    let start = stage.renderer.counters();
    // The way there and back, and the second frame of it is the last that may make something.
    let mut warm = start;
    let (mut most, mut shaded) = (0, 0);
    for step in 0..100 {
        let half = f64::from(step) / 50.;
        stage.scene.progress_mut(progress).unwrap().jump(if half < 1. { half } else { 2. - half });
        let drawn = stage.draw().counters;
        if step == 2 {
            warm = stage.renderer.counters();
        }
        most = most.max(if step > 2 { drawn.passes } else { 0 });
        shaded = shaded.max(if step > 2 { drawn.shaded } else { 0 });
    }
    let after = stage.renderer.counters() - warm;
    budget!("picture", "wallpaper-blurs", (stage.renderer.counters() - start).blurs as f64);
    budget!("picture", "shader-compilations", after.shaders as f64);
    budget!("picture", "objects-in-a-motion", after.objects as f64);
    budget!("picture", "overview-passes", most as f64);
    budget!("picture", "overview-shaded", shaded as f64 / f64::from(size.0 * size.1));
    golden!("picture", "overview-open", &{
        stage.scene.progress_mut(progress).unwrap().jump(1.);
        stage.image()
    });
    golden!("picture", "overview-half", &{
        stage.scene.progress_mut(progress).unwrap().jump(0.5);
        stage.image()
    });
}

/// A window under the pointer, below an open popup with a blur. At 2 the blur's radius is twice as many pixels, which
/// takes one more halving.
#[test]
fn a_window_dragged_under_a_popup_stays_in_budget() {
    let (mut passes, mut shaded) = (0, 0.);
    for scale in [1, 2] {
        let size = (640, 400);
        let mut stage = Stage::new(size, f64::from(scale), 0xff00_0000);
        wallpaper(&mut stage, size, scale);
        let content = stage.picture((300, 200), scale, document((300 * scale, 200 * scale), true));
        let window = Node {
            radius: 15.0.into(),
            clip: true,
            shadows: window_shadows().map(Into::into).to_vec(),
            ..Node::new(Rect::default(), Content::None)
        };
        let window = stage.insert(stage.root, window);
        stage.insert(window, Node::new(at(0., 0., 300., 200.), whole(content, (300, 200))));
        stage.insert(stage.root, Node { rect: at(400., 10., 220., 260.), ..popup(true) });
        let mut warm = stage.renderer.counters();
        for step in 0..60 {
            stage.scene.node_mut(window).unwrap().rect = at(20. + 5. * f64::from(step), 60., 300., 200.);
            let drawn = stage.draw().counters;
            if step == 1 {
                warm = stage.renderer.counters();
            } else if step > 1 {
                passes = passes.max(drawn.passes);
                shaded = f64::max(shaded, drawn.shaded as f64 / drawn.damaged as f64);
            }
        }
        let after = stage.renderer.counters() - warm;
        assert_eq!((after.objects, after.shaders), (0, 0));
    }
    budget!("picture", "drag-under-popup-passes", passes as f64);
    budget!("picture", "drag-under-popup-shaded", shaded);
}

/// A copy that only makes a picture nicer, of a size no texture can have.
#[test]
fn a_copy_that_cannot_be_made_does_not_cost_the_frame() {
    let mut stage = Stage::new((100, 100), 1., 0xff00_0000);
    let picture = stage.picture((100, 100), 1, stripes);
    let source = Rect::new(0., 0., 100., 100.);
    let paper =
        Content::Wallpaper { id: picture, source, blur: Blur { radius: 60., brightness: 1. }, blurred: 1.0.into() };
    stage.insert(stage.root, Node::new(source, paper));
    let frame = dwerg_render::Frame { size: (200_000, 100), ..stage.frame() };
    assert_eq!(stage.renderer.elements(&frame).unwrap().len(), 1);
    assert!(stage.image() == stage.afresh(), "the next frame has it again");
}

/// A picture of thin lines at every size: it gets no lighter, and nothing in it flickers from one size to the next.
#[test]
fn a_preview_keeps_its_light_at_every_size() {
    let mut stage = Stage::new((420, 320), 1., 0xff00_0000);
    let lines = stage.picture((400, 300), 1, |x, y| if x % 4 == 0 || y % 4 == 0 { !0 } else { 0xff00_0000 });
    let preview =
        stage.insert(stage.root, Node { snap: Snap::Off, ..Node::new(Rect::default(), whole(lines, (400, 300))) });
    let expected = 7. / 16. * 255.;
    let mut before: Option<f64> = None;
    for step in 0..60 {
        let scale = 1. - f64::from(step) / 70.;
        stage.scene.node_mut(preview).unwrap().rect = at(10., 10., 400. * scale, 300. * scale);
        let image = stage.image();
        let (w, h) = ((400. * scale) as u32, (300. * scale) as u32);
        // The middle, away from the edges.
        let (from, to) = ((10 + w / 4, 10 + h / 4), (10 + w * 3 / 4, 10 + h * 3 / 4));
        let lights = (from.1..to.1).flat_map(|y| (from.0..to.0).map(move |x| (x, y)));
        let (sum, count) = lights.fold((0., 0.), |(sum, n), (x, y)| (sum + f64::from(image.at(x, y)[0]), n + 1.));
        let light = sum / count;
        assert!((light - expected).abs() < 6., "at {scale:.2}: {light:.1} and not {expected:.1}");
        if let Some(before) = before.replace(light) {
            assert!((light - before).abs() < 4., "at {scale:.2}: from {before:.1} to {light:.1}");
        }
    }
}

#[test]
fn a_preview_of_a_window() {
    for dark in [true, false] {
        for scale in [1, 2] {
            let mut stage = Stage::new((300, 130), f64::from(scale), if dark { 0xff3d_3846 } else { 0xffde_ddda });
            let content = stage.picture((300, 200), scale, document((300 * scale, 200 * scale), dark));
            for (x, small) in [(10., 0.5), (170., 0.28), (262., 0.1)] {
                let mut window =
                    Node { radius: 15.0.into(), clip: true, ..Node::new(at(x, 10., 300., 200.), Content::None) };
                window.transform =
                    dwerg_scene::Transform { scale: small.into(), origin: Point::new(0., 0.), ..window.transform };
                let window = stage.insert(stage.root, window);
                stage.insert(window, Node::new(at(0., 0., 300., 200.), whole(content, (300, 200))));
            }
            golden!("picture", &name("preview", dark, f64::from(scale)), &stage.image());
        }
    }
}

fn milliseconds(ms: u64) -> Time {
    Time::ZERO + Duration::from_millis(ms)
}

fn carried(stage: &mut Stage, contents: [Content; 3], number: Content, dark: bool) -> Carried {
    let sheets = contents.into_iter().map(|content| (Size::new(64., 48.), 6., content)).collect();
    let count = Some((color(0xff35_84e4), number));
    Carried::new(&mut stage.scene, stage.root, sheets, count, if dark { 0.55 } else { 0.36 }).unwrap()
}

/// Three things picked up by the middle of the first.
fn lifted(at: (f64, f64)) -> Carry {
    let middles = [at, (at.0 + 80., at.1), (at.0 + 160., at.1)];
    Carry::lift(Time::ZERO, Hand::at(Time::ZERO, at.0, at.1), at, &middles, Pace::default())
}

/// Lifted, over a folder, refused and on the way home, by `docs/design/drag-and-drop.md`.
#[test]
fn what_a_hand_carries() {
    for dark in [true, false] {
        for scale in [1, 2] {
            let mut stage = Stage::new((480, 130), f64::from(scale), if dark { 0xff24_2424 } else { 0xfffa_fafa });
            let photo = |r: i32, g: i32| {
                move |x: i32, y: i32| {
                    let (x, y) = (x * 255 / (64 * scale), y * 255 / (48 * scale));
                    0xff00_0000 | (((x + r) / 2) << 16 | ((y + g) / 2) << 8 | ((510 - x - y) / 3)) as u32
                }
            };
            let photos = [photo(255, 60), photo(40, 230), photo(120, 120)].map(|p| stage.picture((64, 48), scale, p));
            let photos = || photos.map(|id| whole(id, (64, 48)));
            // A 3 as five bars.
            let number = stage.picture((23, 23), scale, |x, y| {
                let (x, y) = (x / scale, y / scale);
                let bar = (8..15).contains(&x) && [7, 11, 15].contains(&y) || x == 14 && (7..16).contains(&y);
                if bar { !0 } else { 0 }
            });
            let number = || whole(number, (23, 23));
            let mut over_a_folder = lifted((170.3, 50.6));
            over_a_folder.over(milliseconds(1000), Over::Thing);
            let mut refused = lifted((270.3, 50.6));
            refused.over(milliseconds(1000), Over::Refused);
            let mut home = lifted((350.4, 40.2));
            home.release(milliseconds(1000), Way::Home, &[(350.4, 70.2), (400.4, 100.2), (440.4, 50.2)]);
            let still = [(lifted((60.3, 50.6)), 2000), (over_a_folder, 2000), (refused, 2000), (home, 1090)];
            for (carry, at) in still {
                let node = carried(&mut stage, photos(), number(), dark);
                node.follow(&mut stage.scene, &carry, milliseconds(at));
            }
            golden!("picture", &name("carried", dark, f64::from(scale)), &stage.image());
        }
    }
}

#[test]
fn a_refused_stack_does_not_show_its_lower_sheets_through_the_upper_one() {
    let mut stage = Stage::new((120, 100), 1., 0xffff_ffff);
    let contents = [0xff00_00ff, 0xffff_0000, 0xffff_0000].map(fill);
    let node = carried(&mut stage, contents, Content::None, true);
    let mut carry = lifted((50., 45.));
    carry.over(milliseconds(1000), Over::Refused);
    node.follow(&mut stage.scene, &carry, milliseconds(2000));
    let frame = stage.frame();
    assert_eq!(frame.groups.len(), 1);
    assert!(frame.quads.iter().all(|quad| quad.group == Some(0) && quad.opacity == 1.));
    let image = stage.image();
    // Blue at 72% on white, with nothing of the red behind it.
    let expected = [71, 71, 255, 255];
    for (x, y) in [(30, 30), (50, 45), (70, 60)] {
        let is = image.at(x, y);
        assert!(is.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 1), "at {x},{y}: {is:?}");
    }
    // The picture itself is kept while only its opacity changes.
    let node = frame.groups[0].node;
    stage.scene.node_mut(node).unwrap().opacity = 0.6.into();
    assert_eq!(stage.draw().counters.passes, 1);
    assert!(stage.shown() == stage.afresh());
}

/// A menu that fades in as one picture: its blur is of what is behind the menu, and is there in each frame.
#[test]
fn a_group_with_a_blur_fades_as_one() {
    let mut stage = Stage::new((240, 160), 1., 0xff00_0000);
    wallpaper(&mut stage, (240, 160), 1);
    let menu = stage.insert(stage.root, Node { rect: at(40., 30., 160., 100.), group: true, ..popup(true) });
    stage.insert(menu, Node::new(at(20., 20., 120., 20.), fill(0xffff_ffff)));
    let whole = stage.image();
    stage.scene.node_mut(menu).unwrap().visible = false;
    let none = stage.image();
    stage.scene.node_mut(menu).unwrap().visible = true;
    stage.scene.node_mut(menu).unwrap().opacity = 0.5.into();
    let half = stage.image();
    assert!(half == stage.afresh());
    for (x, y) in [(120, 80), (60, 60), (190, 120), (100, 100)] {
        let (a, b, c) = (whole.at(x, y), none.at(x, y), half.at(x, y));
        for i in 0..3 {
            let expected = (i32::from(a[i]) + i32::from(b[i])) / 2;
            assert!((i32::from(c[i]) - expected).abs() <= 2, "at {x},{y}: {a:?} and {b:?} give {c:?}");
        }
    }
}

#[test]
fn what_is_not_used_is_freed() {
    let mut stage = Stage::new((240, 160), 1., 0xff00_0000);
    wallpaper(&mut stage, (240, 160), 1);
    let popup = stage.insert(stage.root, Node { rect: at(40., 30., 160., 100.), ..popup(true) });
    let objects = |stage: &mut Stage, seconds: u64, open: bool| {
        stage.now = Time::ZERO + Duration::from_secs(seconds);
        stage.scene.node_mut(popup).unwrap().visible = open;
        stage.draw().counters.objects
    };
    assert!(objects(&mut stage, 0, true) > 0);
    assert_eq!(objects(&mut stage, 1, false), 0);
    assert_eq!(objects(&mut stage, 5, true), 0, "opened again soon");
    assert_eq!(objects(&mut stage, 6, false), 0);
    assert_eq!(objects(&mut stage, 20, false), 0);
    assert!(objects(&mut stage, 21, true) > 0, "opened again much later");
}

/// Each window lies over the wallpaper that gets smaller, so its blur is made again in every frame.
#[test]
fn windows_with_blur_have_a_price_in_the_overview() {
    let mut stage = Stage::new((640, 400), 1., 0xff00_0000);
    let progress = overview(&mut stage, (640, 400), 3, Some(material(true)));
    stage.draw();
    let mut frame = |step: i32| {
        stage.scene.progress_mut(progress).unwrap().jump(f64::from(step) / 20.);
        stage.draw().counters
    };
    let frames: Vec<_> = (1..20).map(&mut frame).collect();
    // The first one makes the small copy of the workspace's picture.
    assert_eq!(frames.iter().skip(1).map(|frame| frame.objects).sum::<u64>(), 0);
    budget!("picture", "overview-window-blurs", frames.iter().map(|frame| frame.blurs).max().unwrap() as f64);
    budget!("picture", "overview-window-blur-passes", frames.iter().map(|frame| frame.passes).max().unwrap() as f64);
}

/// The quads a frame has for a material, to be sure one without strength costs no pass.
#[test]
fn a_material_without_strength_is_a_colour() {
    let mut stage = Stage::new((100, 100), 1., 0xff00_0000);
    stage.insert(stage.root, Node { rect: at(10., 10., 80., 80.), blurred: 0.0.into(), ..popup(true) });
    assert!(matches!(stage.frame().quads[1].paint, Paint::Color(_)));
    assert_eq!(stage.draw().counters.passes, 1);
}

/// A window in a workspace, both cut to their round corners, with something in it that has a material and round corners
/// itself. Drawn small and see-through when `zoom` is not 1.
fn with_region(scale: f64, zoom: f64, material: Option<Material>, region: Option<&[Rect]>) -> Stage {
    let mut stage = Stage::new((240, 160), scale, 0xff00_0000);
    wallpaper(&mut stage, (240, 160), 2);
    let round = |rect, radius: f64| Node { radius: radius.into(), clip: true, ..Node::new(rect, Content::None) };
    let mut workspace = round(at(0., 0., 240., 160.), 40.);
    workspace.transform.scale = zoom.into();
    let workspace = stage.insert(stage.root, workspace);
    let window = stage.insert(workspace, round(at(20., 20., 200., 120.), 15.));
    let opacity = if zoom == 1. { 1. } else { 0.8 };
    let region = region.map(Into::into);
    let part = Node { material, region, opacity: opacity.into(), ..round(at(0., 0., 200., 120.), 30.) };
    stage.insert(window, part);
    stage
}

/// Inside of a region it is as if all had the material, and beside it as if nothing had. A pixel that is drawn twice is
/// neither.
#[test]
fn a_material_is_in_its_region_only() {
    // Neighbours that meet between two pixels, and one that lies over another.
    let corner = [Rect::new(0., 0., 33., 120.), Rect::new(33., 77., 167., 43.), Rect::new(20., 90., 50., 10.)];
    let within = [Rect::new(3., 5., 33., 111.), Rect::new(36., 77., 101., 33.)];
    let blurred = material(true);
    let plain = Material { blur: None, color: color(0xff35_84e4), border: None };
    for (scale, zoom) in [(1., 1.), (1.25, 1.), (1.25, 0.37)] {
        // The box around the first is all of it, so its blur is the same one. Without blur the box is not seen at all.
        for (material, region) in [(blurred, &corner[..]), (plain, &corner), (plain, &within)] {
            let without_border = Material { border: None, ..material };
            let image = |material, region| with_region(scale, zoom, material, region).image();
            let [some, all, none] =
                [image(Some(without_border), Some(region)), image(Some(without_border), None), image(None, None)];
            let stage = with_region(scale, zoom, Some(without_border), Some(region));
            let quads = stage.frame().quads;
            let drawn = quads.iter().find_map(|quad| quad.region.clone()).unwrap();
            if zoom == 1. {
                let place = |at: f64| (at + 20.) * scale;
                let right: Vec<_> = region.iter().map(|part| place(part.x + part.width)).collect();
                assert_eq!(drawn.iter().map(|part| part.x + part.width).collect::<Vec<_>>(), right);
            }
            let within = |at: u32, from: f64, length: f64| {
                let (from, to) = ((from + 1e-3).floor(), (from + length - 1e-3).ceil());
                (from..to).contains(&f64::from(at))
            };
            let is_in = |x, y| drawn.iter().any(|part| within(x, part.x, part.width) && within(y, part.y, part.height));
            for (x, y) in (0..some.height).flat_map(|y| (0..some.width).map(move |x| (x, y))) {
                let should = if is_in(x, y) { &all } else { &none };
                assert_eq!(some.at(x, y), should.at(x, y), "at {x},{y}, scale {scale}, zoom {zoom}, {material:?}");
            }
        }
    }
}

#[test]
fn a_region_of_many_parts_is_blurred_once_and_one_of_none_not_at_all() {
    let rows: Vec<_> = (0..60).map(|i| Rect::new(f64::from(i % 5), 2. * f64::from(i), 190., 1.)).collect();
    let blurs = |region: Option<&[Rect]>| with_region(1., 1., Some(material(true)), region).draw().counters.blurs;
    assert_eq!([blurs(None), blurs(Some(&rows)), blurs(Some(&[]))], [1, 1, 0]);
}
