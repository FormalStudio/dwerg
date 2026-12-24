use std::{collections::VecDeque, time::Duration};

use crate::{Pace, Spring, Time};

/// What a gesture moves through.
#[derive(Clone, Debug, PartialEq)]
pub struct TrackerConfig {
    /// Where it can rest, ascending and never empty: 0, 1 and 2 for the overview, the workspaces' indices for a switch.
    /// They need not be equally far apart.
    pub stops: Vec<f64>,
    /// How far a finger goes for a progress of 1, in the unit of [`Tracker::update`]'s delta.
    pub distance: f64,
    /// The slowest release, in deltas per second, that goes on in its direction. A slower one goes to the nearest stop.
    pub fling: f64,
    /// Whether one swipe may cross any number of stops, as between workspaces in the overview. Without it a swipe
    /// ends at most one stop from where it began.
    pub long: bool,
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

impl Release {
    /// The same at the user's pace. The speed is the finger's and stays.
    pub fn at(self, pace: Pace) -> Self {
        Self { spring: self.spring.at(pace), ..self }
    }
}

/// A speed is that of this long before the release.
const MEMORY: Duration = Duration::from_millis(150);
/// Enough for a touchpad at 400 Hz. A faster one is measured over less time.
const EVENTS: usize = 64;
/// How long a flick goes on at its speed, in seconds: it slows down to 0.997 each millisecond.
const GLIDE: f64 = 0.997 / 0.003 / 1000.;
/// How far past the last stop the progress can be pulled. It never gets there.
const GIVE: f64 = 0.15;

/// Fingers on the touchpad or the screen, as a progress value.
///
/// Guaranteed: the value is the finger's, with no filter behind it, and the same way back gives the same value again.
/// It begins at the value it was given, so a swipe catches any motion, one that a key started as well. Only past the
/// last stop it can reach it gives way less and less.
#[derive(Clone, Debug, PartialEq)]
pub struct Tracker {
    config: TrackerConfig,
    start: f64,
    /// The finger's own way, without the resistance at the ends.
    way: f64,
    first: f64,
    last: f64,
    events: VecDeque<(Time, f64)>,
}

impl Tracker {
    /// Fingers went down while the progress was at `value`, which may be between two stops.
    pub fn new(config: TrackerConfig, now: Time, value: f64) -> Self {
        let stops = &config.stops;
        let end = stops.len().saturating_sub(1);
        let (first, last) = if config.long {
            (0, end)
        } else {
            let below = stops.partition_point(|stop| *stop <= value).saturating_sub(1);
            let above = stops.partition_point(|stop| *stop < value);
            (below.saturating_sub(1), (above + 1).min(end))
        };
        let stop = |i: usize| stops.get(i).copied().unwrap_or(value);
        let (first, last) = (stop(first), stop(last));
        let over = value - value.clamp(first, last);
        let pulled = over.abs().min(GIVE * 0.99);
        let way = value - over + (pulled / (1. - pulled / GIVE)).copysign(over);
        let mut events = VecDeque::with_capacity(EVENTS);
        events.push_back((now, 0.));
        Self { config, start: value, way, first, last, events }
    }

    /// The fingers moved by `delta`. Returns the progress, which gives way less and less beyond the last stop.
    pub fn update(&mut self, now: Time, delta: f64) -> f64 {
        self.way += delta / self.config.distance;
        if self.events.len() == EVENTS {
            self.events.pop_front();
        }
        self.events.push_back((now, delta));
        self.value()
    }

    /// The progress.
    pub fn value(&self) -> f64 {
        let over = self.way - self.way.clamp(self.first, self.last);
        self.way - over + over / (1. + over.abs() / GIVE)
    }

    /// Deltas per second from the first event of the last 150 ms until now, so a rest makes it slower and one of 150 ms
    /// makes it nothing.
    fn speed(&self, now: Time) -> f64 {
        let mut recent = self.events.iter().filter(|(at, _)| now - *at < MEMORY);
        let Some((first, _)) = recent.next() else { return 0. };
        let time = (now - *first).as_secs_f64();
        if time > 0. { recent.map(|(_, delta)| delta).sum::<f64>() / time } else { 0. }
    }

    /// The fingers were lifted. The speed is that of the last 150 ms.
    ///
    /// A slow release goes to the nearest stop. A fast one goes to the next stop in its direction, and a
    /// [`long`](TrackerConfig::long) one on to the stop nearest to where its speed would carry it. The target is always a stop, and what changes with it, like the
    /// active workspace, changes now and not when the motion ends.
    pub fn release(self, now: Time) -> Release {
        let speed = self.speed(now);
        let at = self.way.clamp(self.first, self.last);
        let steps = speed / self.config.distance;
        let stops = &self.config.stops;
        let carried = if self.config.long { self.nearest(at + steps * GLIDE) } else { at };
        let target = if speed.abs() < self.config.fling {
            self.nearest(at)
        } else if steps > 0. {
            carried.max(stops.iter().copied().find(|stop| *stop > at).unwrap_or(self.last))
        } else {
            carried.min(stops.iter().copied().rfind(|stop| *stop < at).unwrap_or(self.first))
        };
        self.go(target.clamp(self.first, self.last), steps)
    }

    /// The gesture was taken away. Goes back to where it began, or to the stop nearest to that.
    pub fn cancel(self, now: Time) -> Release {
        let steps = self.speed(now) / self.config.distance;
        self.go(self.nearest(self.start).clamp(self.first, self.last), steps)
    }

    /// The stop nearest to a value, the higher one of two.
    fn nearest(&self, value: f64) -> f64 {
        let stops = self.config.stops.iter().copied();
        stops
            .reduce(|near, stop| if (stop - value).abs() <= (near - value).abs() { stop } else { near })
            .unwrap_or(value)
    }

    /// How many stops are before a value, with the part of the way to the next one.
    fn count(&self, value: f64) -> f64 {
        let stops = &self.config.stops;
        let next = stops.partition_point(|stop| *stop <= value);
        let before = next.checked_sub(1).and_then(|i| stops.get(i));
        match (before, stops.get(next)) {
            (Some(before), Some(after)) => next as f64 + (value - before) / (after - before),
            (Some(end), None) | (None, Some(end)) => next as f64 + value - end,
            (None, None) => value,
        }
    }

    fn go(&self, target: f64, steps: f64) -> Release {
        // Past the last stop the progress moves slower than the finger.
        let over = (self.way - self.way.clamp(self.first, self.last)).abs();
        let speed = steps / (1. + over / GIVE).powi(2);
        let left = target - self.value();
        // GNOME's time for the rest of the way: three times what the speed needs, and 400 ms at most, or more when
        // several stops are crossed. A spring of that length starts at the finger's speed without going past the
        // target. That fails below 55 ms, the shortest one here.
        let toward = if speed * left > 0. { speed.abs() } else { 2. };
        let most = 0.4 * (1. + (self.count(target) - self.count(self.start)).abs().max(1.)).log2();
        let seconds = (3. * left.abs() / toward).clamp(0.055, most);
        Release { target, speed, spring: Spring::lasting(seconds) }
    }
}
