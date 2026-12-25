//! Where things are in the switcher, by GNOME's measures (`docs/research/gnome/windows.md`).

use dwerg_ui::gpui::{Bounds, Pixels, Size, point, px, size};

/// Round the tiles, with the line that GNOME has at the edge.
const AROUND: Pixels = px(13.);
const APART: Pixels = px(12.);
/// Round what is in a tile.
const INSIDE: Pixels = px(6.);
/// The icons of apps from the largest one down to the one they have when nothing is small enough.
const ICONS: [Pixels; 5] = [px(96.), px(64.), px(48.), px(32.), px(22.)];
/// The same for the pictures of windows, where those are the tiles.
const WINDOWS: [Pixels; 4] = [px(128.), px(96.), px(64.), px(48.)];
/// Of the largest one, the icon on the picture of a window.
const BADGE: f32 = 48. / 128.;
/// The picture of a window under its app, at most, and when there are many.
const THUMBNAIL: Pixels = px(256.);
const SMALLEST: Pixels = px(64.);
/// As high as this for its width.
const HIGH: f32 = 0.625;

/// What there is to place.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Content {
    pub tiles: usize,
    pub selected: usize,
    /// Whether the tiles are windows.
    pub windows: bool,
    /// Pictures of the windows of the selected app under the tiles.
    pub thumbnails: usize,
}

/// Where all of it is in the picture.
#[derive(Clone, Debug, PartialEq)]
pub struct Shape {
    /// How large what is in a tile is.
    pub face: Pixels,
    /// The tiles, of which those at the ends can be beside the list.
    pub tiles: Vec<Bounds<Pixels>>,
    /// What is seen of the tiles.
    pub view: Bounds<Pixels>,
    /// The icons of windows, which lie under everything else in the picture: a piece of it can only be drawn over a window
    /// when it is nowhere below it.
    pub badges: Vec<Bounds<Pixels>>,
    pub thumbnails: Vec<Bounds<Pixels>>,
    /// The card without the thumbnails and with them.
    pub list: Bounds<Pixels>,
    pub card: Bounds<Pixels>,
    /// Of the whole picture.
    pub size: Size<Pixels>,
}

fn row(count: usize, wide: Pixels) -> Pixels {
    (wide + APART) * count as f32 - APART
}

impl Shape {
    /// In a card that is at most this wide, with labels of this height.
    pub fn new(content: Content, most: Pixels, label: Pixels) -> Self {
        let Content { tiles: count, selected, windows, thumbnails } = content;
        let label = label.ceil();
        let sizes: &[_] = if windows { &WINDOWS } else { &ICONS };
        let inner = most - AROUND * 2.;
        // As wide as it is high, so that there is room for a name.
        let tile = |face: Pixels| face + label + INSIDE * 2.;
        let fits = sizes.iter().copied().find(|face| row(count, tile(*face)) <= inner);
        let face = fits.or(sizes.last().copied()).unwrap_or_default();
        let (tile, all) = (tile(face), row(count, tile(face)));
        let wide = all.min(inner);
        let list = size(wide + AROUND * 2., tile + AROUND * 2.);

        let room = (inner + APART) / thumbnails.max(1) as f32 - APART - INSIDE * 2.;
        let shown = room.floor().clamp(SMALLEST, THUMBNAIL);
        let cell = size(shown + INSIDE * 2., (shown * HIGH).round() + INSIDE * 3. + label);
        let strip = row(thumbnails, cell.width).min(inner);
        let (across, down) = match thumbnails {
            0 => (list.width, list.height),
            _ => (list.width.max(strip + AROUND * 2.), list.height + cell.height + AROUND),
        };
        let left = ((across - list.width) / 2.).floor();
        let list = Bounds::new(point(left, px(0.)), list);
        let view = Bounds::new(list.origin + point(AROUND, AROUND), size(wide, tile));
        // The selected one is in the middle, unless that leaves room at an end.
        let by = ((tile + APART) * selected as f32 + tile / 2. - wide / 2.).clamp(px(0.), all - wide).floor();
        let tiles = (0..count).map(|i| {
            let x = view.left() + (tile + APART) * i as f32 - by;
            Bounds::new(point(x, view.top()), size(tile, tile))
        });
        let badge = (face * BADGE).round();
        let badges = (0..if windows { count } else { 0 }).map(|i| {
            // Beside the edge of the card, whose pieces can be drawn a little larger.
            Bounds::new(point((badge + px(2.)) * i as f32, down + px(2.)), size(badge, badge))
        });
        let start = ((across - strip) / 2.).floor();
        let under = (0..thumbnails).map(|i| {
            let x = start + (cell.width + APART) * i as f32;
            Bounds::new(point(x, list.bottom()), cell)
        });
        let card = Bounds::new(point(px(0.), px(0.)), size(across, down));
        let (thumbnails, badges): (Vec<_>, Vec<_>) = (under.collect(), badges.collect());
        let right = badges.last().map_or(across, |last| last.right().max(across));
        let bottom = badges.last().map_or(down, Bounds::bottom);
        Self {
            face,
            tiles: tiles.collect(),
            view,
            badges,
            thumbnails,
            list,
            card,
            size: size(right.ceil(), bottom.ceil()),
        }
    }

    /// Where the icon of an app or the picture of a window is in its tile.
    pub fn face(&self, tile: Bounds<Pixels>) -> Bounds<Pixels> {
        let x = tile.left() + (tile.size.width - self.face) / 2.;
        Bounds::new(point(x, tile.top() + INSIDE), size(self.face, self.face))
    }

    /// Where the icon of a window is on its picture.
    pub fn badge(&self, tile: Bounds<Pixels>) -> Bounds<Pixels> {
        let (face, side) = (self.face(tile), (self.face * BADGE).round());
        Bounds::new(point(face.right() - side, face.bottom() - side), size(side, side))
    }

    /// Where the picture of a window is in its cell under the tiles.
    pub fn picture(&self, cell: Bounds<Pixels>) -> Bounds<Pixels> {
        let wide = cell.size.width - INSIDE * 2.;
        Bounds::new(cell.origin + point(INSIDE, INSIDE), size(wide, (wide * HIGH).round()))
    }

    /// Whether all of a tile is seen.
    pub fn shows(&self, tile: Bounds<Pixels>) -> bool {
        tile.left() >= self.view.left() && tile.right() <= self.view.right()
    }

    /// How far tiles go on beyond the two ends of the list.
    pub fn hidden(&self) -> [Pixels; 2] {
        let ends = self.tiles.first().zip(self.tiles.last());
        ends.map_or([px(0.); 2], |(first, last)| [self.view.left() - first.left(), last.right() - self.view.right()])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const APPS: Content = Content { tiles: 3, selected: 1, windows: false, thumbnails: 0 };
    const LABEL: Pixels = px(19.);

    fn shape(content: Content, most: f32) -> Shape {
        Shape::new(content, px(most), LABEL)
    }

    #[test]
    fn three_apps_are_as_large_as_in_gnome() {
        let shape = shape(APPS, 1896.);
        assert_eq!((shape.size, shape.face), (size(px(431.), px(153.)), px(96.)));
        assert_eq!(shape.tiles[0], Bounds::new(point(px(13.), px(13.)), size(px(127.), px(127.))));
        assert_eq!(shape.tiles[1].left() - shape.tiles[0].left(), px(139.));
    }

    #[test]
    fn icons_get_smaller_until_the_row_has_to_scroll() {
        let face = |tiles| shape(Content { tiles, ..APPS }, 1896.).face;
        assert_eq!(
            [13, 14, 17, 18, 20, 21, 25, 26, 200].map(face),
            [96., 64., 64., 48., 48., 32., 32., 22., 22.].map(px)
        );
        let ends = |selected| {
            let shape = shape(Content { tiles: 60, selected, ..APPS }, 1896.);
            assert!(shape.size.width <= px(1896.) && shape.shows(shape.tiles[selected]));
            shape.hidden().map(|hidden| hidden > px(0.))
        };
        assert_eq!([0, 30, 59].map(ends), [[false, true], [true, true], [true, false]]);
    }

    #[test]
    fn thumbnails_are_under_the_list_which_stays_where_it_is() {
        let with = |thumbnails| shape(Content { thumbnails, ..APPS }, 1896.);
        let (two, many) = (with(2), with(12));
        assert_eq!(two.thumbnails[0].size.width, px(268.));
        // The compositor puts the middle of the list in the middle of the display, so the rest is as wide on both sides.
        for shape in [&two, &many] {
            assert!((shape.list.center().x - shape.card.center().x).abs() <= px(1.));
            assert!(shape.thumbnails.iter().all(|cell| cell.left() >= px(13.) && cell.right() <= shape.card.right()));
            assert!(shape.thumbnails[0].top() >= shape.tiles[0].bottom() && shape.size.width <= px(1896.));
        }
        assert!(many.thumbnails[0].size.width < px(268.));
    }

    #[test]
    fn the_icon_of_a_window_is_drawn_outside_of_the_card() {
        let shape = shape(Content { windows: true, ..APPS }, 1896.);
        assert_eq!((shape.face, shape.badges.len()), (px(128.), 3));
        assert!(
            shape.badges.iter().all(|badge| badge.top() > shape.card.bottom() && badge.right() <= shape.size.width)
        );
        assert_eq!(shape.badge(shape.tiles[0]).bottom_right(), shape.face(shape.tiles[0]).bottom_right());
    }
}
