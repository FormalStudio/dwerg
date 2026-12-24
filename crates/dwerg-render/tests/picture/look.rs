//! Blurs, groups and small copies: everything that takes a pass of its own.

use dwerg_scene::{Blur, Carried, Color, Content, Material, Motion, Node, NodeId, Paint, Point, Rect, Size, Value};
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
    let popup = stage.insert(stage.root, Node { snap: false, ..popup(true) });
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
/// everything follows one progress.
fn overview(stage: &mut Stage, size: (i32, i32), windows: i32) -> dwerg_scene::ProgressId {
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
        stage.insert(window, Node::new(at(0., 0., 300., 200.), whole(content, (300, 200))));
    }
    progress
}

#[test]
fn a_wallpaper_is_blurred_once_for_the_overview() {
    let size = (640, 400);
    let mut stage = Stage::new(size, 1., 0xff00_0000);
    let progress = overview(&mut stage, size, 6);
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
    budget!("picture", "wallpaper-blurs", (stage.renderer.counters() - start).blurs);
    budget!("picture", "shader-compilations", after.shaders);
    budget!("picture", "objects-in-a-motion", after.objects);
    budget!("picture", "overview-passes", most);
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

/// A window under the pointer, below an open popup with a blur.
#[test]
fn a_window_dragged_under_a_popup_stays_in_budget() {
    let size = (640, 400);
    let mut stage = Stage::new(size, 1., 0xff00_0000);
    wallpaper(&mut stage, size, 1);
    let content = stage.picture((300, 200), 1, document((300, 200), true));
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
    let (mut passes, mut shaded) = (0, 0.);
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
    budget!("picture", "drag-under-popup-passes", passes);
    budget!("picture", "drag-under-popup-shaded", shaded);
}

/// A picture of thin lines at every size: it gets no lighter, and nothing in it flickers from one size to the next.
#[test]
fn a_preview_keeps_its_light_at_every_size() {
    let mut stage = Stage::new((420, 320), 1., 0xff00_0000);
    let lines = stage.picture((400, 300), 1, |x, y| if x % 4 == 0 || y % 4 == 0 { !0 } else { 0xff00_0000 });
    let preview =
        stage.insert(stage.root, Node { snap: false, ..Node::new(Rect::default(), whole(lines, (400, 300))) });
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

/// Middle, scale, height, distance from the stack.
type Sheets = [((f64, f64), f64, f64, f64); 3];

fn stack(middle: (f64, f64), step: f64, scale: f64, height: f64) -> Sheets {
    std::array::from_fn(|i| ((middle.0 + step * i as f64, middle.1 + step * i as f64), scale, height, 0.))
}

fn carry(
    stage: &mut Stage,
    contents: [Content; 3],
    number: Content,
    sheets: Sheets,
    opacity: f64,
    count: f64,
    dark: bool,
) {
    let sheets_of = contents.into_iter().map(|content| (Size::new(64., 48.), 6., content)).collect();
    let count_of = Some((color(0xff35_84e4), number));
    let strength = if dark { 0.55 } else { 0.36 };
    let carried = Carried::new(&mut stage.scene, stage.root, sheets_of, count_of, strength).unwrap();
    for (i, ((x, y), scale, height, apart)) in sheets.into_iter().enumerate() {
        carried.place(&mut stage.scene, i, Point::new(x, y), scale, height, apart);
    }
    carried.show(&mut stage.scene, opacity, count);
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
            carry(&mut stage, photos(), number(), stack((60.3, 50.6), 7., 1.06, 1.), 1., 1., dark);
            carry(&mut stage, photos(), number(), stack((170.3, 50.6), 5.6, 0.6, 0.55), 1., 1., dark);
            carry(&mut stage, photos(), number(), stack((270.3, 50.6), 3.15, 0.86, 0.3), 0.72, 1., dark);
            let home =
                [((350.4, 40.2), 1.03, 0.5, 90.), ((395.7, 62.9), 1.04, 0.7, 40.), ((430.1, 80.3), 1.05, 0.9, 20.)];
            carry(&mut stage, photos(), number(), home, 1., 0.4, dark);
            golden!("picture", &name("carried", dark, f64::from(scale)), &stage.image());
        }
    }
}

#[test]
fn a_refused_stack_does_not_show_its_lower_sheets_through_the_upper_one() {
    let mut stage = Stage::new((120, 100), 1., 0xffff_ffff);
    let contents = [0xff00_00ff, 0xffff_0000, 0xffff_0000].map(fill);
    carry(&mut stage, contents, Content::None, stack((50., 45.), 3.15, 0.86, 0.3), 0.72, 0., true);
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
        stage.now = dwerg_scene::Time::ZERO + std::time::Duration::from_secs(seconds);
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

/// The quads a frame has for a material, to be sure one without strength costs no pass.
#[test]
fn a_material_without_strength_is_a_colour() {
    let mut stage = Stage::new((100, 100), 1., 0xff00_0000);
    stage.insert(stage.root, Node { rect: at(10., 10., 80., 80.), blurred: 0.0.into(), ..popup(true) });
    assert!(matches!(stage.frame().quads[1].paint, Paint::Color(_)));
    assert_eq!(stage.draw().counters.passes, 1);
}
