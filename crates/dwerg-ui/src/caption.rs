//! What a window's preview wears in the overview: its app's icon on the lower edge, its title under that, and a button in
//! the corner that closes it.
//!
//! One picture holds the captions of all windows, a cell each. Where each piece belongs is counted from the preview.

use nd_adwaita::{Glyph, button::STROKE, glyph};
use nd_gpui::gpui::{
    Bounds, Div, Hsla, ParentElement, Pixels, SharedString, Size, Stateful, Styled, Window, div, point, px, size,
};

use crate::style::{Style, Type};

const ICON: Pixels = px(64.);
/// How much of the icon is on the preview.
const INSIDE: f32 = 0.3;
/// Between the icon and the title.
const UNDER: Pixels = px(6.);
/// A title is at least this wide before it is cut short, also under a small preview.
const NARROW: f32 = 160.;
/// Between two pieces in the picture, so that one that is drawn smaller takes nothing from its neighbour.
const APART: Pixels = px(2.);

/// Where the captions are in their picture.
#[derive(Clone, Debug, PartialEq)]
pub struct Sheet {
    cells: Vec<Cell>,
    size: Size<Pixels>,
}

/// The pieces of one caption, in the picture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cell {
    /// The icon.
    pub icon: Bounds<Pixels>,
    /// The title.
    pub title: Bounds<Pixels>,
    /// The button.
    pub close: Bounds<Pixels>,
}

impl Sheet {
    /// For titles that would be this wide, in a picture that may have this size. The last ones get no caption where there
    /// are more than it has room for.
    pub fn new(style: &Style, titles: &[Pixels], room: Size<Pixels>) -> Self {
        let grid = style.shell.look.grid;
        let [icon, apart, close] = [ICON, APART, style.caption_close()].map(|length| grid.snap(length));
        let beside = icon + apart;
        let high = icon.max(close + apart + style.label_height()) + apart;
        let rows = ((room.height / high) as usize).max(1);
        let narrowest = beside + close + apart;
        let titles = &titles[..titles.len().min(rows * ((room.width / narrowest) as usize).max(1))];
        let columns = titles.len().div_ceil(rows).max(1);
        // Many titles are cut short earlier.
        let most = room.width / columns as f32 - beside - apart;
        let most = ((most * grid.scale()).floor() / grid.scale()).max(close);
        let widest = titles.iter().fold(close, |widest, title| widest.max((*title).min(most)));
        let cell = |(i, title): (usize, &Pixels)| {
            let corner = point((beside + widest + apart) * (i / rows) as f32, high * (i % rows) as f32);
            let at = |x, y, width, height| Bounds { origin: corner + point(x, y), size: size(width, height) };
            Cell {
                icon: at(px(0.), px(0.), icon, icon),
                close: at(beside, px(0.), close, close),
                title: at(beside, close + apart, (*title).min(most), style.label_height()),
            }
        };
        let whole = size((beside + widest + apart) * columns as f32, high * titles.len().clamp(1, rows) as f32);
        // A surface has whole logical pixels, also where the grid is finer.
        Self { cells: titles.iter().enumerate().map(cell).collect(), size: whole.map(|side| side.ceil()) }
    }

    /// One for each title that has a caption, in their order.
    pub fn cells(&self) -> &[Cell] {
        &self.cells
    }

    /// How large the picture is.
    pub fn size(&self) -> Size<Pixels> {
        self.size
    }
}

impl Style {
    /// The width of a title under a preview that is this wide, or whose width is not known.
    pub fn caption_width(&self, title: &SharedString, preview: Option<Pixels>, window: &Window) -> Pixels {
        let most = preview.map_or(self.widest_label(), |wide| wide.clamp(self.em(NARROW), self.widest_label()));
        self.shell.look.grid.snap(self.label_width(title, Type::Title, window).min(most))
    }

    /// The side of the button that closes a window.
    pub fn caption_close(&self) -> Pixels {
        self.em(32.)
    }

    /// Where the icon goes, from the middle of the preview's lower edge.
    pub fn caption_icon(&self) -> Bounds<Pixels> {
        let grid = self.shell.look.grid;
        let side = grid.snap(ICON);
        Bounds { origin: point(-side / 2., -grid.round(ICON * INSIDE)), size: size(side, side) }
    }

    /// Where a title of this width goes, from the same point.
    pub fn caption_title(&self, width: Pixels) -> Bounds<Pixels> {
        let grid = self.shell.look.grid;
        let top = self.caption_icon().bottom() + grid.snap(UNDER);
        Bounds { origin: point(-grid.round(width / 2.), top), size: size(width, self.label_height()) }
    }

    /// The button that closes a window, with this cross on `fill`.
    pub fn caption_button(&self, element: Stateful<Div>, cross: Glyph, fill: Hsla) -> Stateful<Div> {
        let side = self.caption_close();
        let cross = glyph(cross, self.em(16.), self.shell.text, STROKE);
        element.flex().items_center().justify_center().size(side).rounded(side / 2.).bg(fill).child(cross)
    }

    /// The pill of a title.
    pub fn caption_pill(&self, title: SharedString) -> Div {
        self.label(Type::Title).child(div().truncate().child(title))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::StyleOptions;

    #[test]
    fn captions_of_any_number_of_windows_are_apart_and_in_the_picture() {
        for text_scale in [1., 1.25, 2.] {
            let style = Style::new(&StyleOptions { text_scale, ..StyleOptions::default() });
            for count in [0, 1, 7, 16, 60, 200] {
                let titles: Vec<_> = (0..count).map(|i| px(40. + (i * 97 % 400) as f32)).collect();
                let room = size(px(1280.), px(720.));
                let sheet = Sheet::new(&style, &titles, room);
                let pieces: Vec<_> =
                    sheet.cells().iter().flat_map(|cell| [cell.icon, cell.title, cell.close]).collect();
                for (i, piece) in pieces.iter().enumerate() {
                    assert!(piece.right() <= sheet.size().width && piece.bottom() <= sheet.size().height);
                    assert!(pieces[..i].iter().all(|other| !other.intersects(piece)), "{count} at {text_scale}");
                }
                assert!(sheet.size().width <= room.width && sheet.size().height <= room.height);
                assert!(sheet.cells().len() >= (count as usize).min(40), "{count} at {text_scale}");
            }
        }
    }
}
