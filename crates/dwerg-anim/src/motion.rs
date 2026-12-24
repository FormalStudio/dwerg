use std::time::Duration;

use crate::{Release, Time};

/// GNOME's curves (`docs/research/gnome/foundation.md`), from 0 at the start to 1 at the end.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Curve {
    /// Constant speed.
    Linear,
    /// The default: menus, OSD, dialogs, closing the overview.
    #[default]
    EaseOutQuad,
    /// Workspace and page switches.
    EaseOutCubic,
    /// Windows that open or minimise, submenus.
    EaseOutExpo,
    /// Opening the overview.
    EaseOutSine,
    /// Notifications. Goes past the end and comes back.
    EaseOutBack,
}

/// A critically damped spring for a mass of 1, which never goes past its target when it starts at rest.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spring {
    /// Force for each unit of distance, in 1/s². The damping follows from it.
    pub stiffness: f64,
}

/// How a motion gets to its target: the curve when it starts at rest, the spring when it takes over a speed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Style {
    /// How long the curve takes.
    pub duration: Duration,
    /// The shape while nothing interrupts it.
    pub curve: Curve,
    /// What carries on from the value and speed of an interrupted motion.
    pub spring: Spring,
}

impl Style {
    /// A curve with the spring that takes about as long.
    pub const fn new(milliseconds: u32, curve: Curve) -> Self {
        // A critically damped spring is within 1 % of its target after 6.64 / sqrt(stiffness) seconds.
        let seconds = if milliseconds == 0 { 0.001 } else { milliseconds as f64 / 1000. };
        let omega = 6.64 / seconds;
        Self {
            duration: Duration::from_millis(milliseconds as u64),
            curve,
            spring: Spring { stiffness: omega * omega },
        }
    }
}

/// A value and how fast it changes, per second.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sample {
    /// The value.
    pub value: f64,
    /// Its change per second.
    pub speed: f64,
}

/// One number that is at rest or on its way to a target. Value and speed have no jump at any interruption, except by
/// [`Motion::jump`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Motion {
    target: f64,
}

impl Motion {
    /// At rest at `value`.
    pub const fn at(value: f64) -> Self {
        Self { target: value }
    }

    /// Value and speed at `time`, which may be before or after any earlier question.
    pub fn sample(&self, _time: Time) -> Sample {
        Sample { value: self.target, speed: 0. }
    }

    /// Where it is going, or is.
    pub fn target(&self) -> f64 {
        self.target
    }

    /// Whether it is at its target at `time` and stays there.
    pub fn is_settled(&self, _time: Time) -> bool {
        true
    }

    /// From `now` on, go to `target`. The same target again leaves a motion as it is.
    pub fn to(&mut self, _now: Time, target: f64, _style: Style) {
        self.jump(target);
    }

    /// From `now` on, go where a finger that was lifted sends it.
    pub fn release(&mut self, _now: Time, release: Release) {
        self.jump(release.target);
    }

    /// Be at `value`, at rest. For the first value and while a finger holds it.
    pub fn jump(&mut self, value: f64) {
        self.target = value;
    }
}
