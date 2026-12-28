//! What of the bar the compositor moves: its background, the light behind the button that opens the overview, its ink,
//! the dots and the signs that stay. The shell declares them once, and a swipe takes them along without a commit.

use dwerg_ui::{
    dots::Dots,
    gpui::{Bounds, Hsla, Pixels, Size, point, px, size},
    style::Bar,
};

use crate::parts::{Attach, Driver, Kind, Part, Stop};

/// Everything the pieces depend on.
#[derive(Clone, Debug, PartialEq)]
pub struct Pieces {
    /// The black strip around the camera stays opaque even during the overview transition.
    pub notched: bool,
    /// How high the line under it is.
    pub hairline: Pixels,
    /// Its colours over the desktop.
    pub desktop: Bar,
    /// The colour of text and icons in the overview.
    pub overview: Hsla,
    /// Where the button is lit that the overview is open from, and in what share of the ink.
    pub lit: Option<(Bounds<Pixels>, f32)>,
    /// What of it stays where it is when it hides.
    pub signs: Option<Bounds<Pixels>>,
    /// The dots, and where their row is.
    pub dots: Option<(Dots, Bounds<Pixels>)>,
    /// Whether lines run from right to left.
    pub rtl: bool,
    /// The workspace in view when the overview is closed, and when it is open. They differ only while the overview moves.
    pub views: [usize; 2],
    /// Whether the overview is moving, and else whether it is open.
    pub overview_is: Is,
}

/// What the overview does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Is {
    /// It is closed.
    Closed,
    /// It is open.
    Open,
    /// It is on its way.
    Moving,
}

impl Pieces {
    /// Whether text and icons have two colours. The picture then has the bar a second time under the first, as it is in
    /// the overview.
    pub fn two_inks(desktop: Hsla, overview: Hsla) -> bool {
        desktop != overview
    }

    /// All of them for a bar of this size, the one in front last.
    pub fn parts(&self, bar: Size<Pixels>) -> Vec<Part> {
        let whole = Bounds { origin: point(px(0.), px(0.)), size: bar };
        let mut parts = Vec::new();
        let by_overview = |kind, size, closed: Stop, open: Stop| {
            let stops = if closed == open { vec![(0, closed)] } else { vec![(0, closed), (1, open)] };
            Part::new(kind, Driver::Overview, size, stops)
        };
        let two = Self::two_inks(self.desktop.ink, self.overview);
        if two {
            parts.push(by_overview(Kind::Frame, Size::default(), Stop::picture(whole), Stop::picture(whole)));
        }
        let line = Bounds { origin: point(px(0.), bar.height - self.hairline), size: size(bar.width, self.hairline) };
        for (rect, color) in [(whole, Some(self.desktop.fill)), (line, self.desktop.line)] {
            if let Some(color) = color {
                let stop = Stop::solid(rect, px(0.), color);
                let open = if self.notched { stop } else { stop.faint(0.) };
                parts.push(by_overview(Kind::Solid, Size::default(), stop, open));
            }
        }
        if let Some((rect, share)) = self.lit {
            let stop = |ink| Stop::solid(rect, rect.size.height / 2., ink);
            let (closed, open) = (stop(self.desktop.ink).faint(0.), stop(self.overview).faint(share));
            parts.push(by_overview(Kind::Solid, Size::default(), closed, open));
        }
        if two {
            // The one in front has the pointer for as long as anything of it is seen.
            let below = Stop { source: point(px(0.), bar.height), ..Stop::picture(whole) };
            parts.push(by_overview(Kind::Picture, bar, below.faint(0.), below));
            parts.push(by_overview(Kind::Picture, bar, Stop::picture(whole), Stop::picture(whole).faint(0.)));
        } else {
            parts.push(by_overview(Kind::Picture, bar, Stop::picture(whole), Stop::picture(whole)));
        }
        if let Some(rect) = self.signs {
            // What is behind it then is a window of any colour.
            let radius = rect.size.height / 2.;
            let ground = Stop::solid(rect, radius, self.desktop.fill.alpha(1.));
            let ground = Part::new(Kind::Solid, Driver::Overview, Size::default(), vec![(0, ground)]);
            let signs = Stop { radius, ..Stop::picture(rect) };
            let signs = Part::new(Kind::Picture, Driver::Overview, rect.size, vec![(0, signs)]);
            parts.extend([ground, signs].map(|part| Part { attach: Attach::Bar, ..part }));
        }
        if let Some((dots, row)) = &self.dots {
            parts.extend((0..dots.count()).map(|index| self.dot(dots, *row, index)));
        }
        parts
    }

    fn dot(&self, dots: &Dots, row: Bounds<Pixels>, index: usize) -> Part {
        let seen = |at: usize, ink| {
            let dot = dots.dot(index, at as f32);
            let x = if self.rtl { dots.width() - dot.x - dot.width } else { dot.x };
            let rect = Bounds { origin: row.origin + point(x, dot.y), size: size(dot.width, dot.height) };
            Stop::solid(rect, dot.height / 2., ink).faint(dot.opacity)
        };
        let inks = [self.desktop.ink, self.overview];
        // A piece follows one number. While the overview changes the ink, a workspace that changes too comes with it.
        let (driver, stops) = if self.overview_is == Is::Moving && Self::two_inks(inks[0], inks[1]) {
            (Driver::Overview, (0..2).map(|end| (end as u32, seen(self.views[end], inks[end]))).collect())
        } else {
            let ink = inks[usize::from(self.overview_is == Is::Open)];
            (Driver::Workspace, (0..dots.count()).map(|at| (at as u32, seen(at, ink))).collect())
        };
        Part::new(Kind::Solid, driver, Size::default(), stops)
    }
}

#[cfg(test)]
mod tests {
    use dwerg_ui::style::{Style, StyleOptions};

    use super::*;

    fn pieces(dark: bool, overview_is: Is, views: [usize; 2]) -> Pieces {
        let [style, overview] = [dark, true].map(|dark| Style::new(&StyleOptions { dark, ..StyleOptions::default() }));
        let dots = Dots::new(&style, 3);
        let row = Bounds { origin: point(px(15.), px(12.)), size: size(dots.width(), dots.height()) };
        let (hairline, lit) = (px(1.), Some((row, 0.28)));
        let (desktop, overview) = (style.bar, overview.bar.ink);
        Pieces {
            notched: false,
            hairline,
            desktop,
            overview,
            lit,
            signs: None,
            dots: Some((dots, row)),
            rtl: false,
            views,
            overview_is,
        }
    }

    fn dots(pieces: &Pieces) -> Vec<Part> {
        pieces.parts(size(px(800.), px(32.))).split_off(pieces.parts(size(px(800.), px(32.))).len() - 3)
    }

    /// A finger turns round what it does at any moment, so the place at which something is may not depend on where it is
    /// going.
    #[test]
    fn dots_that_change_their_ink_keep_their_place_when_the_overview_begins_and_ends() {
        let [closed, open] = [Is::Closed, Is::Open].map(|is| dots(&pieces(false, is, [1, 1])));
        for (i, moving) in dots(&pieces(false, Is::Moving, [1, 1])).into_iter().enumerate() {
            assert_eq!(moving.driver, Driver::Overview);
            let ends = [closed[i].stops[1].1, open[i].stops[1].1];
            assert_eq!(moving.stops, [(0, ends[0]), (1, ends[1])]);
            assert_ne!(ends[0].color, ends[1].color);
        }
    }

    #[test]
    fn a_window_of_another_workspace_takes_the_dots_along_as_the_overview_closes() {
        let there = dots(&pieces(false, Is::Closed, [2, 2]));
        let moving = dots(&pieces(false, Is::Moving, [2, 0]));
        assert!(there.iter().zip(&moving).all(|(there, moving)| there.stops[2].1 == moving.stops[0].1));
    }

    #[test]
    fn dots_of_one_ink_follow_the_workspaces_all_the_time() {
        let all = [Is::Closed, Is::Moving, Is::Open].map(|is| dots(&pieces(true, is, [0, 0])));
        assert!(all[0] == all[1] && all[1] == all[2]);
        assert!(all[0].iter().all(|dot| dot.driver == Driver::Workspace && dot.stops.len() == 3));
    }
}
