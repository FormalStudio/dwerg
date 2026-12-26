use std::{f64::consts::FRAC_PI_2, time::Duration};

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

impl Curve {
    /// Value and slope at `t`, which goes from 0 to 1.
    fn at(self, t: f64) -> Sample {
        let left = 1. - t;
        let (value, speed) = match self {
            Self::Linear => (t, 1.),
            Self::EaseOutQuad => (1. - left * left, 2. * left),
            Self::EaseOutCubic => (1. - left.powi(3), 3. * left * left),
            Self::EaseOutExpo => {
                // The bare power ends at 1 - 2^-10. Stretched by that thousandth, it arrives without a step.
                const END: f64 = 1. - 1. / 1024.;
                let rest = (-10. * t).exp2();
                ((1. - rest) / END, 10. * std::f64::consts::LN_2 * rest / END)
            }
            Self::EaseOutSine => ((t * FRAC_PI_2).sin(), (t * FRAC_PI_2).cos() * FRAC_PI_2),
            Self::EaseOutBack => {
                // The usual constant of this curve: a tenth past the end.
                const PAST: f64 = 1.70158;
                let value = 1. - left * left * ((PAST + 1.) * left - PAST);
                (value, left * (3. * (PAST + 1.) * left - 2. * PAST))
            }
        };
        Sample { value, speed }
    }
}

/// A critically damped spring for a mass of 1, which never goes past its target when it starts at rest.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spring {
    /// Force for each unit of distance, in 1/s². The damping follows from it. Infinite means to be there at once.
    pub stiffness: f64,
}

impl Spring {
    /// Menus and strips inside a panel, and marks on a target. 99 % of the way in 110 ms.
    pub const QUICK: Self = Self { stiffness: 3600. };
    /// A panel opening. 150 ms.
    pub const OPEN: Self = Self { stiffness: 1960. };
    /// A panel closing. 110 ms.
    pub const CLOSE: Self = Self { stiffness: 3600. };
    /// Something that changes its place or size. 220 ms.
    pub const MOVE: Self = Self { stiffness: 900. };
    /// What a hand let go of, on its way back or to where it was thrown. 170 ms.
    pub const SETTLE: Self = Self { stiffness: 1600. };

    /// From its ω, the square root of the stiffness, per second.
    pub const fn with_omega(omega: f64) -> Self {
        Self { stiffness: omega * omega }
    }

    /// The one that has gone 99 % of its way after `seconds`, starting at rest.
    pub const fn lasting(seconds: f64) -> Self {
        Self::with_omega(6.64 / seconds)
    }
}

/// How a motion gets to its target: the curve when it starts at rest, the spring when it takes over a speed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Style {
    /// How long the curve takes. Zero means to be there at once.
    pub duration: Duration,
    /// The shape while nothing interrupts it.
    pub curve: Curve,
    /// What carries on from the value and speed of an interrupted motion.
    pub spring: Spring,
}

impl Style {
    /// A curve with the spring that takes about as long.
    pub const fn new(milliseconds: u32, curve: Curve) -> Self {
        let seconds = if milliseconds == 0 { 0.001 } else { milliseconds as f64 / 1000. };
        Self { duration: Duration::from_millis(milliseconds as u64), curve, spring: Spring::lasting(seconds) }
    }

    /// The same at the user's pace.
    pub fn at(self, pace: Pace) -> Self {
        Self { duration: self.duration.div_f64(pace.0), spring: self.spring.at(pace), ..self }
    }
}

/// The setting `motion.speed`: it divides times and stiffens springs alike. A gesture under the finger has none.
///
/// Reduced motion is not a pace. It keeps fades and drops travel, so whoever knows which of the two a number is
/// gives travel [`Pace::OFF`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pace(f64);

impl Pace {
    /// `"off"`: everything arrives at once.
    pub const OFF: Self = Self(f64::INFINITY);

    /// A factor, kept from 0.25 to 4. 2 is twice as fast.
    pub fn new(factor: f64) -> Self {
        Self(if factor.is_nan() { 1. } else { factor.clamp(0.25, 4.) })
    }
}

impl Default for Pace {
    fn default() -> Self {
        Self(1.)
    }
}

impl Spring {
    /// The same at the user's pace.
    pub fn at(self, pace: Pace) -> Self {
        Self { stiffness: self.stiffness * pace.0 * pace.0 }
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

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Path {
    #[default]
    Rest,
    Curve {
        from: f64,
        start: Time,
        duration: Duration,
        curve: Curve,
    },
    Spring {
        from: Sample,
        start: Time,
        omega: f64,
    },
}

/// ω times the seconds after which a spring rests. What is left of its way is less than a ten-thousandth then, for
/// any value and speed it began with.
const SPRING_RESTS: f64 = 12.5;

/// One number that is at rest or on its way to a target.
///
/// Guaranteed at every interruption, by [`to`](Self::to), [`pull`](Self::pull) or [`release`](Self::release): the
/// value right after `now` is the value [`sample`](Self::sample) gave for `now`, and so is the speed when it was
/// moving. Only [`jump`](Self::jump), a duration of zero and [`Pace::OFF`] break that, on purpose. For no jump on the
/// screen, `now` is the moment the last frame was drawn for.
///
/// A motion ends: from some moment on it is exactly at its target and [`is_settled`](Self::is_settled).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Motion {
    target: f64,
    path: Path,
}

impl Motion {
    /// At rest at `value`.
    pub const fn at(value: f64) -> Self {
        Self { target: value, path: Path::Rest }
    }

    /// Value and speed at `time`, which may be before or after any earlier question. Before the start of the motion it
    /// is where it started.
    pub fn sample(&self, time: Time) -> Sample {
        let rest = Sample { value: self.target, speed: 0. };
        match self.path {
            Path::Rest => rest,
            Path::Curve { from, start, .. } if time <= start => Sample { value: from, speed: 0. },
            Path::Curve { from, start, duration, curve } => {
                let t = (time - start).as_secs_f64() / duration.as_secs_f64();
                if t >= 1. {
                    return rest;
                }
                let at = curve.at(t);
                let way = self.target - from;
                Sample { value: from + way * at.value, speed: way * at.speed / duration.as_secs_f64() }
            }
            Path::Spring { from, start, omega } => {
                let t = (time - start).as_secs_f64();
                if omega * t >= SPRING_RESTS {
                    return rest;
                }
                let away = from.value - self.target;
                let push = from.speed + omega * away;
                let left = (-omega * t).exp();
                Sample { value: self.target + (away + push * t) * left, speed: (from.speed - omega * push * t) * left }
            }
        }
    }

    /// Where it is going, or is.
    pub fn target(&self) -> f64 {
        self.target
    }

    /// Whether it is at its target at `time` and stays there.
    pub fn is_settled(&self, time: Time) -> bool {
        match self.path {
            Path::Rest => true,
            Path::Curve { start, duration, .. } => time >= start + duration,
            Path::Spring { start, omega, .. } => omega * (time - start).as_secs_f64() >= SPRING_RESTS,
        }
    }

    /// From `now` on, go to `target`: along the curve from rest, by the spring from a motion. The same target again
    /// leaves a motion as it is.
    pub fn to(&mut self, now: Time, target: f64, style: Style) {
        if target == self.target {
            return;
        }
        let from = self.sample(now);
        if style.duration.is_zero() {
            self.jump(target);
        } else if from.speed == 0. {
            let Style { duration, curve, .. } = style;
            *self = Self { target, path: Path::Curve { from: from.value, start: now, duration, curve } };
        } else {
            self.spring(now, from, target, style.spring);
        }
    }

    /// From `now` on, go to `target` by a spring, also from rest. The same target again leaves a motion as it is.
    pub fn pull(&mut self, now: Time, target: f64, spring: Spring) {
        if target != self.target {
            self.spring(now, self.sample(now), target, spring);
        }
    }

    /// From `now` on, go where a finger that was lifted sends it, from the value it has and with the finger's speed.
    pub fn release(&mut self, now: Time, release: Release) {
        let from = Sample { value: self.sample(now).value, speed: release.speed };
        self.spring(now, from, release.target, release.spring);
    }

    /// Be at `value`, at rest. For the first value and while a finger holds it.
    pub fn jump(&mut self, value: f64) {
        *self = Self::at(value);
    }

    /// Count from another zero: value and target are `by` more, and the motion goes on as it was. For a progress in
    /// workspaces when one before them comes or goes.
    pub fn shift(&mut self, by: f64) {
        self.target += by;
        match &mut self.path {
            Path::Rest => {}
            Path::Curve { from, .. } => *from += by,
            Path::Spring { from, .. } => from.value += by,
        }
    }

    /// The same motion on the other side of zero.
    pub fn mirrored(mut self) -> Self {
        self.target = -self.target;
        match &mut self.path {
            Path::Rest => {}
            Path::Curve { from, .. } => *from = -*from,
            Path::Spring { from, .. } => *from = Sample { value: -from.value, speed: -from.speed },
        }
        self
    }

    fn spring(&mut self, now: Time, from: Sample, target: f64, spring: Spring) {
        let omega = spring.stiffness.sqrt();
        let path = if omega.is_finite() { Path::Spring { from, start: now, omega } } else { Path::Rest };
        *self = Self { target, path };
    }
}
