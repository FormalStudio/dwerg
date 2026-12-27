//! What the settings say of each display, as far as no mode is set for it: its scale, its place and which one is primary.

use dwerg_layout::{OutputId, Point, Rect};
use dwerg_settings::{Display, Place, Use, of_monitors};

use crate::{State, backend::OutputInfo};

/// The scales that `wp_fractional_scale` can tell of: so many to one.
pub(crate) const STEPS: f64 = 120.;

/// The point of a display that is where `at` is on another one.
pub(crate) fn same_place(at: Point, from: Rect, to: Rect) -> Point {
    let share = |at: f64, start: f64, length: f64| ((at - start) / length).clamp(0., 1.);
    let (x, y) = (share(at.x, from.x, from.width), share(at.y, from.y, from.height));
    Point::new(to.x + (x * to.width).min(to.width - 1.), to.y + (y * to.height).min(to.height - 1.))
}

impl State {
    /// What the settings say of a display.
    pub(super) fn said_of(&self, id: OutputId) -> Option<&Display> {
        self.outputs.records.get(*self.outputs.said.get(&id)?)
    }

    /// Finds what is said of each display.
    pub(crate) fn look_up_displays(&mut self) {
        let (ids, monitors): (Vec<_>, Vec<_>) = self.strips.monitors.clone().into_iter().unzip();
        self.outputs.records = [self.outputs.tried.as_slice(), &self.settings.display].concat();
        let of = ids.into_iter().zip(of_monitors(&self.outputs.records, &monitors));
        self.outputs.said = of.filter_map(|(id, at)| Some((id, at?))).collect();
    }

    /// Something else is said of displays.
    pub(super) fn displays_changed(&mut self) {
        self.look_up_displays();
        self.backend.set_displays(&self.outputs.records);
        // Those that get no other mode change now, and the others when they are lit again.
        self.settle_outputs(self.backend.outputs());
        if self.is_put_out() {
            self.give_up_lost();
        }
    }

    /// Notes which displays these are, and puts what the settings say in place of what suits them.
    pub(super) fn say_of(&mut self, all: &mut [OutputInfo]) {
        self.displays_come(all);
        for info in all {
            if let Some(scale) = self.said_of(info.id).and_then(|said| said.scale) {
                info.scale = (scale * STEPS).round() / STEPS;
            }
        }
    }

    /// Whether the settings have put out a display that is held, or have it mirror another one, so that nobody waits for it.
    pub(super) fn is_put_out(&self) -> bool {
        let (held, there): (Vec<_>, Vec<_>) =
            self.outputs.ids().into_iter().partition(|id| self.outputs.held.holds(*id));
        !there.is_empty()
            && held
                .into_iter()
                .any(|id| self.said_of(id).is_some_and(|said| matches!(said.r#use, Some(Use::Off | Use::Mirror))))
    }

    /// The first of the settings' primary displays that is there comes before all others, which makes it that.
    pub(super) fn primary_first(&self, order: &mut [OutputId]) {
        let said = self.outputs.records.iter().enumerate().filter(|(_, said)| said.primary == Some(true));
        let primary =
            said.filter_map(|(at, _)| order.iter().position(|id| self.outputs.said.get(id) == Some(&at))).next();
        if let Some(at) = primary {
            order[..=at].rotate_right(1);
        }
    }

    /// The primary display once all that are on their way are there.
    pub(crate) fn primary_to_be(&self) -> Option<OutputId> {
        let mut all = self.outputs.with_coming();
        self.outputs.held.sort_ids(&mut all);
        self.primary_first(&mut all);
        all.first().copied()
    }

    /// Puts these outputs where the settings have them, and those on their way to the right of them.
    pub(super) fn place_outputs(&mut self, order: &[OutputId]) {
        let size = |id: &OutputId| self.outputs.rect(*id).map(|rect| (rect.width, rect.height)).unwrap_or_default();
        let sizes: Vec<_> = order.iter().map(|id| (size(id), self.said_of(*id).and_then(|said| said.place))).collect();
        let mut rects = arrange(&sizes);
        let mut right = rects.iter().map(|rect| rect.x + rect.width).fold(0., f64::max);
        let coming: Vec<_> = self.outputs.with_coming().into_iter().filter(|id| !order.contains(id)).collect();
        for id in &coming {
            let (width, height) = size(id);
            rects.push(Rect::new(right, 0., width, height));
            right += width;
        }
        for (id, rect) in order.iter().chain(&coming).zip(rects) {
            let Some(entry) = self.outputs.entries.get_mut(id) else { continue };
            if (entry.rect.x, entry.rect.y) != (rect.x, rect.y) {
                (entry.rect.x, entry.rect.y) = (rect.x, rect.y);
                entry.output.change_current_state(None, None, None, Some((rect.x as i32, rect.y as i32).into()));
            }
        }
    }
}

/// Where displays of these sizes go, each with the place it was given. One without a place goes to the right of all others.
/// None covers another one, all touch, and the desktop begins at 0, 0. One whose place is not beside another one, for that
/// one is missing or has another size now, moves no further than it has to, and stays on its side of one that has grown.
fn arrange(displays: &[((f64, f64), Option<Place>)]) -> Vec<Rect> {
    let mut rects: Vec<Option<Rect>> = vec![None; displays.len()];
    let mut left: Vec<_> = displays
        .iter()
        .enumerate()
        .filter_map(|(at, ((width, height), place))| {
            place.map(|Place(x, y)| (at, Rect::new(x.into(), y.into(), *width, *height)))
        })
        .collect();
    while !left.is_empty() {
        let there: Vec<_> = rects.iter().flatten().copied().collect();
        let far = |rect: &Rect| there.iter().map(|other| gap(rect, other)).fold(f64::INFINITY, f64::min);
        // The nearest one first, so that a row closes up from one end to the other.
        let next = (0..left.len()).min_by(|a, b| far(&left[*a].1).total_cmp(&far(&left[*b].1))).unwrap_or_default();
        let (at, rect) = left.remove(next);
        rects[at] = Some(beside(&there, rect));
    }
    for (at, ((width, height), _)) in displays.iter().enumerate() {
        if rects[at].is_none() {
            let last = rects.iter().flatten().max_by(|a, b| (a.x + a.width).total_cmp(&(b.x + b.width)));
            let (x, y) = last.map_or((0., 0.), |last| (last.x + last.width, last.y));
            rects[at] = Some(Rect::new(x, y, *width, *height));
        }
    }
    let rects: Vec<_> = rects.into_iter().flatten().collect();
    let least = |side: fn(&Rect) -> f64| rects.iter().map(side).reduce(f64::min).unwrap_or_default();
    let (x, y) = (least(|rect| rect.x), least(|rect| rect.y));
    rects.into_iter().map(|rect| Rect { x: rect.x - x, y: rect.y - y, ..rect }).collect()
}

/// How far two rectangles are apart.
fn gap(a: &Rect, b: &Rect) -> f64 {
    let across = (b.x - a.x - a.width).max(a.x - b.x - b.width).max(0.);
    let down = (b.y - a.y - a.height).max(a.y - b.y - b.height).max(0.);
    across.hypot(down)
}

/// How long the part is that two lines have in common, or less than 0 if there is none.
fn common(a: f64, a_length: f64, b: f64, b_length: f64) -> f64 {
    (a + a_length).min(b + b_length) - a.max(b)
}

fn covers(a: &Rect, b: &Rect) -> bool {
    common(a.x, a.width, b.x, b.width) > 0. && common(a.y, a.height, b.y, b.height) > 0.
}

/// Whether the pointer can go from one to the other.
fn touches(a: &Rect, b: &Rect) -> bool {
    let (across, down) = (common(a.x, a.width, b.x, b.width), common(a.y, a.height, b.y, b.height));
    (across == 0. && down > 0.) || (down == 0. && across > 0.)
}

/// The place nearest to its own where a rectangle covers none of these and touches one.
fn beside(there: &[Rect], rect: Rect) -> Rect {
    let is_free = |rect: &Rect| !there.iter().any(|other| covers(rect, other));
    if there.is_empty() || (is_free(&rect) && there.iter().any(|other| touches(&rect, other))) {
        return rect;
    }
    // A quarter of the shorter side is enough to find the way from one to the other.
    let along = |at: f64, length: f64, other: f64, other_length: f64| {
        let least = (length.min(other_length) / 4.).ceil();
        at.clamp(other - length + least, other + other_length - least)
    };
    let sides = there.iter().flat_map(|other| {
        let x = along(rect.x, rect.width, other.x, other.width);
        let y = along(rect.y, rect.height, other.y, other.height);
        // Where the two begin says on which side it was put.
        let is_covered = covers(&rect, other);
        let was_beside = (rect.x - other.x).abs() >= (rect.y - other.y).abs();
        let (beside, below) = (is_covered && !was_beside, is_covered && was_beside);
        [
            (beside, other.x + other.width, y),
            (beside, other.x - rect.width, y),
            (below, x, other.y + other.height),
            (below, x, other.y - rect.height),
        ]
    });
    let moved = |to: &Rect| (to.x - rect.x).hypot(to.y - rect.y);
    let free = sides.map(|(is_other_side, x, y)| (is_other_side, Rect { x, y, ..rect })).filter(|(_, to)| is_free(to));
    let nearest = free.min_by(|a, b| a.0.cmp(&b.0).then(moved(&a.1).total_cmp(&moved(&b.1))));
    nearest.map_or(rect, |(_, to)| to)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]
mod tests {
    use super::*;

    const HD: (f64, f64) = (1920., 1080.);

    type Given = ((f64, f64), Option<(i32, i32)>);

    fn places(displays: &[Given]) -> Vec<(f64, f64)> {
        let displays: Vec<_> = displays.iter().map(|(size, at)| (*size, at.map(|(x, y)| Place(x, y)))).collect();
        arrange(&displays).iter().map(|rect| (rect.x, rect.y)).collect()
    }

    #[test]
    fn those_without_a_place_are_a_row() {
        assert_eq!(places(&[(HD, None), ((1280., 800.), None), (HD, None)]), [(0., 0.), (1920., 0.), (3200., 0.)]);
        assert_eq!(places(&[]), []);
    }

    #[test]
    fn each_is_where_it_was_put_and_the_desktop_begins_at_nothing() {
        assert_eq!(places(&[(HD, Some((0, 0))), (HD, Some((-1920, 200)))]), [(1920., 0.), (0., 200.)]);
        assert_eq!(places(&[(HD, Some((0, 0))), (HD, Some((300, -1080)))]), [(0., 1080.), (300., 0.)]);
        // The new one is to the right of all, and beside the one it touches there.
        assert_eq!(places(&[(HD, None), (HD, Some((0, 0))), (HD, Some((1920, 500)))])[0], (3840., 500.));
    }

    #[test]
    fn the_others_close_up_when_one_is_missing() {
        let row = [(HD, Some((0, 0))), (HD, Some((1920, 0))), (HD, Some((3840, 100)))];
        assert_eq!(places(&row), [(0., 0.), (1920., 0.), (3840., 100.)]);
        assert_eq!(places(&[row[0], row[2]]), [(0., 0.), (1920., 100.)]);
        assert_eq!(places(&row[1..]), [(0., 0.), (1920., 100.)]);
        let column = [(HD, Some((0, 0))), (HD, Some((0, 2160)))];
        assert_eq!(places(&column), [(0., 0.), (0., 1080.)]);
        // It is smaller than it was, and the one beside it follows.
        assert_eq!(places(&[((960., 540.), Some((0, 0))), (HD, Some((1920, 0)))]), [(0., 0.), (960., 0.)]);
        // It is larger now, and the one beside it gives way.
        assert_eq!(places(&[((3840., 2160.), Some((0, 0))), (HD, Some((1920, 0)))])[1], (3840., 0.));
        assert_eq!(places(&[((3840., 2160.), Some((0, 0))), (HD, Some((0, 1080)))])[1], (0., 2160.));
    }

    #[test]
    fn any_places_at_all_are_beside_each_other() {
        let mut random = 7_u64;
        let mut below = |most: u64| {
            random = random.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (random >> 33) % most
        };
        for row in 0..20_000 {
            let displays: Vec<_> = (0..1 + below(5))
                .map(|_| {
                    let size = [HD, (1280., 800.), (2560., 1440.), (800., 1280.), (1707., 960.)][below(5) as usize];
                    let mut at = || below(60) as i32 * 160 - 4800;
                    let place = (at(), at());
                    (size, (below(4) > 0).then_some(Place(place.0, place.1)))
                })
                .collect();
            let rects = arrange(&displays);
            let mut reached = vec![0];
            while let Some(next) = (0..rects.len())
                .find(|at| !reached.contains(at) && reached.iter().any(|other| touches(&rects[*at], &rects[*other])))
            {
                reached.push(next);
            }
            let covered = (0..rects.len()).any(|a| (0..a).any(|b| covers(&rects[a], &rects[b])));
            assert!(reached.len() == rects.len() && !covered, "row {row}: {displays:?} are at {rects:?}");
            let begins = |side: fn(&Rect) -> f64| rects.iter().map(side).reduce(f64::min).unwrap();
            assert_eq!((begins(|rect| rect.x), begins(|rect| rect.y)), (0., 0.), "row {row}");
            assert!(rects.iter().all(|rect| rect.x.fract() == 0. && rect.y.fract() == 0.), "row {row}: {rects:?}");
        }
    }
}
