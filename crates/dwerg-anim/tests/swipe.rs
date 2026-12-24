//! Swipes as the overview and the switch between workspaces get them.

use std::time::Duration;

use dwerg_anim::{Curve, Motion, Release, Style, Time, Tracker, TrackerConfig};

fn at(ms: f64) -> Time {
    Time::from_start(Duration::from_secs_f64(ms / 1000.))
}

fn workspaces() -> TrackerConfig {
    TrackerConfig { stops: (0..=8).map(f64::from).collect(), distance: 400., fling: 600., long: false }
}

/// Fingers that go `steps` at `speed` px/ms, 125 events a second, and then rest before they are lifted.
fn swipe(config: TrackerConfig, start: f64, steps: f64, speed: f64, rest: f64) -> Release {
    let mut tracker = Tracker::new(config, at(0.), start);
    let way = steps.abs() * 400.;
    let mut time = 0.;
    let mut gone = 0.;
    while gone < way {
        let delta = (speed * 8.).min(way - gone);
        gone += delta;
        time += delta / speed;
        tracker.update(at(time), delta.copysign(steps));
    }
    tracker.release(at(time + rest))
}

#[test]
fn a_release_goes_where_gnome_goes() {
    // docs/research/gnome/gestures.md, the table under "Release".
    for (steps, speed, target) in [(0.45, 0.4, 4.), (0.55, 0.4, 5.), (0.1, 1., 5.), (0.6, 3., 5.)] {
        assert_eq!(swipe(workspaces(), 4., steps, speed, 0.).target, target, "{steps} at {speed}");
        let back = 8. - target;
        assert_eq!(swipe(workspaces(), 4., -steps, speed, 0.).target, back, "-{steps} at {speed}");
    }
}

#[test]
fn fast_to_a_quarter_and_held_still_goes_back() {
    assert_eq!(swipe(workspaces(), 0., 0.25, 2., 0.).target, 1.);
    let held = swipe(workspaces(), 0., 0.25, 2., 160.);
    assert_eq!((held.target, held.speed), (0., 0.));
}

#[test]
fn one_swipe_goes_one_stop_and_a_long_one_goes_on() {
    assert_eq!(swipe(workspaces(), 2., 3., 6., 0.).target, 3.);
    let long = TrackerConfig { long: true, ..workspaces() };
    assert_eq!(swipe(long.clone(), 2., 3., 0.4, 0.).target, 5.);
    assert!(swipe(long.clone(), 2., 1., 4., 0.).target > 5.);
    assert_eq!(swipe(long, 2., 3., 60., 0.).target, 8.);
    assert_eq!(swipe(workspaces(), 8., 0.5, 3., 0.).target, 8.);
}

#[test]
fn a_flick_back_goes_back() {
    let mut tracker = Tracker::new(workspaces(), at(0.), 3.);
    tracker.update(at(100.), 360.);
    for i in 1..=5 {
        tracker.update(at(300. + 8. * f64::from(i)), -8.);
    }
    assert_eq!(tracker.release(at(340.)).target, 3.);
}

#[test]
fn a_swipe_catches_a_switch_a_key_has_started() {
    let mut progress = Motion::at(0.);
    progress.to(at(0.), 1., Style::new(250, Curve::EaseOutCubic));
    let caught = progress.sample(at(60.)).value;
    assert!(caught > 0.3 && caught < 0.7);

    let mut tracker = Tracker::new(workspaces(), at(60.), caught);
    assert_eq!(tracker.value(), caught);
    // From between two stops it reaches one beyond each of them.
    assert_eq!(tracker.clone().release(at(60.)).target, caught.round());
    let mut time = 60.;
    for _ in 0..5 {
        time += 8.;
        let value = tracker.update(at(time), -16.);
        progress.jump(value);
    }
    let release = tracker.release(at(time));
    assert_eq!(release.target, 0.);
    let before = progress.sample(at(time)).value;
    progress.release(at(time), release);
    let after = progress.sample(at(time));
    assert_eq!((after.value, after.speed), (before, release.speed));
    // 16 px each 8 ms are 5 steps a second.
    assert!((release.speed + 5.).abs() < 1e-9, "{}", release.speed);
    assert_eq!(progress.sample(at(time + 1000.)).value, 0.);
}

#[test]
fn the_end_gives_way_less_and_less_and_the_way_back_is_the_same() {
    let mut tracker = Tracker::new(workspaces(), at(0.), 0.);
    let out: Vec<f64> = (1..=20).map(|i| tracker.update(at(f64::from(i)), -40.)).collect();
    let steps: Vec<f64> = out.windows(2).map(|w| w[0] - w[1]).collect();
    assert!(steps.windows(2).all(|w| w[1] > 0. && w[1] < w[0]), "{out:?}");
    assert!(out[19] > -0.15);
    for i in (0..19).rev() {
        assert!((tracker.update(at(40. - i as f64), 40.) - out[i]).abs() < 1e-12);
    }
    // Something that is past the end already is caught where it is.
    let caught = Tracker::new(workspaces(), at(0.), 8.06);
    assert!((caught.value() - 8.06).abs() < 1e-12);
    assert_eq!(caught.release(at(0.)).target, 8.);
}

#[test]
fn the_release_goes_on_at_the_speed_of_the_progress_at_the_end_as_well() {
    let mut tracker = Tracker::new(workspaces(), at(0.), 0.);
    let mut last = [0.; 2];
    for i in 1..=100 {
        last = [last[1], tracker.update(at(f64::from(i)), -1.)];
    }
    let shown = (last[1] - last[0]) * 1000.;
    let release = tracker.release(at(100.));
    assert!((release.speed - shown).abs() < 0.02 * shown.abs(), "{} {shown}", release.speed);
}

#[test]
fn the_way_after_a_release_is_as_long_as_gnomes_and_does_not_pass_the_stop() {
    // 40% of a step left at 3 px/ms takes GNOME 160 ms, a slow release 400 ms.
    for (steps, speed, ms) in [(0.6, 3., 160.), (0.55, 0.4, 400.), (0.1, 1., 400.)] {
        let release = swipe(workspaces(), 0., steps, speed, 0.);
        let mut motion = Motion::at(steps);
        motion.release(at(0.), release);
        assert!((motion.sample(at(ms)).value - 1.).abs() < 0.02, "{steps} at {speed}");
        assert!((0..1000).all(|ms| motion.sample(at(f64::from(ms))).value < 1. + 1e-9), "{steps} at {speed}");
    }
}

#[test]
fn a_gesture_that_is_taken_away_goes_back() {
    let mut tracker = Tracker::new(workspaces(), at(0.), 4.);
    for i in 1..=10 {
        tracker.update(at(8. * f64::from(i)), 30.);
    }
    assert_eq!(tracker.cancel(at(80.)).target, 4.);
}

#[test]
fn stops_need_not_be_equally_far_apart() {
    let columns = |long| TrackerConfig { stops: vec![-0.5, 0., 0.7, 2.7, 3.], long, ..workspaces() };
    // One stop, however far that is.
    assert_eq!(swipe(columns(false), 0.7, 0.1, 3., 0.).target, 2.7);
    assert_eq!(swipe(columns(false), 0.7, -0.1, 3., 0.).target, 0.);
    assert_eq!(swipe(columns(false), 0.7, 2.6, 6., 0.).target, 2.7);
    assert_eq!(swipe(columns(false), 0., -0.1, 3., 0.).target, -0.5);
    // The nearest one, and the higher one of two.
    assert_eq!(swipe(columns(false), 0.7, 0.9, 0.4, 0.).target, 0.7);
    assert_eq!(swipe(columns(false), 0.7, 1.1, 0.4, 0.).target, 2.7);
    assert_eq!(Tracker::new(columns(false), at(0.), 0.35).release(at(0.)).target, 0.7);
    // From between two of them it reaches one beyond each.
    assert_eq!(swipe(columns(false), 1., 5., 6., 0.).target, 3.);
    assert_eq!(swipe(columns(false), 1., -5., 6., 0.).target, 0.);
    assert_eq!(swipe(columns(true), 0., 2.6, 0.4, 0.).target, 2.7);
    // One stop takes 400 ms at most, also a far one.
    let far = TrackerConfig { stops: vec![0., 10.], ..workspaces() };
    assert_eq!(swipe(far, 0., 6., 0.4, 0.).spring, dwerg_anim::Spring::lasting(0.4));
}

#[test]
fn a_single_stop_is_where_every_swipe_ends() {
    let one = || TrackerConfig { stops: vec![1.], ..workspaces() };
    for steps in [0.4, -0.4, 3.] {
        assert_eq!(swipe(one(), 1., steps, 3., 0.).target, 1.);
    }
}
