use std::time::Duration;

use crate::{Motion, Release, Sample, Spring, Time};

/// A point of the screen that is at rest or on its way: two [`Motion`]s with one spring, and the same guarantees.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Place {
    x: Motion,
    y: Motion,
}

impl Place {
    /// At rest there.
    pub const fn at(x: f64, y: f64) -> Self {
        Self { x: Motion::at(x), y: Motion::at(y) }
    }

    /// Where it is and how fast it goes, to the right and down.
    pub fn sample(&self, time: Time) -> (Sample, Sample) {
        (self.x.sample(time), self.y.sample(time))
    }

    /// Where it is going, or is.
    pub fn target(&self) -> (f64, f64) {
        (self.x.target(), self.y.target())
    }

    /// Whether it is at its target at `time` and stays there.
    pub fn is_settled(&self, time: Time) -> bool {
        self.x.is_settled(time) && self.y.is_settled(time)
    }

    /// From `now` on, go to another place, from where it is and with the speed it has.
    pub fn pull(&mut self, now: Time, to: (f64, f64), spring: Spring) {
        self.x.pull(now, to.0, spring);
        self.y.pull(now, to.1, spring);
    }

    /// From `now` on, go to a place with the speed of the hand that let go of it.
    pub fn throw(&mut self, now: Time, speed: (f64, f64), to: (f64, f64), spring: Spring) {
        self.x.release(now, Release { target: to.0, speed: speed.0, spring });
        self.y.release(now, Release { target: to.1, speed: speed.1, spring });
    }
}

/// The pointer or a finger, and how fast it goes.
///
/// The position is the last one it was told, with nothing behind it. The speed is smoothed by two steps of 1/60 s, since
/// that of two events alone trembles. It does not depend on how many events a movement came in, and falls to
/// nothing when none come.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hand {
    at: (f64, f64),
    since: Time,
    /// How far a point that follows the hand by [`Spring::QUICK`] is from it, and how fast that point goes. Its speed is
    /// the smoothed one.
    follower: [Sample; 2],
}

const OMEGA: f64 = 60.;
/// Events of a movement are not further apart. Before that the hand was still.
const EVENT: Duration = Duration::from_millis(20);

/// The follower after `time`, in which the hand went at a steady `speed`.
fn follow(from: Sample, speed: f64, time: Duration) -> Sample {
    let time = time.as_secs_f64();
    let behind = 2. * speed / OMEGA;
    let (away, faster) = (from.value + behind, from.speed - speed);
    let push = faster + OMEGA * away;
    let left = (-OMEGA * time).exp();
    Sample { value: (away + push * time) * left - behind, speed: (faster - OMEGA * push * time) * left + speed }
}

impl Hand {
    /// Still, at a point.
    pub fn at(now: Time, x: f64, y: f64) -> Self {
        Self { at: (x, y), since: now, follower: [Sample::default(); 2] }
    }

    /// The pointer is at another point.
    pub fn moved(&mut self, now: Time, x: f64, y: f64) {
        let time = now - self.since;
        let moving = time.min(EVENT);
        for (follower, way) in self.follower.iter_mut().zip([x - self.at.0, y - self.at.1]) {
            let still = follow(*follower, 0., time - moving);
            *follower = if moving.is_zero() {
                Sample { value: still.value - way, ..still }
            } else {
                follow(still, way / moving.as_secs_f64(), moving)
            };
        }
        self.at = (x, y);
        self.since = self.since.max(now);
    }

    /// Where it is.
    pub fn position(&self) -> (f64, f64) {
        self.at
    }

    /// How fast it goes, per second, when it has not moved since the last event.
    pub fn speed(&self, time: Time) -> (f64, f64) {
        let [x, y] = self.follower.map(|follower| follow(follower, 0., time - self.since).speed);
        (x, y)
    }
}
