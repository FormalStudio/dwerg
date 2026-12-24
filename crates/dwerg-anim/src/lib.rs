//! Motion as functions of time: curves, springs, a finger's progress and clocks. Must never know what is moving, a
//! pixel, a display or another crate.
//!
//! Nothing here keeps a timer or adds up steps. A [`Motion`] is asked for its value at a [`Time`], and the answer is
//! the same however many frames were drawn before.
//!
//! Until WP 1A lands, every motion arrives at once: [`Motion::to`] and [`Motion::release`] act like
//! [`Motion::jump`]. Callers write against the final interface and start to move when it does.
#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod clock;
mod motion;
mod tracker;

pub use clock::{Clock, Time, VirtualClock};
pub use motion::{Curve, Motion, Sample, Spring, Style};
pub use tracker::{Release, Tracker, TrackerConfig};
