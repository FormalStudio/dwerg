use std::collections::BTreeMap;

use dwerg_render::{ContentId, Drawn, Frame, Offscreen, OutputId, Picture, Rect, Renderer, Time};
use dwerg_scene::{Color, Content, Node, NodeId, RectValue, Scene, Shadow};
use dwerg_test::Image;
use smithay::{
    backend::{allocator::Fourcc, renderer::ImportMem},
    utils::{Rectangle, Transform},
};

use crate::screen::Truth;

/// A scene with one output and a renderer for it.
pub struct Stage {
    pub renderer: Renderer,
    pub scene: Scene,
    pub output: OutputId,
    pub root: NodeId,
    pub target: Offscreen,
    pub now: Time,
    truth: Truth,
    last: u64,
    painted: BTreeMap<ContentId, Vec<u32>>,
}

pub fn color(argb: u32) -> Color {
    Color::from_argb(argb)
}

pub fn fill(argb: u32) -> Content {
    Content::Color(color(argb).into())
}

/// The frame libadwaita draws around a focused window, by `docs/research/gnome/windows.md`: the line outside the edge and
/// two shadows.
pub fn window_shadows() -> [Shadow; 3] {
    let shadow =
        |blur, spread, alpha| Shadow { offset: 0., blur, spread, color: Color { a: alpha, ..Color::default() } };
    [shadow(0., 1., 0.05), shadow(5., 2., 0.1), shadow(14., 5., 0.15)]
}

impl Stage {
    /// An output of this size in logical pixels.
    pub fn new(size: (i32, i32), scale: f64, background: u32) -> Self {
        // The software renderer's rounding depends on how wide the processor's vectors are.
        // SAFETY: nextest runs each test in a process of its own, and no other thread is running yet.
        unsafe { std::env::set_var("LP_NATIVE_VECTOR_WIDTH", "128") };
        let size = ((f64::from(size.0) * scale) as i32, (f64::from(size.1) * scale) as i32);
        let mut renderer = Renderer::software().unwrap();
        let mut scene = Scene::new();
        let output = OutputId::new(1).unwrap();
        let root = scene.set_output(output, size, scale, color(background));
        let target = renderer.offscreen(size).unwrap();
        let (truth, now) = (Truth::new(), Time::ZERO);
        Self { renderer, scene, output, root, target, now, truth, last: 0, painted: BTreeMap::new() }
    }

    pub fn frame(&self) -> Frame {
        self.scene.sample(self.output, self.now).unwrap()
    }

    /// Draws what is different into the target.
    pub fn draw(&mut self) -> Drawn {
        self.renderer.draw(&self.frame(), &mut self.target).unwrap()
    }

    /// What is in the target now.
    pub fn shown(&mut self) -> Image {
        self.renderer.read(&mut self.target).unwrap().into()
    }

    /// Draws and reads.
    pub fn image(&mut self) -> Image {
        self.draw();
        self.shown()
    }

    /// The same frame drawn by a renderer that has seen no other.
    pub fn afresh(&mut self) -> Image {
        let frame = self.frame();
        let (width, height) = (frame.size.0 as u32, frame.size.1 as u32);
        Image { width, height, pixels: self.truth(&frame, Transform::Normal) }
    }

    /// The bytes a framebuffer with this frame has to have.
    pub fn truth(&mut self, frame: &Frame, transform: Transform) -> Vec<u8> {
        self.truth.draw(frame, transform)
    }

    /// Gives a content its picture, in each of the renderers.
    pub fn show(&mut self, id: ContentId, picture: impl Fn(&mut Renderer) -> Picture, damage: Option<[i32; 4]>) {
        let truth = picture(&mut self.truth.renderer);
        self.truth.renderer.set_picture(id, truth);
        let picture = picture(&mut self.renderer);
        match damage {
            Some([x, y, w, h]) => {
                self.renderer.update_picture(id, picture, &[Rectangle::new((x, y).into(), (w, h).into())]);
            }
            None => self.renderer.set_picture(id, picture),
        }
    }

    pub fn insert(&mut self, parent: NodeId, node: Node) -> NodeId {
        self.scene.insert(parent, node).unwrap()
    }

    /// Makes a picture of `size` logical pixels with `scale` device pixels in each.
    pub fn picture(&mut self, size: (i32, i32), scale: i32, pixel: impl Fn(i32, i32) -> u32) -> ContentId {
        self.last += 1;
        let id = ContentId(self.last);
        self.repaint(id, size, scale, None, pixel);
        id
    }

    /// The pixels a picture has now.
    pub fn picture_of(&self, id: ContentId) -> Vec<u32> {
        self.painted[&id].clone()
    }

    /// Gives a picture other pixels, with the damage it says.
    pub fn repaint(
        &mut self,
        id: ContentId,
        size: (i32, i32),
        scale: i32,
        damage: Option<(i32, i32, i32, i32)>,
        pixel: impl Fn(i32, i32) -> u32,
    ) {
        let (w, h) = (size.0 * scale, size.1 * scale);
        let painted: Vec<u32> = (0..w * h).map(|i| pixel(i % w, i / w)).collect();
        let pixels: Vec<u8> = painted.iter().flat_map(|pixel| pixel.to_le_bytes()).collect();
        let solid = painted.iter().all(|pixel| pixel >> 24 == 255);
        self.painted.insert(id, painted);
        let show = |renderer: &mut Renderer| {
            let texture = renderer.gles().import_memory(&pixels, Fourcc::Argb8888, (w, h).into(), false).unwrap();
            let opaque = if solid {
                vec![Rectangle::from_size((f64::from(size.0), f64::from(size.1)).into())]
            } else {
                Vec::new()
            };
            Picture {
                texture,
                context: renderer.context(),
                size: size.into(),
                transform: Transform::Normal,
                opaque,
                buffer: None,
                memory: None,
                blank: false,
            }
        };
        self.show(id, show, damage.map(|(x, y, w, h)| [x, y, w, h]));
    }
}

/// A picture that shows all of a content of this size.
pub fn whole(id: ContentId, size: (i32, i32)) -> Content {
    Content::Picture { id, source: Rect::new(0., 0., f64::from(size.0), f64::from(size.1)).into() }
}

pub fn at(x: f64, y: f64, w: f64, h: f64) -> RectValue {
    Rect::new(x, y, w, h).into()
}

/// The content of a window, in device pixels: a header, lines of text one pixel high, and a frame of one pixel around it
/// that shows whether an edge is cut or stretched.
pub fn document(size: (i32, i32), dark: bool) -> impl Fn(i32, i32) -> u32 {
    let (page, header, ink, edge) = if dark {
        (0xff1e_1e1e, 0xff30_3030, 0xffc8_c8c8, 0xff62_a0ea)
    } else {
        (0xffff_ffff, 0xffeb_ebed, 0xff50_5050, 0xff1c_71d8)
    };
    move |x, y| {
        let (w, h) = size;
        if x == 0 || y == 0 || x == w - 1 || y == h - 1 {
            return edge;
        }
        if y < 24 {
            return header;
        }
        let word = (x * 7 + (y / 6) * 13) % 31 > 5;
        if y % 6 < 1 && x > 12 && x < w - 12 - (y * 5) % 40 && y < h - 8 && word { ink } else { page }
    }
}

/// Squares of 40 pixels in many colours. A blur of them has other last bits when it is made a little differently.
pub fn noise(x: i32, y: i32) -> u32 {
    let part = |by: i32| ((x / 40 * by) ^ (y / 40 * (by + 6))) as u32 & 0xff;
    0xff00_0000 | part(37) << 16 | part(53) << 8 | part(91)
}

/// Of a golden image in one of the two looks at one scale.
pub fn name(what: &str, dark: bool, scale: f64) -> String {
    format!("{what}-{}-{scale}", if dark { "dark" } else { "light" })
}
