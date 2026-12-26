//! The displays as X11 has them. One size of text holds for all of them there, so windows are drawn for the largest scale,
//! and a display with another one is there twice: once as large as it is for these windows, and once at its own pixels for
//! games. `docs/ARCHITECTURE.md`, "Sizes in X11".

use dwerg_layout::{OutputId, Point, Rect, Size};
use smithay::utils::{Logical, Rectangle};

/// The end of the coordinates of X11.
const END: f64 = i16::MAX as f64;

/// A display of the desktop.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Display {
    pub id: OutputId,
    /// Where it is on the desktop.
    pub rect: Rect,
    /// In its own pixels.
    pub size: (i32, i32),
    pub scale: f64,
    /// In thousandths of a hertz.
    pub refresh: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Holds {
    Windows,
    Games,
}

/// A display as X11 has it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Screen {
    pub of: OutputId,
    pub holds: Holds,
    pub rect: Rectangle<i32, Logical>,
}

/// All of them.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Screens {
    /// Points of X11 for each of the desktop's.
    pub scale: f64,
    /// Where the corner of the desktop is in X11.
    origin: Point,
    pub displays: Vec<Display>,
    pub all: Vec<Screen>,
}

/// A length or a coordinate of the X11 protocol, which has 16 bits for it.
fn whole(value: f64) -> i32 {
    value.round().clamp(i16::MIN.into(), END) as i32
}

fn is_same(one: f64, other: f64) -> bool {
    (one - other).abs() < 1e-6
}

/// The least and the most of all of them on one side.
fn span(displays: &[Display], of: impl Fn(&Rect) -> (f64, f64)) -> (f64, f64) {
    let ends = displays.iter().map(|display| of(&display.rect));
    ends.reduce(|(from, to), (start, end)| (from.min(start), to.max(end))).unwrap_or_default()
}

impl Screens {
    /// The scale that suits these displays: the largest, or less where X11 has no coordinates for it.
    pub fn scale_for(displays: &[Display]) -> f64 {
        let largest = displays.iter().map(|display| display.scale).fold(1., f64::max);
        let (left, right) = span(displays, |rect| (rect.x, rect.x + rect.width));
        let (top, bottom) = span(displays, |rect| (rect.y, rect.y + rect.height));
        // With a lower scale every display can need a place in the row for games.
        let row = displays.iter().map(|display| f64::from(display.size.1)).fold(0., f64::max);
        largest.min((END - 1.) / (right - left).max(1.)).min((END - row - 1.) / (bottom - top).max(1.))
    }

    /// Arranges the displays, the primary one first, for windows of this scale.
    pub fn new(displays: Vec<Display>, scale: f64) -> Self {
        let has_games = |display: &Display| !is_same(display.scale, scale);
        let (left, _) = span(&displays, |rect| (rect.x, rect.x + rect.width));
        let (top, bottom) = span(&displays, |rect| (rect.y, rect.y + rect.height));
        let height = displays.iter().filter(|display| has_games(display)).map(|display| display.size.1).max();
        // A point of a program that knows no display is where the primary one is.
        let above = displays.first().is_some_and(has_games);
        let from = if above { f64::from(height.unwrap_or(0)) } else { 0. };
        let origin = Point::new((-left * scale).round(), (from - top * scale).round());
        let mut screens = Self { scale, origin, displays, all: Vec::new() };
        let row = if above { 0 } else { whole(origin.y + bottom * scale) };
        let mut along = 0;
        for display in &screens.displays {
            let mut rect = screens.scaled(display.rect);
            if has_games(display) {
                // Where the row reaches the end of X11 there is none, and a game has the size of windows.
                if f64::from(along + display.size.0) <= END {
                    let games = Rectangle::new((along, row).into(), display.size.into());
                    along += display.size.0;
                    screens.all.push(Screen { of: display.id, holds: Holds::Games, rect: games });
                }
            } else {
                rect.size = display.size.into();
            }
            screens.all.push(Screen { of: display.id, holds: Holds::Windows, rect });
        }
        screens
    }

    fn scaled(&self, rect: Rect) -> Rectangle<i32, Logical> {
        let at = (whole(rect.x * self.scale + self.origin.x), whole(rect.y * self.scale + self.origin.y));
        let size = (whole(rect.width * self.scale).max(1), whole(rect.height * self.scale).max(1));
        Rectangle::new(at.into(), size.into())
    }

    pub fn screen(&self, of: OutputId, holds: Holds) -> Option<&Screen> {
        self.all.iter().find(|screen| screen.of == of && screen.holds == holds)
    }

    /// The one that X11 has as the primary.
    pub fn primary(&self) -> Option<&Screen> {
        let id = self.displays.first()?.id;
        self.screen(id, Holds::Games).or_else(|| self.screen(id, Holds::Windows))
    }

    pub fn display(&self, id: OutputId) -> Option<&Display> {
        self.displays.iter().find(|display| display.id == id)
    }

    /// The place of a window of the desktop. The size of a display in points is rounded, so one that covers it is as large as
    /// that is here.
    pub fn to_x11(&self, rect: Rect) -> Rectangle<i32, Logical> {
        let covered = self.displays.iter().find(|display| display.rect == rect);
        let covered = covered.and_then(|display| self.screen(display.id, Holds::Windows));
        covered.map_or_else(|| self.scaled(rect), |screen| screen.rect)
    }

    /// The place of a window that fills a display, and the points of X11 for each of the desktop's there: where games are.
    pub fn to_games(&self, rect: Rect) -> Option<(OutputId, Rectangle<i32, Logical>, f64)> {
        let display = self.displays.iter().find(|display| display.rect == rect)?;
        Some((display.id, self.screen(display.id, Holds::Games)?.rect, display.scale))
    }

    /// The display that a window is as large as and lies on. Some games have a row or a column more.
    pub fn covered_by(&self, rect: Rectangle<i32, Logical>) -> Option<OutputId> {
        let covers = |Screen { rect: screen, .. }: &&Screen| {
            // Sizes of Smithay that are subtracted from each other end at zero.
            let (wider, higher) = (rect.size.w - screen.size.w, rect.size.h - screen.size.h);
            rect.loc == screen.loc && (0..=1).contains(&wider) && (0..=1).contains(&higher)
        };
        self.all.iter().find(covers).map(|screen| screen.of)
    }

    /// A part of a display, where windows are and where games are. The first one is that of the output that X11 has for it.
    pub fn parts(&self, id: OutputId, part: Rect) -> Vec<Rectangle<i32, Logical>> {
        let games = self.screen(id, Holds::Games).zip(self.display(id)).map(|(screen, display)| {
            let Rect { x, y, width, height } = part;
            let [x, y, width, height] =
                [x - display.rect.x, y - display.rect.y, width, height].map(|side| whole(side * display.scale));
            if part == display.rect {
                screen.rect
            } else {
                Rectangle::new((screen.rect.loc.x + x, screen.rect.loc.y + y).into(), (width, height).into())
            }
        });
        games.into_iter().chain([self.to_x11(part)]).collect()
    }

    /// The other way.
    pub fn to_desktop(&self, rect: Rectangle<i32, Logical>) -> Rect {
        let covered = self.all.iter().find(|screen| screen.rect == rect).and_then(|screen| self.display(screen.of));
        if let Some(display) = covered {
            return display.rect;
        }
        let [x, y, width, height] = [rect.loc.x, rect.loc.y, rect.size.w, rect.size.h].map(f64::from);
        let scale = self.scale;
        Rect::new((x - self.origin.x) / scale, (y - self.origin.y) / scale, width / scale, height / scale)
    }

    /// The display in whose output for games most of a rectangle is, with that output.
    pub fn games_at(&self, rect: Rectangle<i32, Logical>) -> Option<(&Display, &Screen)> {
        let shared = |screen: &&Screen| {
            let part = screen.rect.intersection(rect).map_or(0, |part| i64::from(part.size.w) * i64::from(part.size.h));
            (part > 0).then_some(part)
        };
        let most = self.all.iter().filter(|screen| shared(screen).is_some()).max_by_key(shared)?;
        Some((self.display(most.of).filter(|_| most.holds == Holds::Games)?, most))
    }

    /// The place on the desktop of what is drawn there one to one, as a game is and its menu.
    pub fn games_to_desktop(&self, (display, screen): (&Display, &Screen), rect: Rectangle<i32, Logical>) -> Rect {
        if rect == screen.rect {
            return display.rect;
        }
        let [x, y, width, height] =
            [rect.loc.x - screen.rect.loc.x, rect.loc.y - screen.rect.loc.y, rect.size.w, rect.size.h]
                .map(|side| f64::from(side) / display.scale);
        Rect::new(display.rect.x + x, display.rect.y + y, width, height)
    }

    /// The place on the desktop of what puts itself there and is drawn as large as windows are, like a toast. It keeps its
    /// distance to the edges that it is near to.
    pub fn edges_to_desktop(&self, (display, screen): (&Display, &Screen), rect: Rectangle<i32, Logical>) -> Rect {
        let size = Size::new(f64::from(rect.size.w) / self.scale, f64::from(rect.size.h) / self.scale);
        let at = rect.loc - screen.rect.loc;
        let x = near_edges(at.x, rect.size.w, display.size.0, display.rect.width - size.width, self.scale);
        let y = near_edges(at.y, rect.size.h, display.size.1, display.rect.height - size.height, self.scale);
        Rect::new(display.rect.x + x, display.rect.y + y, size.width, size.height)
    }
}

/// How much of the way between two edges is near to one of them.
const NEAR: f64 = 0.4;

/// How far from an edge of the desktop something is that is this far from it in X11. `free` is how far it can go on the
/// desktop. Near to both edges the way is shorter by the scale, and between them it is stretched.
fn near_edges(at: i32, length: i32, whole: i32, free: f64, scale: f64) -> f64 {
    let (at, way) = (f64::from(at), f64::from(whole - length));
    let near = NEAR * way;
    if way <= 0. {
        return at / scale;
    }
    if free < 2. * near / scale {
        return at * free / way;
    }
    if at <= near {
        at / scale
    } else if at >= way - near {
        free - (way - at) / scale
    } else {
        near / scale + (at - near) / (way - 2. * near) * (free - 2. * near / scale)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn display(id: u32, x: f64, size: (i32, i32), scale: f64) -> Display {
        let logical = |pixels: i32| (f64::from(pixels) / scale).round();
        Display {
            id: OutputId::new(id).unwrap(),
            rect: Rect::new(x, 0., logical(size.0), logical(size.1)),
            size,
            scale,
            refresh: 60_000,
        }
    }

    fn arranged(displays: Vec<Display>) -> Screens {
        let scale = Screens::scale_for(&displays);
        Screens::new(displays, scale)
    }

    fn rect(x: i32, y: i32, width: i32, height: i32) -> Rectangle<i32, Logical> {
        Rectangle::new((x, y).into(), (width, height).into())
    }

    fn places(screens: &Screens) -> Vec<(u32, Holds, Rectangle<i32, Logical>)> {
        screens.all.iter().map(|screen| (screen.of.raw(), screen.holds, screen.rect)).collect()
    }

    #[test]
    fn displays_of_one_scale_are_there_once_at_their_pixels() {
        let screens = arranged(vec![display(1, 0., (2560, 1600), 1.5), display(2, 1707., (1920, 1080), 1.5)]);
        let all = [(1, Holds::Windows, rect(0, 0, 2560, 1600)), (2, Holds::Windows, rect(2561, 0, 1920, 1080))];
        assert_eq!(places(&screens), all);
        assert_eq!(screens.to_x11(Rect::new(0., 0., 1707., 1067.)), rect(0, 0, 2560, 1600));
        assert_eq!(screens.to_desktop(rect(0, 0, 2560, 1600)), Rect::new(0., 0., 1707., 1067.));
    }

    #[test]
    fn a_display_of_a_smaller_scale_is_there_twice() {
        let (large, small) = (display(1, 0., (3840, 2160), 2.), display(2, 1920., (2560, 1440), 1.));
        let screens = arranged(vec![large, small]);
        let (windows, games) = (Holds::Windows, Holds::Games);
        let all = [
            (1, windows, rect(0, 0, 3840, 2160)),
            (2, games, rect(0, 2880, 2560, 1440)),
            (2, windows, rect(3840, 0, 5120, 2880)),
        ];
        assert_eq!(places(&screens), all, "the row is below, since the primary one has none");
        assert_eq!(screens.primary().unwrap().rect, rect(0, 0, 3840, 2160));

        let screens = arranged(vec![small, large]);
        let all = [
            (2, games, rect(0, 0, 2560, 1440)),
            (2, windows, rect(3840, 1440, 5120, 2880)),
            (1, windows, rect(0, 1440, 3840, 2160)),
        ];
        assert_eq!(places(&screens), all);
        assert_eq!(screens.primary().unwrap().rect, rect(0, 0, 2560, 1440));
    }

    #[test]
    fn a_window_covers_a_display_with_its_size_alone() {
        let screens = arranged(vec![display(1, 0., (800, 600), 1.)]);
        let covers = [(0, 800, 600), (0, 801, 601), (0, 802, 600), (0, 200, 100), (0, 799, 600), (1, 800, 600)]
            .map(|(x, width, height)| screens.covered_by(rect(x, 0, width, height)).is_some());
        assert_eq!(covers, [true, true, false, false, false, false]);
    }

    #[test]
    fn places_go_there_and_back() {
        for scales in [(1., 2.), (1.25, 1.), (1., 1.25), (2., 1.)] {
            let first = display(1, -300., (2560, 1440), scales.0);
            let screens = arranged(vec![first, display(2, first.rect.width - 300., (3840, 2160), scales.1)]);
            for at in [rect(0, 0, 400, 300), rect(701, 1801, 333, 77), rect(2999, 1500, 5, 5)] {
                assert_eq!(screens.to_x11(screens.to_desktop(at)), at);
            }
            for display in &screens.displays {
                assert_eq!(screens.to_desktop(screens.to_x11(display.rect)), display.rect);
            }
        }
    }

    #[test]
    fn the_scale_is_lowered_where_x11_ends() {
        let displays: Vec<_> = (0..4).map(|i| display(i + 1, f64::from(i) * 2560., (7680, 4320), 3.)).collect();
        assert_eq!(arranged(displays.clone()).scale, 3.);
        let mut more = displays;
        more.push(display(9, 10240., (2560, 1440), 1.));
        let screens = arranged(more);
        assert!(screens.scale < 3. && screens.scale > 2.);
        for screen in &screens.all {
            let end = screen.rect.loc + screen.rect.size;
            assert!(end.x <= 32767 && end.y <= 32767, "{screen:?}");
        }
        let one = |screen: &Screen| screens.all.iter().filter(|other| other.rect.overlaps(screen.rect)).count();
        assert!(screens.all.iter().all(|screen| one(screen) == 1), "{:?}", screens.all);
    }

    #[test]
    fn a_toast_keeps_its_corner_and_nothing_jumps() {
        let small = display(1, 0., (2560, 1440), 1.);
        let screens = arranged(vec![small, display(2, 2560., (3840, 2160), 2.)]);
        let there = screens.games_at(rect(0, 0, 10, 10)).unwrap();
        let toast = |x, y| screens.edges_to_desktop(there, rect(x, y, 400, 200));
        assert_eq!(toast(20, 20), Rect::new(10., 10., 200., 100.));
        assert_eq!(toast(2560 - 400 - 20, 1440 - 200 - 20), Rect::new(2560. - 210., 1440. - 110., 200., 100.));
        let mut before = toast(-1, 0).x;
        for x in 0..=2160 {
            let now = toast(x, 0).x;
            assert!(now > before && now - before < 6., "{before} to {now} at {x}");
            before = now;
        }
        assert_eq!(screens.games_to_desktop(there, rect(20, 20, 400, 200)), Rect::new(20., 20., 400., 200.));
        assert!(screens.games_at(rect(2600, 1500, 10, 10)).is_none(), "an output for windows");
    }
}
