//! Motion as functions of time: curves, springs, a finger's progress, what a hand carries, and clocks. Must never know
//! a display, a picture or another crate.
//!
//! Nothing here keeps a timer or adds up frames. A [`Motion`] is asked for its value at a [`Time`], and the answer is
//! the same however many frames were drawn before. Asking allocates nothing.
//!
//! * [`Motion`] is one number: GNOME's curve when it starts at rest, a spring when something interrupts it.
//! * [`Tracker`] is fingers on their way through whole numbers, and [`Release`] is what lifting them does to a motion.
//! * [`Place`] is a point of the screen that can be thrown, [`Hand`] is how fast the pointer goes, and [`Carry`] is
//!   the object a drag has in the hand.
//! * [`Pace`] is the setting `motion.speed`. It is applied to a [`Style`] or a [`Release`], never to a gesture.
#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod carry;
mod clock;
mod hand;
mod motion;
mod tracker;

pub use carry::{Carry, Over, Sheet, Way};
pub use clock::{Clock, Time, VirtualClock};
pub use hand::{Hand, Place};
pub use motion::{Curve, Motion, Pace, Sample, Spring, Style};
pub use tracker::{Release, Tracker, TrackerConfig};
