use std::{
    cell::Cell,
    ops::{Add, Sub},
    time::Duration,
};

/// A moment on the session's clock, which is `CLOCK_MONOTONIC` on a machine and starts at zero in a test.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Time(Duration);

impl Time {
    /// The clock's start.
    pub const ZERO: Self = Self(Duration::ZERO);

    /// The moment that long after the clock's start.
    pub const fn from_start(since: Duration) -> Self {
        Self(since)
    }

    /// How long after the clock's start this is.
    pub const fn since_start(self) -> Duration {
        self.0
    }
}

impl Add<Duration> for Time {
    type Output = Self;

    fn add(self, by: Duration) -> Self {
        Self(self.0.saturating_add(by))
    }
}

/// How long after `earlier` this is, and zero when it is not after it.
impl Sub for Time {
    type Output = Duration;

    fn sub(self, earlier: Self) -> Duration {
        self.0.saturating_sub(earlier.0)
    }
}

/// Where the time comes from. The real one is in `dwerg-comp`, since reading `CLOCK_MONOTONIC` takes a system call.
pub trait Clock {
    /// The time now. Never goes back.
    fn now(&self) -> Time;
}

/// A clock that stands still until it is moved, so a test gets the same frame at 83 ms every time.
#[derive(Debug, Default)]
pub struct VirtualClock(Cell<Time>);

impl VirtualClock {
    /// Moves on to `to`. A moment that is past already changes nothing.
    pub fn advance_to(&self, to: Time) {
        self.0.set(self.0.get().max(to));
    }
}

impl Clock for VirtualClock {
    fn now(&self) -> Time {
        self.0.get()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_virtual_clock_only_goes_forward() {
        let clock = VirtualClock::default();
        clock.advance_to(Time::from_start(Duration::from_millis(83)));
        clock.advance_to(Time::from_start(Duration::from_millis(50)));
        assert_eq!(clock.now() - Time::ZERO, Duration::from_millis(83));
        assert_eq!(Time::ZERO - clock.now(), Duration::ZERO);
    }
}
