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
    /// The one of them that is selected.
    pub window: usize,
    /// The first one is at the right.
    pub rtl: bool,
}

/// Things beside each other, of which those at the ends can be out of view.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub places: Vec<Bounds<Pixels>>,
    pub view: Bounds<Pixels>,
}

/// Where all of it is in the picture.
#[derive(Clone, Debug, PartialEq)]
pub struct Shape {
    /// How large what is in a tile is.
    pub face: Pixels,
    pub tiles: Row,
    /// The icons of windows, which lie under everything else in the picture: a piece of it can only be drawn over a window
    /// when it is nowhere below it.
    pub badges: Vec<Bounds<Pixels>>,
    pub thumbnails: Row,
    /// The card without the thumbnails and with them.
    pub list: Bounds<Pixels>,
    pub card: Bounds<Pixels>,
    /// Of the whole picture.
    pub size: Size<Pixels>,
    rtl: bool,
}

/// How much room so many of this width take beside each other.
fn length(count: usize, wide: Pixels) -> Pixels {
    ((wide + APART) * count as f32 - APART).max(px(0.))
}

impl Row {
    /// So many of this width. The selected one is in the middle, unless that leaves room at an end.
    fn new(count: usize, wide: Pixels, selected: usize, view: Bounds<Pixels>, rtl: bool) -> Self {
        let (seen, each) = (view.size.width, wide + APART);
        let most = (length(count, wide) - seen).max(px(0.));
        let by = (each * selected as f32 + wide / 2. - seen / 2.).clamp(px(0.), most).floor();
        let place = |i| {
            let before = each * i as f32 - by;
            let left = if rtl { view.right() - before - wide } else { view.left() + before };
            Bounds::new(point(left, view.top()), size(wide, view.size.height))
        };
        Self { places: (0..count).map(place).collect(), view }
    }

    /// Whether all of one is seen.
    pub fn shows(&self, place: Bounds<Pixels>) -> bool {
        place.left() >= self.view.left() && place.right() <= self.view.right()
    }

    /// Where one is in the view.
    pub fn in_view(&self, i: usize) -> Bounds<Pixels> {
        let place = self.places[i];
        Bounds { origin: place.origin - self.view.origin, ..place }
    }

    /// How far it goes on beyond the left and the right end of the view.
    pub fn hidden(&self) -> [Pixels; 2] {
        let ends = self.places.first().zip(self.places.last());
        ends.map_or([px(0.); 2], |(first, last)| {
            let (left, right) = (first.left().min(last.left()), first.right().max(last.right()));
            [self.view.left() - left, right - self.view.right()]
        })
    }
}

impl Shape {
    /// In a card that is at most this wide, with labels of this height.
    pub fn new(content: Content, most: Pixels, label: Pixels) -> Self {
        let Content { tiles: count, selected, windows, thumbnails, window, rtl } = content;
        let label = label.ceil();
        let sizes: &[_] = if windows { &WINDOWS } else { &ICONS };
        let inner = most - AROUND * 2.;
        // As wide as it is high, so that there is room for a name.
        let tile = |face: Pixels| face + label + INSIDE * 2.;
        let fits = sizes.iter().copied().find(|face| length(count, tile(*face)) <= inner);
        let face = fits.or(sizes.last().copied()).unwrap_or_default();
        let (tile, all) = (tile(face), length(count, tile(face)));
        let wide = all.min(inner);
        let list = size(wide + AROUND * 2., tile + AROUND * 2.);

        let room = (inner + APART) / thumbnails.max(1) as f32 - APART - INSIDE * 2.;
        let shown = room.floor().clamp(SMALLEST, THUMBNAIL);
        let cell = size(shown + INSIDE * 2., (shown * HIGH).round() + INSIDE * 3. + label);
        let strip = length(thumbnails, cell.width).min(inner);
        let (across, down) = match thumbnails {
            0 => (list.width, list.height),
            _ => (list.width.max(strip + AROUND * 2.), list.height + cell.height + AROUND),
        };
        let left = ((across - list.width) / 2.).floor();
        let list = Bounds::new(point(left, px(0.)), list);
        let view = Bounds::new(list.origin + point(AROUND, AROUND), size(wide, tile));
        let tiles = Row::new(count, tile, selected, view, rtl);
        let badge = (face * BADGE).round();
        // Each is under its tile, so that they need no more width than the card. Not at the edge of that, whose pieces can be
        // drawn a little larger.
        let under = |tile: &Bounds<Pixels>| Bounds::new(point(tile.left(), down + px(2.)), size(badge, badge));
        let badges: Vec<_> = tiles.places.iter().take(if windows { count } else { 0 }).map(under).collect();
        let under = Bounds::new(point(((across - strip) / 2.).floor(), list.bottom()), size(strip, cell.height));
        let thumbnails = Row::new(thumbnails, cell.width, window, under, rtl);
        let card = Bounds::new(point(px(0.), px(0.)), size(across, down));
        let bottom = badges.last().map_or(down, Bounds::bottom);
        Self { face, tiles, badges, thumbnails, list, card, size: size(across.ceil(), bottom.ceil()), rtl }
    }

    /// Where the icon of an app or the picture of a window is in its tile.
    pub fn face(&self, tile: Bounds<Pixels>) -> Bounds<Pixels> {
        let x = tile.left() + (tile.size.width - self.face) / 2.;
        Bounds::new(point(x, tile.top() + INSIDE), size(self.face, self.face))
    }

    /// Where the icon of a window is on its picture.
    pub fn badge(&self, tile: Bounds<Pixels>) -> Bounds<Pixels> {
        let (face, side) = (self.face(tile), (self.face * BADGE).round());
        let left = if self.rtl { face.left() } else { face.right() - side };
        Bounds::new(point(left, face.bottom() - side), size(side, side))
    }

    /// Where the picture of a window is in its cell under the tiles.
    pub fn picture(&self, cell: Bounds<Pixels>) -> Bounds<Pixels> {
        let wide = cell.size.width - INSIDE * 2.;
        Bounds::new(cell.origin + point(INSIDE, INSIDE), size(wide, (wide * HIGH).round()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const APPS: Content = Content { tiles: 3, selected: 1, windows: false, thumbnails: 0, window: 0, rtl: false };
    const LABEL: Pixels = px(19.);

    fn shape(content: Content, most: f32) -> Shape {
        Shape::new(content, px(most), LABEL)
    }

    #[test]
    fn three_apps_are_as_large_as_in_gnome() {
        let shape = shape(APPS, 1896.);
        assert_eq!((shape.size, shape.face), (size(px(431.), px(153.)), px(96.)));
        let tiles = &shape.tiles.places;
        assert_eq!(tiles[0], Bounds::new(point(px(13.), px(13.)), size(px(127.), px(127.))));
        assert_eq!(tiles[1].left() - tiles[0].left(), px(139.));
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
            assert!(shape.size.width <= px(1896.) && shape.tiles.shows(shape.tiles.places[selected]));
            shape.tiles.hidden().map(|hidden| hidden > px(0.))
        };
        assert_eq!([0, 30, 59].map(ends), [[false, true], [true, true], [true, false]]);
    }

    #[test]
    fn thumbnails_are_under_the_list_which_stays_where_it_is() {
        let with = |thumbnails| shape(Content { thumbnails, ..APPS }, 1896.);
        let (two, many) = (with(2), with(12));
        assert_eq!(two.thumbnails.places[0].size.width, px(268.));
        // The compositor puts the middle of the list in the middle of the display, so the rest is as wide on both sides.
        for shape in [&two, &many] {
            assert!((shape.list.center().x - shape.card.center().x).abs() <= px(1.));
            let (cells, tiles) = (&shape.thumbnails.places, &shape.tiles.places);
            assert!(cells.iter().all(|cell| cell.left() >= px(13.) && cell.right() <= shape.card.right()));
            assert!(cells[0].top() >= tiles[0].bottom() && shape.size.width <= px(1896.));
        }
        assert!(many.thumbnails.places[0].size.width < px(268.));
    }

    #[test]
    fn thumbnails_that_do_not_fit_go_by_with_the_selected_one() {
        let ends = |window| {
            let shape = shape(Content { thumbnails: 60, window, ..APPS }, 1896.);
            let row = &shape.thumbnails;
            assert!(shape.size.width <= px(1896.) && row.shows(row.places[window]) && row.view.left() == px(13.));
            row.hidden().map(|hidden| hidden > px(0.))
        };
        assert_eq!([0, 30, 59].map(ends), [[false, true], [true, true], [true, false]]);
    }

    #[test]
    fn from_right_to_left_all_of_it_is_the_other_way_round() {
        for content in [
            Content { thumbnails: 2, ..APPS },
            Content { tiles: 60, selected: 3, ..APPS },
            Content { thumbnails: 60, window: 59, ..APPS },
            Content { windows: true, ..APPS },
        ] {
            let [ltr, rtl] = [false, true].map(|rtl| shape(Content { rtl, ..content }, 1896.));
            assert_eq!((rtl.size, rtl.card, rtl.list), (ltr.size, ltr.card, ltr.list));
            for (row, before) in [(&rtl.tiles, &ltr.tiles), (&rtl.thumbnails, &ltr.thumbnails)] {
                assert_eq!(row.view, before.view);
                for (place, before) in row.places.iter().zip(&before.places) {
                    assert_eq!(place.left() - row.view.left(), row.view.right() - before.right());
                }
                let [left, right] = before.hidden();
                assert_eq!(row.hidden(), [right, left]);
            }
            let tile = rtl.tiles.places[0];
            assert_eq!(rtl.badge(tile).bottom_left(), rtl.face(tile).bottom_left());
        }
    }

    #[test]
    fn the_icon_of_a_window_is_drawn_outside_of_the_card() {
        let shape = shape(Content { windows: true, ..APPS }, 1896.);
        assert_eq!((shape.face, shape.badges.len()), (px(128.), 3));
        assert!(
            shape.badges.iter().all(|badge| badge.top() > shape.card.bottom() && badge.right() <= shape.size.width)
        );
        // The compositor gives no more than there is, and a picture that has less room than it needs is not shown.
        assert!(self::shape(Content { tiles: 200, windows: true, ..APPS }, 776.).size.width <= px(776.));
        let tile = shape.tiles.places[0];
        assert_eq!(shape.badge(tile).bottom_right(), shape.face(tile).bottom_right());
    }
}
