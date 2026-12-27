//! Positions in the page, in logical pixels relative to the grid surface.

use dwerg_ui::gpui::{Bounds, Pixels, Size, point, px, size};

pub(super) const DOTS: Pixels = px(32.);

#[derive(Clone, Copy, Debug)]
pub(super) struct Page {
    pub columns: usize,
    pub rows: usize,
    pub area: Bounds<Pixels>,
    pub icon: Pixels,
    pitch: Pixels,
    tile: Pixels,
    cell_height: Pixels,
    first: Pixels,
}

impl Page {
    pub fn new(room: Size<Pixels>, screen: Pixels, bar: Pixels, line: Pixels) -> Self {
        // The surface begins 100 below the bar. Leave the strip of workspaces above the grid usable.
        let spacing = (screen * 0.02).floor();
        let top = ((screen - bar) * 0.15).floor() + spacing * 2. - px(45.);
        let top = top.clamp(px(0.), (room.height - px(80.)).max(px(0.)));
        let dash = (screen * 0.16).floor().min(px(112.));
        let high = (screen - bar - px(100.) - top - dash - spacing).min(room.height - top).max(px(1.));
        let area = Bounds::new(point(px(0.), top), size(room.width, high));
        let aspect = room.width / screen.max(px(1.));
        let (cols, rows) = if aspect >= 1.65 {
            (8, 3)
        } else if aspect >= 1. {
            (6, 4)
        } else if aspect >= 0.6 {
            (4, 6)
        } else {
            (3, 8)
        };
        let width = (room.width - px(96.)).max(px(1.));
        let height = (high - px(48.)).max(px(1.));
        let least = (line * 4.).max(px(72.));
        let columns = cols.min(((width + px(12.)) / (least + px(12.))) as usize).max(1);
        let rows = rows.min(((height + px(12.)) / (least + px(12.))) as usize).max(1);
        let available = ((width + px(12.)) / columns as f32).min((height + px(12.)) / rows as f32).floor();
        let space = (available - px(12.)).max(px(1.));
        // A second line can use the space between tiles, never the next row.
        let label = px(30.) + line;
        let icon = [96., 64., 48., 32., 24., 16.]
            .into_iter()
            .map(px)
            .find(|side| *side + label <= space && *side + label + line <= available)
            .unwrap_or(px(16.));
        let tile = (icon + label).max(least).min(space);
        let cell_height = tile.max(icon + label + line).min(available);
        let pitch = (tile + px(36.)).max(cell_height).min(available);
        // Keep the usual centre unless the last label would reach the page buttons.
        let span = pitch * (rows - 1) as f32;
        let centred = (high - span - tile) / 2.;
        let first = centred.min(high - DOTS - span - cell_height).max(px(0.));
        Self { columns, rows, area, icon, pitch, tile, cell_height, first }
    }

    pub fn count(self) -> usize {
        self.columns * self.rows
    }

    pub fn at(self, i: usize, page: f32, rtl: bool) -> Bounds<Pixels> {
        let within = i % self.count();
        let direction = if rtl { -1. } else { 1. };
        let col = (within % self.columns) as f32 - (self.columns - 1) as f32 / 2.;
        let row = (within / self.columns) as f32;
        let slide = self.area.size.width * ((i / self.count()) as f32 - page);
        let x = self.area.size.width / 2. + (slide + self.pitch * col) * direction - self.tile / 2.;
        let y = self.area.origin.y + self.first + self.pitch * row;
        Bounds::new(point(x.round(), y.round()), size(self.tile, self.cell_height))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gnomes_grid_and_its_mirror() {
        let page = Page::new(size(px(1920.), px(880.)), px(1080.), px(32.), px(19.));
        assert_eq!((page.columns, page.rows, page.icon), (8, 3, px(96.)));
        assert_eq!(page.area.origin.y + px(132.), px(286.));
        assert_eq!(page.area.size.height, px(661.));
        let first = page.at(0, 0., false);
        assert_eq!(first.origin, point(px(254.), px(231.)));
        assert_eq!(page.at(7, 0., true), first);
        assert_eq!(page.at(24, 1., false), first);
        assert_eq!(page.at(24, 0.5, false).origin.x, first.origin.x + px(960.));
    }

    #[test]
    fn two_lines_fit_above_the_next_row_and_the_dots() {
        for (width, height) in [(1512., 982.), (1920., 1080.), (960., 640.), (720., 1280.)] {
            for line in [px(19.), px(28.5), px(38.)] {
                let page = Page::new(size(px(width), px(height - 200.)), px(height), px(32.), line);
                let mut bottom = page.area.origin.y;
                for row in 0..page.rows {
                    let cell = page.at(row * page.columns, 0., false);
                    assert!(cell.origin.y >= bottom, "{page:?}");
                    assert!(cell.size.height >= page.icon + px(30.) + line * 2., "{page:?}");
                    bottom = cell.origin.y + cell.size.height;
                }
                assert!(bottom <= page.area.origin.y + page.area.size.height - DOTS, "{page:?}");
            }
        }
    }
}
