//! Where everything in the popup is: a row of buttons, the sliders, two columns of tiles and a row for the apps without a
//! window, with a menu under the row it opens from. All lengths are GNOME's at a font of 11 pt.

use dwerg_ui::gpui::{Bounds, Pixels, point, px, size};

use super::{menu::Menu, tiles::What};

/// The popup, and what is round its content: the padding and the line inside its edge.
pub const WIDE: f32 = 402.;
pub const AROUND: f32 = 19.;
pub const INSIDE: f32 = WIDE - AROUND * 2.;
/// Between two rows, and between two columns.
pub const GAP: f32 = 12.;
/// A round button of the first row, a row with a slider, and a tile.
pub const ROUND: f32 = 38.;
pub const LEVEL: f32 = 28.;
pub const TILE: (f32, f32) = (176., 48.);
/// The row for the apps without a window.
pub const AWAY: f32 = 40.;

/// A slider of the popup.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Level {
    /// How loud the speakers are.
    Out,
    /// How loud the microphone is.
    In,
    /// How bright the display is.
    Light,
    /// How bright the keys are.
    Keys,
    /// How loud an app is, by the number of what it plays.
    App(u32),
}

/// A row.
#[derive(Clone, Debug, PartialEq)]
pub enum Band {
    /// The battery and the round buttons.
    Head,
    /// A slider.
    Level(Level),
    /// One or two tiles.
    Tiles(Vec<What>),
    /// How many apps run without a window.
    Away,
}

impl Band {
    /// All of them, with the last one while an app `is_away`.
    pub fn all(levels: impl IntoIterator<Item = Level>, tiles: &[What], is_away: bool) -> Vec<Self> {
        let levels = levels.into_iter().map(Self::Level);
        let tiles = tiles.chunks(2).map(|two| Self::Tiles(two.to_vec()));
        [Self::Head].into_iter().chain(levels).chain(tiles).chain(is_away.then_some(Self::Away)).collect()
    }

    fn high(&self) -> f32 {
        match self {
            Self::Head => ROUND,
            Self::Level(_) => LEVEL,
            Self::Tiles(_) => TILE.1,
            Self::Away => AWAY,
        }
    }

    /// The menus that open under it.
    pub fn menus(&self) -> Vec<Menu> {
        match self {
            Self::Head => vec![Menu::Power],
            Self::Level(Level::Out) => vec![Menu::Out],
            Self::Level(Level::In) => vec![Menu::In],
            Self::Level(_) => Vec::new(),
            Self::Away => vec![Menu::Away],
            Self::Tiles(tiles) => tiles.iter().map(|what| Menu::Of(*what)).collect(),
        }
    }
}

/// Where the rows and the menus are.
#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    /// Each row with its upper edge.
    pub bands: Vec<(Band, Pixels)>,
    /// Each menu of which something is seen, with the number of the row it hangs from.
    pub cards: Vec<(Menu, usize, Bounds<Pixels>)>,
    /// How high the popup is.
    pub high: Pixels,
}

impl Layout {
    /// Lays the rows out. `card` says how high a menu is and how far it is open, from 0 to 1.
    pub fn new(bands: Vec<Band>, card: impl Fn(Menu) -> (Pixels, f32), em: impl Fn(f32) -> Pixels) -> Self {
        let (mut top, mut placed, mut cards) = (em(AROUND), Vec::new(), Vec::new());
        for (row, band) in bands.into_iter().enumerate() {
            if row > 0 {
                top += em(GAP);
            }
            let (from, menus) = (top, band.menus());
            top += em(band.high());
            placed.push((band, from));
            for menu in menus {
                let (high, share) = card(menu);
                if share <= 0. {
                    continue;
                }
                top += em(GAP) * share;
                let seen = high * share;
                cards.push((menu, row, Bounds { origin: point(em(AROUND), top), size: size(em(INSIDE), seen) }));
                top += seen;
            }
        }
        Self { bands: placed, cards, high: top + em(AROUND) }
    }

    /// How high the rows are without a menu.
    pub fn least(bands: &[Band], em: impl Fn(f32) -> Pixels) -> Pixels {
        let gaps = em(GAP) * bands.len().saturating_sub(1) as f32;
        bands.iter().map(|band| em(band.high())).sum::<Pixels>() + gaps + em(AROUND) * 2.
    }
}

/// Where an arrow key goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    Up,
    Down,
    Left,
    Right,
}

/// The next thing that way, by where each is. To the side that is in the same line only.
pub fn next<K: Copy + PartialEq>(from: K, way: Way, places: &[(K, Bounds<Pixels>)]) -> Option<K> {
    let here = places.iter().find(|(key, _)| *key == from)?.1;
    let far = |there: &Bounds<Pixels>| {
        let [a, b] = [here.center(), there.center()];
        let (along, across, is_near) = match way {
            Way::Down => (there.top() - here.bottom(), (b.x - a.x).abs(), there.top() >= here.bottom() - px(1.)),
            Way::Up => (here.top() - there.bottom(), (b.x - a.x).abs(), there.bottom() <= here.top() + px(1.)),
            Way::Right => (there.left() - here.right(), px(0.), there.left() >= here.right() - px(2.)),
            Way::Left => (here.left() - there.right(), px(0.), there.right() <= here.left() + px(2.)),
        };
        let in_line = there.top() < here.bottom() && here.top() < there.bottom();
        let is_there = is_near && (in_line || matches!(way, Way::Up | Way::Down));
        // The row that is next counts, and in it what is closest.
        is_there.then(|| (along.as_f32().round() as i32, across.as_f32().round() as i32))
    };
    let all = places.iter().filter(|(key, _)| *key != from);
    all.filter_map(|(key, there)| Some((far(there)?, *key))).min_by_key(|(far, _)| *far).map(|(_, key)| key)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TILES: [What; 5] = [What::Wifi, What::Bluetooth, What::Profile, What::Dark, What::Quiet];

    fn bands() -> Vec<Band> {
        Band::all([Level::Out, Level::Light], &TILES, false)
    }

    /// `docs/research/gnome/geometry.json`: `quick-settings` and `quick-settings-menu`.
    #[test]
    fn rows_are_where_gnomes_are() {
        let layout = Layout::new(bands(), |_| (px(0.), 0.), px);
        let tops: Vec<_> = layout.bands.iter().map(|(_, top)| top.as_f32()).collect();
        assert_eq!(tops, [19., 69., 109., 149., 209., 269.]);
        assert_eq!((layout.high, layout.cards.len()), (px(336.), 0));
        assert_eq!(Layout::least(&bands(), px), px(336.));
        assert_eq!(Layout::least(&Band::all([Level::Out, Level::Light], &TILES, true), px), px(336. + 12. + 40.));

        let open = |menu| if menu == Menu::Of(What::Bluetooth) { (px(247.), 1.) } else { (px(100.), 0.) };
        let layout = Layout::new(bands(), open, px);
        let card = Bounds { origin: point(px(19.), px(209.)), size: size(px(364.), px(247.)) };
        assert_eq!(layout.cards, [(Menu::Of(What::Bluetooth), 3, card)]);
        assert_eq!((layout.bands[4].1, layout.high), (px(468.), px(595.)));
    }

    #[test]
    fn two_menus_of_a_row_share_the_way_between_them() {
        let half = |menu| match menu {
            Menu::Of(What::Wifi) => (px(200.), 0.25),
            Menu::Of(What::Bluetooth) => (px(200.), 0.75),
            _ => (px(200.), 0.),
        };
        let layout = Layout::new(bands(), half, px);
        assert_eq!(layout.high, px(336. + 212.));
        assert_eq!(layout.cards.iter().map(|(.., card)| card.top()).collect::<Vec<_>>(), [px(200.), px(259.)]);
    }

    #[test]
    fn arrows_go_to_what_is_seen_there() {
        let place = |x, y, wide, high| Bounds { origin: point(px(x), px(y)), size: size(px(wide), px(high)) };
        let places = [
            ("lock", place(295., 19., 38., 38.)),
            ("power", place(345., 19., 38., 38.)),
            ("volume", place(19., 69., 364., 28.)),
            ("wi-fi", place(19., 109., 139., 48.)),
            ("networks", place(159., 109., 36., 48.)),
            ("bluetooth", place(207., 109., 139., 48.)),
            ("dark", place(19., 169., 176., 48.)),
        ];
        let go = |from, way| next(from, way, &places);
        assert_eq!(go("power", Way::Left), Some("lock"));
        assert_eq!(go("lock", Way::Down), Some("volume"));
        assert_eq!(go("wi-fi", Way::Right), Some("networks"));
        assert_eq!(go("networks", Way::Right), Some("bluetooth"));
        assert_eq!(go("bluetooth", Way::Down), Some("dark"));
        assert_eq!(go("dark", Way::Up), Some("wi-fi"));
        assert_eq!((go("dark", Way::Down), go("dark", Way::Right), go("lock", Way::Up)), (None, None, None));
    }
}
