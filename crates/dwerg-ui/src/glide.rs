//! Things in a row that go to their new places when the row changes.

use std::{collections::HashMap, hash::Hash};

use nd_gesture::SpringMotion;
use nd_gpui::gpui::{Pixels, px};

use crate::spring::MOVE;

/// A length for each thing, which follows what it should be with the spring `MOVE`.
#[derive(Debug)]
pub struct Glide<K> {
    motions: HashMap<K, SpringMotion>,
}

impl<K> Default for Glide<K> {
    fn default() -> Self {
        Self { motions: HashMap::new() }
    }
}

impl<K: Eq + Hash> Glide<K> {
    /// What the length is at `now` on its way to `to`. A thing that was not there before begins at its place, and without
    /// a time all do.
    pub fn sample(&mut self, thing: K, to: Pixels, now: Option<f64>) -> Pixels {
        let Some(now) = now else {
            self.motions.remove(&thing);
            return to;
        };
        let target = f64::from(to);
        let motion = self.motions.entry(thing).or_insert_with(|| MOVE.start(target, target, 0., now));
        if motion.target() != target {
            let (at, speed) = motion.sample(now);
            *motion = MOVE.start(at, target, speed, now);
        }
        if motion.settled(now) { to } else { px(motion.sample(now).0 as f32) }
    }

    /// Whether anything is on its way.
    pub fn moving(&self, now: f64) -> bool {
        self.motions.values().any(|motion| !motion.settled(now))
    }

    /// Forgets the things that are not in the row any more.
    pub fn keep(&mut self, there: impl Fn(&K) -> bool) {
        self.motions.retain(|thing, _| there(thing));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_thing_that_turns_round_goes_on_from_where_it_is() {
        let mut glide = Glide::default();
        assert_eq!(glide.sample("a", px(10.), Some(0.)), px(10.));
        assert!(!glide.moving(0.));
        assert_eq!(glide.sample("a", px(110.), Some(1.)), px(10.));
        let step = 0.001;
        let places: Vec<_> = (1..=60).map(|i| glide.sample("a", px(110.), Some(1. + step * f64::from(i)))).collect();
        let before = places[59] - places[58];
        assert!(places.is_sorted() && places[59] < px(110.));
        let back: Vec<_> = (61..=900).map(|i| glide.sample("a", px(10.), Some(1. + step * f64::from(i)))).collect();
        let after = back[1] - back[0];
        assert!(back[0] > places[59], "it goes on for a moment");
        assert!((before - after).abs() < before * 0.2, "{before} and then {after}");
        assert_eq!(back.last(), Some(&px(10.)));
        assert!(!glide.moving(2.));
    }

    #[test]
    fn without_a_time_everything_is_in_its_place() {
        let mut glide = Glide::default();
        glide.sample("a", px(10.), Some(0.));
        assert_eq!(glide.sample("a", px(50.), None), px(50.));
        assert_eq!(glide.sample("a", px(50.), Some(0.1)), px(50.));
        glide.sample("a", px(90.), Some(0.1));
        glide.keep(|_| false);
        assert!(!glide.moving(0.1));
    }
}
