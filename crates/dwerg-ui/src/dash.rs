//! The shape of the dash: how large its icons are and where each is.
//!
//! In the reading direction: the pinned apps, a line, the other running apps, and the button of the app grid. The apps
//! are a list of their own that scrolls when they do not fit at the smallest size. The button stays where it is.

use nd_adwaita::{Grid, Pointer};
use nd_gpui::gpui::{Div, Hsla, IntoElement, ParentElement, Pixels, Size, Stateful, Styled, div, px, size};
use nd_theme::color::with_alpha;

use crate::style::Style;

/// The sizes of icons. GNOME goes on down to 16, where one can hardly be told from another. Ours scroll instead.
const SIZES: [f32; 3] = [64., 48., 32.];
/// Between the dash's edge and a tile.
const PADDING: f32 = 12.;
/// Between an icon and its tile's edge.
const INSET: f32 = 6.;
const GAP: f32 = 4.;
/// Beside the line, to the tile on each side.
const BESIDE: f32 = 8.;
/// How much of the output's height the dash may take, with what is free under it.
const SHARE: f32 = 0.16;
/// Between the dash and the output's edges.
const FREE: f32 = 12.;

/// The dash with this many apps on this output.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dash {
    icon: Pixels,
    tile: Pixels,
    gap: Pixels,
    padding: Pixels,
    beside: Pixels,
    line: Pixels,
    pinned: usize,
    running: usize,
    /// The width there is for the apps.
    room: Pixels,
    /// How wide all of it can be.
    most: Pixels,
}

impl Dash {
    /// With the largest icons that fit, up to `largest`.
    pub fn new(grid: Grid, [pinned, running]: [usize; 2], output: Size<Pixels>, largest: Option<u32>) -> Self {
        let largest = largest.map_or(SIZES[0], |largest| largest.max(16) as f32);
        let width = output.width - px(FREE * 2.);
        let whole = |icon: f32| Self {
            icon: grid.snap(px(icon)),
            tile: grid.snap(px(icon + INSET * 2.)),
            gap: grid.snap(px(GAP)),
            padding: grid.snap(px(PADDING)),
            beside: grid.snap(px(BESIDE)),
            line: grid.hair(),
            pinned,
            running,
            room: Pixels::MAX,
            most: width,
        };
        let fits = |dash: &Self| {
            dash.size().height + px(FREE) <= output.height * SHARE && dash.edges() + dash.apps_width() <= width
        };
        let sizes = SIZES.into_iter().filter(|size| *size < largest);
        let dash = std::iter::once(largest).chain(sizes).map(whole).find(fits);
        dash.unwrap_or_else(|| whole(largest.min(SIZES[2]))).with([pinned, running])
    }

    /// The same one with this many apps. Its icons keep their size.
    pub fn with(self, [pinned, running]: [usize; 2]) -> Self {
        let dash = Self { pinned, running, ..self };
        Self { room: dash.apps_width().min((self.most - dash.edges()).max(px(0.))), ..dash }
    }

    /// What is beside the apps: the padding, the button of the app grid and its gap.
    fn edges(&self) -> Pixels {
        let gap = if self.count() == 0 { px(0.) } else { self.gap };
        self.padding * 2. + self.tile + gap
    }

    fn apps_width(&self) -> Pixels {
        self.count().checked_sub(1).map_or(px(0.), |last| self.app(last) + self.tile)
    }

    /// How many are pinned, and how many are not.
    pub fn counts(&self) -> [usize; 2] {
        [self.pinned, self.running]
    }

    /// How many apps there are.
    pub fn count(&self) -> usize {
        self.pinned + self.running
    }

    /// The side of an icon.
    pub fn icon(&self) -> Pixels {
        self.icon
    }

    /// The side of a tile.
    pub fn tile(&self) -> Pixels {
        self.tile
    }

    /// Above the tiles, and beside the first.
    pub fn padding(&self) -> Pixels {
        self.padding
    }

    /// The size of all of it.
    pub fn size(&self) -> Size<Pixels> {
        size(self.edges() + self.room.min(self.apps_width()), self.tile + self.padding * 2.)
    }

    /// The width of the apps that can be seen at once.
    pub fn room(&self) -> Pixels {
        self.room
    }

    /// How far the apps can scroll.
    pub fn overflow(&self) -> Pixels {
        self.apps_width() - self.room
    }

    /// How far into the list an app's tile begins.
    pub fn app(&self, index: usize) -> Pixels {
        let line = if index >= self.pinned && self.pinned > 0 { self.around_line() } else { px(0.) };
        (self.tile + self.gap) * index as f32 + line
    }

    /// How far into the list the line between the pinned apps and the others is, if there are both.
    pub fn line(&self) -> Option<Pixels> {
        (self.pinned > 0 && self.running > 0).then(|| self.app(self.pinned) - self.beside - self.line)
    }

    /// What the line adds to the gap it is in.
    fn around_line(&self) -> Pixels {
        self.beside * 2. + self.line - self.gap
    }

    /// How far from the dash's edge the button of the app grid begins.
    pub fn button(&self) -> Pixels {
        self.size().width - self.padding - self.tile
    }

    /// Over how much of both ends of the list the apps fade out after scrolling this far: over as much as is out of sight
    /// there, up to most of a tile.
    pub fn fades(&self, scrolled: Pixels) -> [Pixels; 2] {
        [scrolled, self.overflow() - scrolled].map(|hidden| hidden.min(self.fade()))
    }

    fn fade(&self) -> Pixels {
        self.tile * 0.75
    }

    /// The scroll position nearest to this one that shows all of an app, beside the fade.
    pub fn reveal(&self, index: usize, scrolled: Pixels) -> Pixels {
        let start = self.app(index);
        let last = start + self.tile + self.fade() - self.room;
        scrolled.min(start - self.fade()).max(last).clamp(px(0.), self.overflow())
    }
}

impl Style {
    /// What is under the item that the pointer or the keyboard is on.
    pub fn dash_highlight(&self, share: f32) -> Div {
        self.shell.highlight(with_alpha(self.shell.text, self.shell.text.a * share), px(16.))
    }

    /// An item of the dash with its icon, the dot of an app that `runs`, and the ring of the keyboard's focus.
    pub fn dash_item(
        &self,
        element: Stateful<Div>,
        dash: &Dash,
        icon: impl IntoElement,
        runs: bool,
        ring: bool,
    ) -> Stateful<Div> {
        let item = self.shell.dash_item(element, icon, dash.icon(), self.shell.text, runs, &Pointer::REST);
        item.children(ring.then(|| self.shell.focus_ring(false, px(16.))))
    }

    /// The line between the pinned apps and the others.
    pub fn dash_line(&self, dash: &Dash) -> Div {
        let ink: Hsla = self.shell.text;
        div().w(dash.line).h(dash.icon * 0.75).bg(with_alpha(ink, ink.a * 0.25))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL_HD: [f32; 2] = [1920., 1080.];

    fn dash(apps: [usize; 2], [width, height]: [f32; 2], largest: Option<u32>) -> Dash {
        Dash::new(Grid::new(1.), apps, size(px(width), px(height)), largest)
    }

    #[test]
    fn icons_are_as_large_as_the_output_has_room_for() {
        for (apps, output, largest, icon) in [
            ([6, 0], FULL_HD, None, 64.),
            ([21, 0], FULL_HD, None, 64.),
            ([24, 4], FULL_HD, None, 48.),
            ([36, 0], FULL_HD, None, 32.),
            ([6, 0], [1280., 690.], None, 48.),
            ([6, 0], [640., 480.], None, 32.),
            ([6, 0], FULL_HD, Some(24), 24.),
            ([6, 0], FULL_HD, Some(40), 40.),
            ([24, 4], FULL_HD, Some(50), 48.),
        ] {
            let dash = dash(apps, output, largest);
            assert_eq!(dash.icon(), px(icon), "{apps:?} on {output:?}");
            assert_eq!(dash.overflow(), px(0.));
            assert!(dash.size().width <= px(output[0] - 24.));
        }
    }

    #[test]
    fn the_line_is_there_when_it_has_two_sides() {
        assert_eq!(dash([3, 0], FULL_HD, None).size(), dash([0, 3], FULL_HD, None).size());
        let both = dash([2, 1], FULL_HD, None);
        assert_eq!((both.line(), both.app(2)), (Some(px(164.)), px(173.)));
        assert_eq!(dash([3, 0], FULL_HD, None).line(), None);
        assert_eq!(dash([0, 3], FULL_HD, None).app(0), px(0.));
    }

    #[test]
    fn one_more_app_does_not_change_the_icons() {
        // Two more would not fit with icons as large as these.
        let full = dash([22, 0], FULL_HD, None);
        assert_eq!(full.icon(), px(64.));
        let more = full.with([24, 0]);
        assert_eq!((more.icon(), more.size().width), (px(64.), px(1896.)));
        assert!(more.overflow() > px(0.));
        assert_eq!(more.with([22, 0]), full);
    }

    #[test]
    fn without_apps_there_is_the_button_with_its_padding() {
        let empty = dash([0, 0], FULL_HD, None);
        assert_eq!((empty.size(), empty.button()), (size(px(100.), px(100.)), px(12.)));
    }

    #[test]
    fn what_does_not_fit_scrolls_and_the_button_stays() {
        let long = dash([40, 0], [800., 1080.], None);
        assert_eq!((long.icon(), long.size().width), (px(32.), px(776.)));
        assert_eq!(long.button(), px(776. - 12. - 44.));
        // Nothing fades where nothing is out of sight, and little where little is.
        let (fade, all) = (px(33.), long.overflow());
        assert_eq!(long.fades(px(0.)), [px(0.), fade]);
        assert_eq!(long.fades(px(5.)), [px(5.), fade]);
        assert_eq!(long.fades(all), [fade, px(0.)]);
        // An app that is shown is beside the fade, except for the first and the last, where there is none.
        assert_eq!((long.reveal(39, px(0.)), long.reveal(0, all)), (all, px(0.)));
        for (index, from) in [(20, px(0.)), (20, all)] {
            let to = long.reveal(index, from);
            let [start, end] = [long.app(index) - to, long.app(index) - to + long.tile()];
            assert!(start >= fade && end <= long.room() - fade);
            assert_eq!(long.reveal(index, to), to, "it is there already");
        }
    }
}
