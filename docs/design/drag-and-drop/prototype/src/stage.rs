//! What the apps and the shell draw: bar, wallpaper, the Trove window and a window that takes nothing.

use crate::motion::{CLOCKS, HEADER, Kind, SIDEBAR, Scene, TILE, Tile, WINDOW};
use crate::photo;
use gpui::*;
use std::collections::HashMap;
use std::sync::Arc;

pub struct Look {
    pub dark: bool,
    wall: [u32; 2],
    ring: u32,
    window: u32,
    view: u32,
    sidebar: u32,
    card: u32,
    text: u32,
    second: u32,
    chosen: u32,
}

const ACCENT: u32 = 0x3584e4ff;

pub const DARK: Look = Look {
    dark: true,
    wall: [0x1d3a5fff, 0x2a5a8aff],
    ring: 0xffffff0a,
    window: 0x222226ff,
    view: 0x1d1d20ff,
    sidebar: 0x2e2e32ff,
    card: 0x36363aff,
    text: 0xffffffff,
    second: 0xb8b8baff,
    chosen: 0xffffff12,
};

pub const LIGHT: Look = Look {
    dark: false,
    wall: [0x8fb8e0ff, 0xb9d5eeff],
    ring: 0xffffff2e,
    window: 0xfafafbff,
    view: 0xffffffff,
    sidebar: 0xebebedff,
    card: 0xffffffff,
    text: 0x222226ff,
    second: 0x626265ff,
    chosen: 0x00000012,
};

/// Everything rasterised once: file pictures, the folder in its two halves and the icons.
pub struct Art {
    pub look: &'static Look,
    /// Logical pixels of the film to those of the GPUI window, whose scale is fixed at 2.
    pub k: f32,
    pub photos: HashMap<&'static str, Arc<RenderImage>>,
    pub folder: [Arc<RenderImage>; 2],
    pub icons: HashMap<(&'static str, bool), Arc<RenderImage>>,
}

pub struct Stage {
    pub art: Arc<Art>,
    pub scene: Scene,
}

impl Render for Stage {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let (art, scene) = (self.art.clone(), self.scene.clone());
        canvas(|_, _, _| (), move |_, _, window, cx| Pen { art: &art, window, cx }.stage(&scene)).size_full()
    }
}

struct Pen<'a> {
    art: &'a Art,
    window: &'a mut Window,
    cx: &'a mut App,
}

impl Pen<'_> {
    fn r(&self, x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        let k = self.art.k;
        Bounds::new(point(px(x * k), px(y * k)), size(px(w * k), px(h * k)))
    }

    fn rect(&mut self, b: [f32; 4], radius: f32, colour: u32) {
        self.bordered(b, radius, colour, 0., 0);
    }

    fn bordered(&mut self, b: [f32; 4], radius: f32, colour: u32, width: f32, line: u32) {
        let k = self.art.k;
        let b = self.r(b[0], b[1], b[2], b[3]);
        self.window.paint_quad(quad(b, px(radius * k), rgba(colour), px(width * k), rgba(line), BorderStyle::default()));
    }

    fn icon(&mut self, name: &'static str, x: f32, y: f32, second: bool) {
        let image = self.art.icons[&(name, second)].clone();
        let b = self.r(x, y, 16., 16.);
        self.window.paint_image(b, b, Corners::default(), image, 0, false).unwrap();
    }

    /// `y` is the middle of the line.
    fn text(&mut self, text: &str, x: f32, y: f32, size: f32, weight: FontWeight, colour: u32, align: f32) -> f32 {
        let k = self.art.k;
        let run = TextRun {
            len: text.len(),
            font: Font { weight, ..font("Adwaita Sans") },
            color: rgba(colour).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let line = self.window.text_system().shape_line(text.to_string().into(), px(size * k), &[run], None);
        let w = f32::from(line.width()) / k;
        let high = size * 1.4;
        let at = point(px((x - w * align) * k), px((y - high / 2.) * k));
        line.paint(at, px(high * k), TextAlign::Left, None, self.window, self.cx).unwrap();
        w
    }

    fn window_frame(&mut self, b: [f32; 4], colour: u32) {
        let k = self.art.k;
        let at = self.r(b[0], b[1], b[2], b[3]);
        let shadow = |y: f32, blur: f32, a: f32| BoxShadow {
            color: hsla(0., 0., 0., a),
            offset: point(px(0.), px(y * k)),
            blur_radius: px(blur * k),
            spread_radius: px(0.),
            inset: false,
        };
        let shadows = [shadow(2., 6., 0.16), shadow(10., 34., 0.26), shadow(0., 1., 0.3)];
        self.window.paint_drop_shadows(at, Corners::all(px(15. * k)), &shadows);
        self.rect(b, 15., colour);
    }

    fn stage(&mut self, scene: &Scene) {
        let look = self.art.look;
        let all = self.r(0., 0., 1200., 760.);
        let stop = |i: usize| linear_color_stop(rgba(look.wall[i]), i as f32);
        self.window.paint_quad(fill(all, linear_gradient(150., stop(0), stop(1))));
        for (x, y, r) in [(1010., 640., 330.), (1010., 640., 205.)] {
            self.rect([x - r, y - r, r * 2., r * 2.], r, look.ring);
        }
        self.bar();
        self.clocks();
        self.trove(scene);
    }

    fn bar(&mut self) {
        self.rect([0., 0., 1200., 32.], 0., 0x000000ff);
        self.rect([16., 12., 30., 8.], 4., 0xffffffff);
        self.rect([54., 12., 8., 8.], 4., 0xffffff80);
        self.rect([70., 12., 8., 8.], 4., 0xffffff80);
        self.text("Thu 24 Dec  14:02", 600., 16., 14., FontWeight::BOLD, 0xffffffff, 0.5);
        for (i, name) in ["network", "volume", "battery"].into_iter().enumerate() {
            self.icon(name, 1112. + i as f32 * 25., 8., false);
        }
    }

    fn clocks(&mut self) {
        let look = self.art.look;
        let [x, y, w, h] = CLOCKS;
        self.window_frame([x, y, w, h], look.window);
        self.icon("add", x + 17., y + 16., false);
        self.text("Clocks", x + w / 2., y + 24., 14., FontWeight::BOLD, look.text, 0.5);
        self.close(x + w - 23., y + 24.);
        let rows = [("Lisbon", "Same time", "14:02"), ("Cairo", "2 hours later", "16:02"), ("Nairobi", "3 hours later", "17:02"), ("Osaka", "9 hours later", "23:02")];
        for (i, (city, note, time)) in rows.into_iter().enumerate() {
            let at = y + 62. + i as f32 * 78.;
            self.bordered([x + 16., at, w - 32., 66.], 12., look.card, if look.dark { 0. } else { 1. }, 0x00000012);
            self.text(city, x + 32., at + 24., 14.667, FontWeight::NORMAL, look.text, 0.);
            self.text(note, x + 32., at + 44., 12., FontWeight::NORMAL, look.second, 0.);
            self.text(time, x + w - 32., at + 33., 24., FontWeight::LIGHT, look.text, 1.);
        }
    }

    fn close(&mut self, x: f32, y: f32) {
        let look = self.art.look;
        self.rect([x - 12., y - 12., 24., 24.], 12., look.chosen);
        self.icon("close", x - 8., y - 8., false);
    }

    fn trove(&mut self, scene: &Scene) {
        let look = self.art.look;
        let k = self.art.k;
        let [x, y, w, h] = WINDOW;
        self.window_frame([x, y, w, h], look.view);
        let side = self.r(x, y, SIDEBAR, h);
        let corners = Corners { top_left: px(15. * k), bottom_left: px(15. * k), top_right: px(0.), bottom_right: px(0.) };
        self.window.paint_quad(quad(side, corners, rgba(look.sidebar), px(0.), rgba(0), BorderStyle::default()));

        self.icon("search", x + 17., y + 16., false);
        self.text("Trove", x + SIDEBAR / 2., y + 24., 14., FontWeight::BOLD, look.text, 0.5);
        self.icon("menu", x + SIDEBAR - 33., y + 16., false);
        let places = [("home", "Home"), ("recent", "Recent"), ("starred", "Starred"), ("documents", "Documents"), ("downloads", "Downloads"), ("music", "Music"), ("pictures", "Pictures"), ("videos", "Videos"), ("trash", "Trash")];
        for (i, (icon, name)) in places.into_iter().enumerate() {
            let at = y + HEADER + 6. + i as f32 * 37.;
            if name == "Pictures" {
                self.rect([x + 8., at, SIDEBAR - 16., 35.], 9., look.chosen);
            }
            self.icon(icon, x + 20., at + 9.5, false);
            self.text(name, x + 47., at + 17.5, 14.667, FontWeight::NORMAL, look.text, 0.);
        }

        let o = scene.opened.x.clamp(0., 1.);
        let left = x + SIDEBAR;
        self.icon("back", left + 15., y + 16., o < 0.5);
        self.icon("forward", left + 47., y + 16., true);
        self.rect([left + 78., y + 7., w - SIDEBAR - 78. - 116., 34.], 9., look.chosen);
        self.icon("pictures", left + 90., y + 16., false);
        let to = self.text("Pictures", left + 114., y + 24., 14.667, if o < 0.5 { FontWeight::BOLD } else { FontWeight::NORMAL }, look.text, 0.);
        if o > 0.01 {
            self.window.with_element_opacity(Some(o), |window| {
                let mut pen = Pen { art: self.art, window, cx: self.cx };
                pen.text("/", left + 114. + to + 9., y + 24., 14.667, FontWeight::NORMAL, look.second, 0.);
                pen.text("Harbour", left + 114. + to + 23., y + 24., 14.667, FontWeight::BOLD, look.text, 0.);
            });
        }
        self.icon("grid", x + w - 100., y + 16., false);
        self.icon("more", x + w - 66., y + 16., false);
        self.close(x + w - 23., y + 24.);

        let content = self.r(left, y + HEADER, w - SIDEBAR, h - HEADER);
        let from = scene.pictures[0].centre();
        let from = point(px(from.0 * k), px(from.1 * k));
        let mask = Some(ContentMask { bounds: content, ..Default::default() });
        self.window.with_content_mask(mask, |window| {
            for (tiles, scale, opacity) in [
                (&scene.pictures, 1. + 0.35 * o, (1. - o * 1.7).max(0.)),
                (&scene.harbour, 0.45 + 0.55 * o, ((o - 0.06) / 0.5).clamp(0., 1.)),
            ] {
                if opacity <= 0. {
                    continue;
                }
                window.with_element_opacity(Some(opacity), |window| {
                    window.with_element_scale(scale, from, |window| {
                        let mut pen = Pen { art: self.art, window, cx: self.cx };
                        for tile in tiles {
                            pen.tile(tile, scene);
                        }
                    })
                });
            }
        });
        let ring = scene.view_ring.x;
        if ring > 0.01 {
            let a = |full: f32| ACCENT & 0xffffff00 | (full * ring) as u32;
            let r = 15.;
            self.bordered([left + 3., y + HEADER + 1., w - SIDEBAR - 6., h - HEADER - 4.], r - 3., a(16.), 2., a(255.));
        }
    }

    fn tile(&mut self, tile: &Tile, scene: &Scene) {
        let look = self.art.look;
        let (x, y) = (tile.x.x, tile.y.x);
        let folder = tile.name == "Harbour";
        let ring = if folder { scene.folder_ring.x } else { 0. };
        let chosen = tile.selected.x;
        let at = [x + 5., y + 3., TILE[0] - 10., TILE[1] - 10.];
        if chosen > 0.01 {
            self.rect(at, 12., ACCENT & 0xffffff00 | (chosen * if look.dark { 74. } else { 52. }) as u32);
        }
        if ring > 0.01 {
            let a = |full: f32| ACCENT & 0xffffff00 | (full * ring) as u32;
            self.bordered(at, 12., a(44.), 2., a(255.));
        }
        let (cx, cy) = tile.centre();
        match tile.kind {
            Kind::Folder => {
                let [back, front] = &self.art.folder;
                let (back, front) = (back.clone(), front.clone());
                let b = self.r(cx - 48., cy - 48., 96., 96.);
                self.window.paint_image(b, b, Corners::default(), back, 0, false).unwrap();
                // The front leaf leans out towards you: it gets lower and a little wider at the top.
                let open = if folder { scene.folder_flap.x } else { 0. };
                let foot = cy + 39.;
                let high = 1. - 0.3 * open;
                let wide = 1. + 0.08 * open;
                let b = self.r(cx - 48. * wide, foot - 87. * high, 96. * wide, 96. * high);
                self.window.paint_image(b, b, Corners::default(), front, 0, false).unwrap();
            }
            Kind::Photo { portrait } => {
                let (w, h) = photo::size(portrait);
                let (w, h) = (w + 2. * photo::PAD, h + 2. * photo::PAD);
                let image = self.art.photos[tile.name].clone();
                let b = self.r(cx - w / 2., cy - h / 2., w, h);
                self.window.with_element_opacity(Some(tile.picture.x.clamp(0., 1.)), |window| {
                    window.paint_image(b, b, Corners::default(), image, 0, false).unwrap();
                });
            }
        }
        let name = match tile.kind {
            Kind::Folder => tile.name.to_string(),
            _ => format!("{}.jpg", tile.name),
        };
        self.window.with_element_opacity(Some(tile.label.x.clamp(0., 1.)), |window| {
            Pen { art: self.art, window, cx: self.cx }.text(&name, cx, y + 128., 13.333, FontWeight::NORMAL, look.text, 0.5);
        });
    }
}

/// The count, drawn by the same text engine as everything else.
pub struct Count(pub f32);

impl Render for Count {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let k = self.0;
        div()
            .size_full()
            .bg(rgba(ACCENT))
            .flex()
            .items_center()
            .justify_center()
            .font_family("Adwaita Sans")
            .font_weight(FontWeight::BOLD)
            .text_size(px(13. * k))
            .line_height(px(23. * k))
            .text_color(rgb(0xffffff))
            .child("3")
    }
}
