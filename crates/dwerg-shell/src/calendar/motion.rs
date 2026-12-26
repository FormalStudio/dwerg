//! What the list does between two states of it. Everything goes on from where it is, also when it turns round.

use dwerg_ui::{
    glide::Glide,
    gpui::{Pixels, px},
};

use super::list::{Spot, Thing};

/// Those that leave together go one after the other, in seconds.
const STEP: f64 = 0.05;
/// A share is a length of as many pixels, so that one spring is good for both.
const WHOLE: f32 = 100.;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Length {
    Top,
    Inset,
    High,
    Depth,
    Dim,
    Seen,
}

/// Something that the list shows, or still shows a bit of.
struct There {
    thing: Thing,
    spot: Spot,
    /// When it goes, for one that is not in the list any more.
    leaves: Option<f64>,
}

/// Where everything is on its way.
#[derive(Default)]
pub struct Motion {
    glide: Glide<(Thing, Length)>,
    there: Vec<There>,
}

impl Motion {
    /// Where everything is at `now` on its way to `to`. What has left comes last, since the first is over the rest. Without
    /// a time everything is where it belongs.
    pub fn go(&mut self, to: &[(Thing, Spot)], now: Option<f64>) -> Vec<(Thing, Spot)> {
        let is_in = |thing: &Thing| to.iter().any(|(other, _)| other == thing);
        let before = std::mem::take(&mut self.there);
        let Some(now) = now else {
            self.glide.keep(|_| false);
            self.there = to.iter().map(|(thing, spot)| There::new(thing, *spot)).collect();
            return to.to_vec();
        };
        for (thing, _) in to.iter().filter(|(thing, _)| before.iter().all(|there| there.thing != *thing)) {
            self.glide.sample((thing.clone(), Length::Seen), px(0.), Some(now));
        }
        let mut shown = Vec::new();
        for (thing, spot) in to {
            shown.push((thing.clone(), self.sample(thing, *spot, now)));
            self.there.push(There::new(thing, *spot));
        }
        let mut after = now;
        for mut there in before.into_iter().filter(|there| !is_in(&there.thing)) {
            if there.leaves.is_none() {
                // One that nothing has moved yet has to begin where it is.
                self.sample(&there.thing, there.spot, now);
            }
            let leaves = *there.leaves.get_or_insert_with(|| {
                let leaves = after;
                after += if there.spot.seen > 0. { STEP } else { 0. };
                leaves
            });
            let to = Spot { seen: if leaves <= now { 0. } else { there.spot.seen }, ..there.spot };
            let spot = self.sample(&there.thing, to, now);
            if spot.seen > 0. {
                shown.push((there.thing.clone(), spot));
                self.there.push(there);
            }
        }
        let there = &self.there;
        self.glide.keep(|(thing, _)| there.iter().any(|there| there.thing == *thing));
        shown
    }

    fn sample(&mut self, thing: &Thing, to: Spot, now: f64) -> Spot {
        let mut length = |length, to: Pixels| self.glide.sample((thing.clone(), length), to, Some(now));
        let (top, inset, high) =
            (length(Length::Top, to.top), length(Length::Inset, to.inset), length(Length::High, to.high));
        let mut share = |of, to: f32| length(of, px(to * WHOLE)).as_f32() / WHOLE;
        let (depth, dim, seen) =
            (share(Length::Depth, to.depth), share(Length::Dim, to.dim), share(Length::Seen, to.seen));
        Spot { top, inset, high, depth: depth.max(0.), dim: dim.clamp(0., 1.), seen: seen.clamp(0., 1.) }
    }

    /// Whether anything is on its way.
    pub fn is_moving(&self, now: f64) -> bool {
        self.is_leaving() || self.glide.moving(now)
    }

    /// Whether anything that has left can still be seen.
    pub fn is_leaving(&self) -> bool {
        self.there.iter().any(|there| there.leaves.is_some())
    }

    /// Whether there is anything to be seen of it.
    pub fn has(&self, thing: &Thing) -> bool {
        self.there.iter().any(|there| there.thing == *thing)
    }
}

impl There {
    fn new(thing: &Thing, spot: Spot) -> Self {
        Self { thing: thing.clone(), spot, leaves: None }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(top: f32) -> Spot {
        Spot { top: px(top), inset: px(0.), high: px(100.), depth: 0., dim: 0., seen: 1. }
    }

    fn list(tops: &[(u64, f32)]) -> Vec<(Thing, Spot)> {
        tops.iter().map(|(card, top)| (Thing::Card(*card), at(*top))).collect()
    }

    fn of(all: &[(Thing, Spot)], card: u64) -> Option<Spot> {
        all.iter().find(|(thing, _)| *thing == Thing::Card(card)).map(|(_, spot)| *spot)
    }

    #[test]
    fn what_leaves_fades_and_the_rest_closes_up() {
        let mut motion = Motion::default();
        let (both, one) = (list(&[(1, 0.), (2, 112.)]), list(&[(2, 0.)]));
        assert_eq!(motion.go(&both, None), both);
        assert_eq!(motion.go(&both, Some(1.)), both);
        assert!(!motion.is_moving(1.));
        motion.go(&one, Some(1.));
        let half = motion.go(&one, Some(1.08));
        let (left, stays) = (of(&half, 1).unwrap(), of(&half, 2).unwrap());
        assert!(left.seen > 0. && left.seen < 1. && left.top == px(0.), "{left:?}");
        assert!(stays.top > px(0.) && stays.top < px(112.) && stays.seen == 1., "{stays:?}");
        assert_eq!(half[1].0, Thing::Card(1), "it is under the rest");
        assert_eq!(motion.go(&one, Some(3.)), one);
        assert!(!motion.is_moving(3.) && !motion.has(&Thing::Card(1)));
    }

    #[test]
    fn what_comes_back_goes_on_from_where_it_is() {
        let mut motion = Motion::default();
        let (both, one) = (list(&[(1, 0.), (2, 112.)]), list(&[(2, 0.)]));
        motion.go(&both, None);
        motion.go(&both, Some(1.));
        motion.go(&one, Some(1.));
        let out = motion.go(&one, Some(1.08));
        let back = motion.go(&both, Some(1.081));
        for card in [1, 2] {
            let (out, back) = (of(&out, card).unwrap(), of(&back, card).unwrap());
            assert!((out.seen - back.seen).abs() < 0.03 && (out.top - back.top).abs() < px(3.), "{out:?} {back:?}");
        }
        assert_eq!(motion.go(&both, Some(3.)), both);
    }

    #[test]
    fn what_is_new_comes_up_in_its_place() {
        let mut motion = Motion::default();
        motion.go(&[], Some(1.));
        let new = motion.go(&list(&[(1, 50.)]), Some(1.));
        assert_eq!(new, [(Thing::Card(1), Spot { seen: 0., ..at(50.) })]);
        assert!(motion.is_moving(1.));
    }

    #[test]
    fn all_of_them_go_one_after_the_other() {
        let mut motion = Motion::default();
        motion.go(&list(&[(1, 0.), (2, 112.), (3, 224.)]), None);
        motion.go(&[], Some(1.));
        for frame in 1..13 {
            motion.go(&[], Some(1. + 0.01 * f64::from(frame)));
        }
        let seen: Vec<_> = motion.go(&[], Some(1.13)).iter().map(|(_, spot)| spot.seen).collect();
        assert!(seen.len() == 3 && seen[0] < seen[1] && seen[1] < seen[2], "{seen:?}");
        assert_eq!(motion.go(&[], Some(4.)), []);
        assert!(!motion.is_moving(4.));
    }
}
