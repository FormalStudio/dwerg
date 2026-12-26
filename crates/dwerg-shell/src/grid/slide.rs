//! Page numbers move like workspace numbers. Time comes from the same clock as the rest of the shell.

use std::time::Duration;

use dwerg_anim::{Curve, Motion, Style, Time, Tracker, TrackerConfig};
use dwerg_ui::gpui::{ScrollDelta, ScrollEvent, ScrollSource, TouchPhase};

const SWITCH: Style = Style::new(250, Curve::EaseOutCubic);

pub(super) struct Slide {
    motion: Motion,
    last_wheel: Option<Time>,
    finger: Option<Tracker>,
}

impl Default for Slide {
    fn default() -> Self {
        Self { motion: Motion::at(0.), last_wheel: None, finger: None }
    }
}

fn clock(seconds: f64) -> Time {
    Time::from_start(Duration::from_secs_f64(seconds))
}

impl Slide {
    pub fn sample(&self, page: usize, now: Option<f64>) -> f32 {
        now.map_or(page as f32, |now| self.motion.sample(clock(now)).value as f32)
    }

    pub fn moving(&self, now: Option<f64>) -> bool {
        now.is_some_and(|time| !self.motion.is_settled(clock(time)))
    }

    pub fn go(&mut self, to: usize, now: Option<f64>) {
        self.finger = None;
        match now {
            Some(time) => self.motion.to(clock(time), to as f64, SWITCH),
            None => self.motion.jump(to as f64),
        }
    }

    pub fn reset(&mut self, page: usize) {
        self.finger = None;
        self.motion.jump(page as f64);
    }

    /// The new target page, or the current one while the fingers are down.
    pub fn scroll(
        &mut self,
        event: &ScrollEvent,
        page: usize,
        last: usize,
        width: f32,
        rtl: bool,
        time: Option<f64>,
    ) -> usize {
        let direction = if rtl { -1. } else { 1. };
        let now = time.map(clock).unwrap_or_default();
        let delta = match event.delta {
            ScrollDelta::Lines(lines) => {
                let step = -(lines.y + direction * lines.x);
                if step == 0. || self.last_wheel.is_some_and(|then| now - then < Duration::from_millis(150)) {
                    return page;
                }
                self.last_wheel = time.map(clock);
                let to = if step > 0. { (page + 1).min(last) } else { page.saturating_sub(1) };
                self.go(to, time);
                return to;
            }
            ScrollDelta::Pixels(p) => {
                if p.x.abs() > p.y.abs() {
                    -direction * p.x.as_f32()
                } else {
                    -p.y.as_f32()
                }
            }
        };
        if event.touch_phase == TouchPhase::Started || self.finger.is_none() {
            if delta == 0. {
                return page;
            }
            let distance = if event.source == ScrollSource::Touch { f64::from(width.max(1.)) } else { 400. };
            let stops = (0..=last).map(|p| p as f64).collect();
            let config = TrackerConfig { stops, distance, fling: 600., long: false };
            self.finger = Some(Tracker::new(config, now, self.sample(page, time).into()));
        }
        let Some(finger) = &mut self.finger else { return page };
        self.motion.jump(finger.update(now, delta.into()));
        if !matches!(event.touch_phase, TouchPhase::Cancelled | TouchPhase::Ended) {
            return page;
        }
        let Some(finger) = self.finger.take() else { return page };
        let release = if event.touch_phase == TouchPhase::Cancelled { finger.cancel(now) } else { finger.release(now) };
        if time.is_none() {
            self.motion.jump(release.target);
        } else {
            self.motion.release(now, release);
        }
        release.target as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dwerg_ui::gpui::{point, px};

    #[test]
    fn turning_around_does_not_jump_and_a_swipe_can_be_cancelled() {
        let mut slide = Slide::default();
        slide.go(1, Some(0.));
        let at = slide.sample(1, Some(0.1));
        assert!(at > 0. && at < 1.);
        slide.go(0, Some(0.1));
        assert_eq!(slide.sample(0, Some(0.1)), at);
        assert_eq!(slide.sample(0, Some(1.)), 0.);
        let mut event = ScrollEvent {
            delta: ScrollDelta::Pixels(point(px(-180.), px(0.))),
            touch_phase: TouchPhase::Started,
            ..ScrollEvent::default()
        };
        slide.scroll(&event, 0, 3, 1000., false, Some(1.));
        assert_eq!(slide.sample(0, Some(1.)), 0.45);
        event.touch_phase = TouchPhase::Cancelled;
        event.delta = ScrollDelta::Pixels(point(px(0.), px(0.)));
        assert_eq!(slide.scroll(&event, 0, 3, 1000., false, Some(1.1)), 0);
        assert_eq!(slide.sample(0, Some(2.)), 0.);
    }
}
