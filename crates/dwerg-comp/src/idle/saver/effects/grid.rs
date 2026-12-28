//! Lay out the terminal in device pixels. Upload only the rectangle containing ink.
use super::{Banner, Pixels, SYMBOLS, parse};
use cosmic_text::{Attrs, Buffer, Color, Family, FontSystem, Metrics, Shaping, SwashCache};
use dwerg_scene::Rect;
use std::collections::HashMap;

#[derive(Clone, Copy)]
pub(in crate::idle::saver) struct Grid {
    screen: (u32, u32),
    pub(super) size: (u32, u32),
    cell: (u32, u32),
}

pub(in crate::idle::saver) struct Frame {
    pub pixels: Pixels,
    pub region: Rect,
}

impl Grid {
    pub fn new(banner: &Banner, screen: (u32, u32), scale: f64) -> Self {
        let factor = (4096. / f64::from(screen.0.max(screen.1))).min(1.);
        let fit = |n| (f64::from(n) * factor).round().max(1.) as u32;
        let screen = (fit(screen.0), fit(screen.1));
        let (w, h) = screen;
        let need = (banner.size.0 / 6 + 8, banner.size.1 / 9 + 4);
        // Fit a 24-pixel mono face, shrinking for long text. Bound both the
        // engine's cell count and the texture size even on virtual outputs.
        let width = (14. * scale * factor).round() as u32;
        let width = width.min(w / need.0).min(h / need.1 / 2).max(1);
        let size = ((w / width).clamp(need.0.max(64), 240), (h / (2 * width)).clamp(need.1.max(20), 160));
        let cell = ((w / size.0).max(1), (h / size.1).max(1));
        Self { screen, size, cell }
    }

    pub fn still(self, banner: &Banner) -> Frame {
        let x = (self.size.0 - banner.size.0 / 6) / 2;
        let y = (self.size.1 - banner.size.1 / 9) / 2;
        let cells = banner
            .cells
            .iter()
            .map(|c| (x + c.x as u32 / 6, y + c.y as u32 / 9, char::from(SYMBOLS[c.glyph]), c.color))
            .collect();
        Ink::new(self).draw(cells)
    }
}

type Cell = (u32, u32, char, [u8; 3]);

pub(super) struct Ink {
    grid: Grid,
    fonts: FontSystem,
    cache: SwashCache,
    masks: HashMap<char, Vec<(u32, u32, u8)>>,
}

impl Ink {
    pub fn new(grid: Grid) -> Self {
        Self { grid, fonts: FontSystem::new(), cache: SwashCache::new(), masks: HashMap::new() }
    }

    pub fn paint(&mut self, frame: &str) -> Frame {
        let mut cells = Vec::new();
        parse(frame, self.grid.size, |x, y, c, rgb| cells.push((x, y, c, rgb)));
        self.draw(cells)
    }

    fn draw(&mut self, cells: Vec<Cell>) -> Frame {
        let Grid { screen: (w, h), size: (cols, rows), cell: (cw, ch) } = self.grid;
        let (mut left, mut top, mut right, mut bottom) = (cols, rows, 0, 0);
        for &(x, y, ..) in &cells {
            left = left.min(x);
            top = top.min(y);
            right = right.max(x + 1);
            bottom = bottom.max(y + 1);
        }
        if cells.is_empty() {
            (left, top, right, bottom) = (0, 0, 1, 1);
        }
        let size = ((right - left) * cw, (bottom - top) * ch);
        let mut pixels = Pixels { size, data: vec![0; (size.0 * size.1 * 4) as usize] };
        for (x, y, c, color) in cells {
            let mask = self.masks.entry(c).or_insert_with(|| {
                let font = (cw as f32 / 0.61).min(ch as f32 * 0.85);
                let mut buffer = Buffer::new(&mut self.fonts, Metrics::new(font, ch as f32));
                buffer.set_text(&c.to_string(), &Attrs::new().family(Family::Monospace), Shaping::Advanced, None);
                buffer.shape_until_scroll(&mut self.fonts, false);
                let mut mask = Vec::new();
                buffer.draw(&mut self.fonts, &mut self.cache, Color::rgb(255, 255, 255), |x, y, _, _, ink| {
                    if (0..cw as i32).contains(&x) && (0..ch as i32).contains(&y) && ink.a() > 0 {
                        mask.push((x as u32, y as u32, ink.a()));
                    }
                });
                mask
            });
            for &(dx, dy, a) in mask.iter() {
                let at = ((((y - top) * ch + dy) * size.0 + (x - left) * cw + dx) * 4) as usize;
                let [r, g, b] = color.map(|v| ((u16::from(v) * u16::from(a) + 127) / 255) as u8);
                pixels.data[at..at + 4].copy_from_slice(&[r, g, b, a]);
            }
        }
        let x = (i64::from(w) - i64::from(cols * cw)) / 2 + i64::from(left * cw);
        let y = (i64::from(h) - i64::from(rows * ch)) / 2 + i64::from(top * ch);
        let region =
            Rect::new(x as f64 / w as f64, y as f64 / h as f64, size.0 as f64 / w as f64, size.1 as f64 / h as f64);
        Frame { pixels, region }
    }
}

#[test]
fn the_terminal_spans_each_output_but_uploads_only_occupied_cells() {
    let banner = super::super::art::banner("Dwerg", 0);
    for (screen, scale) in [((3024, 1964), 2.), ((2560, 1440), 1.), ((2560, 2880), 1.25)] {
        let grid = Grid::new(&banner, screen, scale);
        let (cols, rows) = grid.size;
        let (cw, ch) = grid.cell;
        let mut ink = Ink::new(grid);
        let first = ink.paint("@");
        let last = ink.paint(&format!("{}{}@", "\n".repeat(rows as usize - 1), " ".repeat(cols as usize - 1)));
        assert_eq!(first.pixels.size, (cw, ch));
        assert_eq!(first.pixels.data, last.pixels.data);
        assert!(first.pixels.data.contains(&255));
        assert!(first.region.x < 0.02 && first.region.y < 0.02);
        assert!(last.region.x + last.region.width > 0.98 && last.region.y + last.region.height > 0.98);
        let still = grid.still(&banner);
        let r = still.region;
        assert!((r.x + r.width / 2. - 0.5).abs() < 0.02);
        assert!((r.y + r.height / 2. - 0.5).abs() < 0.02);
        assert_eq!((r.width * f64::from(screen.0)).round() as u32, still.pixels.size.0);
        assert_eq!((r.height * f64::from(screen.1)).round() as u32, still.pixels.size.1);
    }
}
