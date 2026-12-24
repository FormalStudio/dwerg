//! Draws the drag and drop film. `./render` builds and runs it.
//!
//! `dnd-film <1|2> <dark|light> <directory> <frames per second> <first>..<end>` writes the frames,
//! `dnd-film <1|2> <dark|light> <directory> at <seconds>,<seconds>,..` writes single ones.

mod motion;
mod overlay;
mod photo;
mod stage;

use gpui::*;
use image::{Frame, Rgba, RgbaImage};
use overlay::Texture;
use stage::{Art, Count, DARK, LIGHT, Stage};
use std::{collections::HashMap, fs, path::Path, sync::Arc};

const ICONS: &str = "/usr/share/icons/Adwaita";
const SYMBOLIC: [(&str, &str); 20] = [
    ("home", "places/user-home"),
    ("recent", "actions/document-open-recent"),
    ("starred", "status/starred"),
    ("documents", "places/folder-documents"),
    ("downloads", "places/folder-download"),
    ("music", "places/folder-music"),
    ("pictures", "places/folder-pictures"),
    ("videos", "places/folder-videos"),
    ("trash", "places/user-trash"),
    ("back", "actions/go-previous"),
    ("forward", "actions/go-next"),
    ("search", "actions/system-search"),
    ("grid", "actions/view-grid"),
    ("menu", "actions/open-menu"),
    ("more", "actions/view-more"),
    ("close", "ui/window-close"),
    ("add", "actions/list-add"),
    ("network", "status/network-wireless-signal-excellent"),
    ("volume", "status/audio-volume-high"),
    ("battery", "status/battery-level-80"),
];

/// GPUI takes straight colour in BGRA order.
fn for_gpui(image: &RgbaImage) -> Arc<RenderImage> {
    let image = RgbaImage::from_fn(image.width(), image.height(), |x, y| {
        let [r, g, b, a] = image.get_pixel(x, y).0;
        let full = |c: u8| (c as u32 * 255 / a.max(1) as u32).min(255) as u8;
        Rgba([full(b), full(g), full(r), a])
    });
    Arc::new(RenderImage::new(vec![Frame::new(image)]))
}

fn art(cx: &App, scale: u32, look: &'static stage::Look) -> Art {
    let svg = cx.svg_renderer();
    let line = if look.dark { [1., 1., 1., 0.2] } else { [0., 0., 0., 0.16] };
    let mut icons = HashMap::new();
    for (name, file) in SYMBOLIC {
        let source = fs::read_to_string(format!("{ICONS}/symbolic/{file}-symbolic.svg")).expect(file);
        for second in [false, true] {
            let bar = matches!(name, "network" | "volume" | "battery");
            let colour = match (look.dark || bar, second) {
                (true, false) => "#ffffff",
                (true, true) => "#77777a",
                (false, false) => "#2e2e32",
                (false, true) => "#a9a9ac",
            };
            let source = ["#2e3436", "#2e3434", "#222222", "#241f31"].iter().fold(source.clone(), |s, c| s.replace(c, colour));
            icons.insert((name, second), svg.render_single_frame(source.as_bytes(), scale as f32).unwrap());
        }
    }
    let folder = fs::read_to_string(format!("{ICONS}/scalable/places/folder.svg")).unwrap();
    // The icon is three shapes: the back, the edge of the front leaf and the leaf.
    let paths: Vec<usize> = folder.match_indices("<path").map(|(i, _)| i).collect();
    let back = format!("{}</svg>", &folder[..paths[1]]);
    let front = format!("{}{}", &folder[..paths[0]], &folder[paths[1]..]);
    let folder = [back, front].map(|s| svg.render_single_frame(s.as_bytes(), scale as f32 * 0.75).unwrap());
    let scene = motion::at(motion::LENGTH);
    let start = motion::Scene::new();
    let photos = start
        .pictures
        .iter()
        .chain(&scene.harbour)
        .filter_map(|t| match t.kind {
            motion::Kind::Photo { portrait } => Some((t.name, for_gpui(&photo::render(t.name, portrait, scale, line)))),
            _ => None,
        })
        .collect();
    Art { look, k: scale as f32 / 2., photos, folder, icons }
}

fn count(cx: &mut HeadlessAppContext, scale: u32) -> Texture {
    let side = 23. * scale as f32;
    let window = cx.open_window(size(px(side), px(side)), |_, cx| cx.new(|_| Count(scale as f32))).unwrap();
    cx.run_until_parked();
    let mut image = cx.capture_screenshot(window.into()).unwrap();
    let r = image.width() as f32 / 2.;
    for (x, y, p) in image.enumerate_pixels_mut() {
        let d = (x as f32 + 0.5 - r).hypot(y as f32 + 0.5 - r);
        let a = (r - 0.5 - d).clamp(0., 1.);
        p.0 = [p.0[0], p.0[1], p.0[2], 255].map(|c| (c as f32 * a) as u8);
    }
    Texture { image, density: 2. * scale as f32 }
}

/// The picture of an Xcursor file at a nominal size: its side, its tip and its premultiplied pixels.
struct Cursor {
    side: usize,
    tip: (i32, i32),
    bgra: Vec<u8>,
}

fn cursor(name: &str, nominal: u32) -> Cursor {
    let file = fs::read(format!("{ICONS}/cursors/{name}")).expect(name);
    let word = |at: usize| u32::from_le_bytes(file[at..at + 4].try_into().unwrap());
    let entry = (0..word(12) as usize).map(|i| 16 + i * 12);
    let at = entry
        .filter(|e| word(*e) == 0xfffd0002 && word(e + 4) == nominal)
        .map(|e| word(e + 8) as usize)
        .next()
        .unwrap();
    let (w, h) = (word(at + 16) as usize, word(at + 20) as usize);
    let start = at + word(at) as usize;
    Cursor {
        side: w,
        tip: (word(at + 24) as i32, word(at + 28) as i32),
        bgra: file[start..start + w * h * 4].to_vec(),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [scale, look, out, rate, which] = &args[..] else { panic!("see the top of main.rs") };
    let scale: u32 = scale.parse().unwrap();
    let look = if look == "dark" { &DARK } else { &LIGHT };
    let times: Vec<(String, f32)> = if rate == "at" {
        which.split(',').map(|t| (format!("at-{t}"), t.parse().unwrap())).collect()
    } else {
        let rate: f32 = rate.parse().unwrap();
        let (first, end) = which.split_once("..").unwrap();
        let end = end.parse::<u32>().unwrap().min((motion::LENGTH * rate) as u32);
        (first.parse::<u32>().unwrap()..end).map(|i| (format!("{i:04}"), i as f32 / rate)).collect()
    };

    let text = gpui_platform::current_platform(true).text_system();
    let mut cx = HeadlessAppContext::with_platform(text, Arc::new(()), gpui_platform::current_headless_renderer);
    let art = Arc::new(cx.update(|cx| art(cx, scale, look)));
    let badge = count(&mut cx, scale);
    let line = if look.dark { [1., 1., 1., 0.2] } else { [0., 0., 0., 0.16] };
    let files = motion::FILES.map(|name| Texture {
        image: photo::render(name, name == "Quay 1", scale * 2, line),
        density: scale as f32 * 2.,
    });
    let (arrow, no) = (cursor("default", 24 * scale), cursor("no-drop", 24 * scale));

    let k = art.k;
    let window = cx
        .open_window(size(px(1200. * k), px(760. * k)), |_, cx| cx.new(|_| Stage { art, scene: motion::at(0.) }))
        .unwrap();
    fs::create_dir_all(out).unwrap();
    for (name, t) in times {
        let scene = motion::at(t);
        let shown = scene.clone();
        cx.update(|cx| {
            window
                .update(cx, |stage, _, cx| {
                    stage.scene = shown;
                    cx.notify();
                })
                .unwrap()
        });
        cx.run_until_parked();
        let mut frame = cx.capture_screenshot(window.into()).unwrap();
        let s = scale as f32;
        overlay::draw(&mut frame, &scene, s, look.dark, &files, &badge);
        let refused = scene.phase == motion::Phase::Carried && scene.over == motion::Over::Refuses;
        let shape = if refused { &no } else { &arrow };
        let at = |v: f32, tip: i32| (v * s).round() as i32 - tip;
        let corner = (at(scene.pointer.0, shape.tip.0), at(scene.pointer.1, shape.tip.1));
        overlay::pointer(&mut frame, &shape.bgra, shape.side, corner);
        let file = fs::File::create(Path::new(out).join(format!("{name}.png"))).unwrap();
        let png = image::codecs::png::PngEncoder::new_with_quality(
            std::io::BufWriter::new(file),
            image::codecs::png::CompressionType::Fast,
            image::codecs::png::FilterType::Sub,
        );
        frame.write_with_encoder(png).unwrap();
    }
}
