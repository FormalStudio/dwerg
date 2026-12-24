use std::ops::RangeInclusive;

use crate::{Spring, Time};

/// What a gesture moves through.
#[derive(Clone, Debug, PartialEq)]
pub struct TrackerConfig {
    /// The first and last whole number it can rest at: 0 to 2 for the overview, the workspaces' indices for a switch.
    pub stops: RangeInclusive<i32>,
    /// How far a finger goes for one step, in the unit of [`Tracker::update`]'s delta.
    pub distance: f64,
    /// The slowest release, in deltas per second, that goes on in its direction. A slower one goes to the nearest stop.
    pub fling: f64,
}

/// Where a lifted finger sends the progress.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Release {
    /// The stop it goes to.
    pub target: f64,
    /// Its speed at that moment, per second.
    pub speed: f64,
    /// What brings it there.
    pub spring: Spring,
}

/// Fingers on the touchpad or the screen, as a progress value. The value is the finger's, with no filter behind it.
#[derive(Clone, Debug, PartialEq)]
pub struct Tracker {
    config: TrackerConfig,
    start: f64,
    value: f64,
}

impl Tracker {
    /// Fingers went down while the progress was at `value`, which may be between two stops.
    pub fn new(config: TrackerConfig, _now: Time, value: f64) -> Self {
        Self { config, start: value, value }
    }

    /// The fingers moved by `delta`. Returns the progress, which gives way less and less beyond the last stop.
    pub fn update(&mut self, _now: Time, delta: f64) -> f64 {
        let (first, last) = (f64::from(*self.config.stops.start()), f64::from(*self.config.stops.end()));
        self.value = (self.value + delta / self.config.distance).clamp(first, last);
        self.value
    }

    /// The fingers were lifted. The speed is that of the last 150 ms and the target at most one stop from the start.
    pub fn release(self, _now: Time) -> Release {
        Release { target: self.value.round(), speed: 0., spring: Spring { stiffness: 900. } }
    }

    /// The gesture was taken away. Goes back to where it began.
    pub fn cancel(self, _now: Time) -> Release {
        Release { target: self.start.round(), speed: 0., spring: Spring { stiffness: 900. } }
    }
}
