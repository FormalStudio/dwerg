//! The desktop's springs for what moves inside a surface: the numbers by which the compositor moves the surfaces themselves.
//!
//! `nd-gesture` has a `SETTLE` as well, the one apps scroll with, and that is another spring.

use std::f64::consts::TAU;

use nd_gesture::Spring;

/// Critically damped, from its ω: the square root of the stiffness that `docs/design/shared/spec.md` names.
const fn with_omega(omega: f64) -> Spring {
    Spring { damping: 1., response: TAU / omega }
}

/// Menus and strips inside a panel, and marks on a target.
pub const QUICK: Spring = with_omega(60.);
/// A panel opening.
pub const OPEN: Spring = with_omega(44.271_887_242_357_31);
/// A panel closing.
pub const CLOSE: Spring = with_omega(60.);
/// Something that changes its place or size.
pub const MOVE: Spring = with_omega(30.);
/// What a hand let go of.
pub const SETTLE: Spring = with_omega(40.);

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use dwerg_anim::{Motion, Release, Spring as Theirs, Time};

    use super::*;

    /// Half of what moves is drawn here and half by the compositor, often side by side.
    #[test]
    fn they_move_as_the_compositors_do() {
        let pairs = [
            ("quick", QUICK, Theirs::QUICK),
            ("open", OPEN, Theirs::OPEN),
            ("close", CLOSE, Theirs::CLOSE),
            ("move", MOVE, Theirs::MOVE),
            ("settle", SETTLE, Theirs::SETTLE),
        ];
        for (name, ours, theirs) in pairs {
            for speed in [0., 1500., -4000.] {
                let ours = ours.start(0., 100., speed, 0.);
                let mut motion = Motion::at(0.);
                motion.release(Time::ZERO, Release { target: 100., speed, spring: theirs });
                // Theirs ends once nothing of it is left to see, which none of them has reached after 200 ms.
                for milliseconds in 0..200 {
                    let time = Duration::from_millis(milliseconds);
                    let (value, change) = ours.sample(time.as_secs_f64());
                    let there = motion.sample(Time::from_start(time));
                    let off = ((value - there.value).abs(), (change - there.speed).abs());
                    assert!(off.0 < 1e-6 && off.1 < 1e-4, "{name} from {speed} at {time:?}: off by {off:?}");
                }
            }
        }
    }
}
