//! A number of a node that follows the overview and the switch between workspaces, and that can be sent elsewhere on the
//! way.

use dwerg_anim::{Motion, Release, Sample, Spring, Time};
use dwerg_scene::{ProgressId, Value};

/// What a number is in one view.
#[derive(Clone, Debug, PartialEq)]
pub enum Aim {
    /// The same whichever workspace is in front.
    Fixed(f64),
    /// One value for each place of the switch, the first of them for the place before the first workspace.
    Row(Vec<f64>),
}

impl Aim {
    /// For each place of the switch between this many workspaces, and for one more at either end, where a finger can pull.
    pub fn row(count: usize, of: impl Fn(f64) -> f64) -> Self {
        Self::Row((0..count + 2).map(|place| of(place as f64 - 1.)).collect())
    }

    pub fn at(&self, switch: Sample) -> Sample {
        let row = match self {
            Self::Fixed(value) => return Sample { value: *value, speed: 0. },
            Self::Row(row) => row,
        };
        let place = (switch.value + 1.).max(0.);
        let below = if switch.speed < 0. { (place.ceil() - 1.).max(0.) } else { place.floor() };
        let from = row.get(below as usize).or(row.last()).copied().unwrap_or_default();
        let step = row.get(below as usize + 1).map_or(0., |to| to - from);
        Sample { value: from + step * (place - below), speed: step * switch.speed }
    }

    /// The motion at each place, when what is left of the way is the same at all of them.
    fn stops(&self, left: Motion) -> Vec<(f64, Motion)> {
        match self {
            Self::Fixed(value) => vec![(0., shifted(left, *value))],
            Self::Row(row) => row.iter().enumerate().map(|(i, at)| (i as f64 - 1., shifted(left, *at))).collect(),
        }
    }
}

/// A number with what it is in each view, or on the desktop only.
#[derive(Clone, Debug)]
pub struct Number {
    aims: Vec<Aim>,
    /// How far it still is from that in each of them, on its way to nothing.
    left: Vec<Motion>,
}

/// So little that nobody sees it, in pixels, or in thousandths of a scale.
const NOTHING: f64 = 1e-6;

impl Number {
    pub fn new(aims: Vec<Aim>) -> Self {
        Self { left: vec![Motion::at(0.); aims.len()], aims }
    }

    /// What it is in a view with the switch where that is now.
    pub fn at(&self, view: usize, switch: Sample, now: Time) -> Option<Sample> {
        let (aim, left) = (self.aims.get(view)?.at(switch), self.left.get(view)?.sample(now));
        Some(Sample { value: aim.value + left.value, speed: aim.speed + left.speed })
    }

    /// What is to be reached in a view, without the way that is left.
    pub fn aim(&self, view: usize) -> Option<&Aim> {
        self.aims.get(view)
    }

    /// On the desktop it stays what it is at the first or the last workspace when a finger pulls the switch past that.
    pub fn held_at_ends(&self, first: bool, last: bool) -> Self {
        let mut held = self.clone();
        if let Some(Aim::Row(row)) = held.aims.first_mut() {
            let end = row.len() - 1;
            if first {
                row[0] = row[1];
            }
            if last {
                row[end] = row[end - 1];
            }
        }
        held
    }

    /// Whether nothing is left of its way.
    pub fn is_settled(&self, time: Time) -> bool {
        self.left.iter().all(|left| left.is_settled(time))
    }

    /// Goes on from what it `was` in each view, with that speed, to other aims.
    pub fn glide(aims: Vec<Aim>, was: impl Fn(usize) -> Option<Sample>, switch: Sample, now: Time) -> Self {
        let left = aims.iter().enumerate().map(|(view, aim)| {
            let to = aim.at(switch);
            was(view).map_or(Motion::at(0.), |was| fading(now, was.value - to.value, was.speed - to.speed))
        });
        Self { left: left.collect(), aims }
    }

    /// This and a share of another one. Springs of one kind add up to a spring of that kind.
    pub fn plus(&self, other: &Self, share: f64, now: Time) -> Self {
        let sum = |a: &Aim, b: &Aim| match (a, b) {
            (Aim::Fixed(a), Aim::Fixed(b)) => Aim::Fixed(a + share * b),
            (Aim::Row(a), Aim::Fixed(b)) => Aim::Row(a.iter().map(|a| a + share * b).collect()),
            (Aim::Fixed(a), Aim::Row(b)) => Aim::Row(b.iter().map(|b| a + share * b).collect()),
            (Aim::Row(a), Aim::Row(b)) => Aim::Row(a.iter().zip(b).map(|(a, b)| a + share * b).collect()),
        };
        let left = self.left.iter().zip(&other.left).map(|(a, b)| {
            let (a, b) = (a.sample(now), b.sample(now));
            fading(now, a.value + share * b.value, a.speed + share * b.speed)
        });
        Self { left: left.collect(), aims: self.aims.iter().zip(&other.aims).map(|(a, b)| sum(a, b)).collect() }
    }

    /// For a node, with the progresses of the overview and of the switch.
    pub fn value(&self, overview: ProgressId, switch: ProgressId) -> Value {
        let views = self.aims.iter().zip(&self.left);
        let fixed: Vec<_> = views
            .clone()
            .map_while(|(aim, left)| if let Aim::Fixed(value) = aim { Some(shifted(*left, *value)) } else { None })
            .collect();
        match (&fixed[..], &self.aims[..]) {
            ([first, rest @ ..], aims) if fixed.len() == aims.len() => {
                if rest.iter().all(|other| other == first) {
                    return Value::Own(*first);
                }
                let stops = fixed.iter().enumerate().map(|(view, motion)| (view as f64, *motion)).collect();
                Value::Shared { progress: overview, stops }
            }
            (_, [aim]) => Value::Shared { progress: switch, stops: aim.stops(self.left[0]) },
            _ => {
                let stops = views.enumerate().map(|(view, (aim, left))| (view as f64, aim.stops(*left))).collect();
                Value::Nested { progress: overview, inner: switch, stops }
            }
        }
    }
}

fn shifted(mut motion: Motion, by: f64) -> Motion {
    motion.shift(by);
    motion
}

fn fading(now: Time, value: f64, speed: f64) -> Motion {
    let mut motion = Motion::at(value);
    if value.abs() < NOTHING && speed.abs() < NOTHING {
        return Motion::at(0.);
    }
    motion.release(now, Release { target: 0., speed, spring: Spring::MOVE });
    motion
}
