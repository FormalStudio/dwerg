//! What a motion guarantees, held against random interruptions.

use std::time::Duration;

use dwerg_anim::{Curve, Motion, Pace, Place, Release, Spring, Style, Time};

const CURVES: [Curve; 6] = [
    Curve::Linear,
    Curve::EaseOutQuad,
    Curve::EaseOutCubic,
    Curve::EaseOutExpo,
    Curve::EaseOutSine,
    Curve::EaseOutBack,
];

/// SplitMix64, so that a failure is the same failure on every run.
struct Random(u64);

impl Random {
    /// From 0 to 1.
    fn unit(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
    }

    fn below(&mut self, end: usize) -> usize {
        (self.unit() * end as f64) as usize
    }
}

fn at(seconds: f64) -> Time {
    Time::from_start(Duration::from_secs_f64(seconds))
}

#[test]
fn curves_are_gnomes_at_a_quarter_a_half_and_the_end() {
    // From the definitions of the easings, by hand.
    let expected = [
        (Curve::Linear, 0.25, 0.5),
        (Curve::EaseOutQuad, 0.4375, 0.75),
        (Curve::EaseOutCubic, 0.578125, 0.875),
        (Curve::EaseOutExpo, 0.823223, 0.96875),
        (Curve::EaseOutSine, 0.382683, 0.5f64.sqrt()),
        (Curve::EaseOutBack, 0.817410, 1.087698),
    ];
    for (curve, quarter, half) in expected {
        let mut motion = Motion::at(100.);
        motion.to(at(1.), 300., Style::new(200, curve));
        let value = |t: f64| (motion.sample(at(1. + t)).value - 100.) / 200.;
        assert!((value(0.05) - quarter).abs() < 0.001, "{curve:?} {}", value(0.05));
        assert!((value(0.1) - half).abs() < 0.001, "{curve:?} {}", value(0.1));
        assert_eq!((value(0.), value(0.2)), (0., 1.));
        assert!((value(0.1999999) - 1.).abs() < 1e-5, "{curve:?} ends with a step");
        assert!(!motion.is_settled(at(1.199)) && motion.is_settled(at(1.2)));
    }
}

#[test]
fn the_speed_is_the_change_of_the_value() {
    for curve in CURVES {
        let mut motion = Motion::at(0.);
        motion.to(at(0.), 1., Style::new(250, curve));
        for interrupted in [false, true] {
            if interrupted {
                motion.to(at(0.1), -2., Style::new(250, curve));
            }
            for ms in 101..240 {
                let t = f64::from(ms) / 1000.;
                let change = (motion.sample(at(t + 1e-5)).value - motion.sample(at(t - 1e-5)).value) / 2e-5;
                assert!((motion.sample(at(t)).speed - change).abs() < 0.02, "{curve:?} at {t}");
            }
        }
    }
}

#[test]
fn no_interruption_makes_value_or_speed_jump() {
    let mut random = Random(1);
    for _ in 0..2_000 {
        let mut motion = Motion::at(random.unit());
        let mut now = random.unit();
        for _ in 0..12 {
            let before = motion;
            let time = at(now);
            let was = before.sample(time);
            let target = random.unit() * 4. - 2.;
            let style = Style::new(50 + random.below(400) as u32, CURVES[random.below(6)]);
            let style = style.at(Pace::new(0.25 + random.unit() * 3.75));
            match random.below(4) {
                0 => motion.pull(time, target, style.spring),
                1 => motion.release(time, Release { target, speed: was.speed, spring: style.spring }),
                _ => motion.to(time, target, style),
            }
            let is = motion.sample(time);
            assert!((is.value - was.value).abs() < 1e-9, "{was:?} {is:?}");
            assert!((is.speed - was.speed).abs() < 1e-6 * (1. + was.speed.abs()), "{was:?} {is:?}");
            // Just after, it is still near: the moment itself is no exception.
            let soon = motion.sample(time + Duration::from_nanos(10)).value;
            assert!((soon - was.value).abs() < 1e-4, "{was:?} {soon}");
            assert_eq!(motion.target(), target);
            now += random.unit() * 0.4;
        }
        let end = at(now + 10.);
        assert!(motion.is_settled(end));
        assert_eq!(motion.sample(end).value, motion.target());
    }
}

#[test]
fn a_settled_motion_stays_and_an_unsettled_one_ends_without_a_step() {
    let mut random = Random(2);
    for _ in 0..500 {
        let mut motion = Motion::at(0.);
        let speed = random.unit() * 40. - 20.;
        motion.release(at(0.), Release { target: 1., speed, spring: Spring::lasting(0.1 + random.unit() * 0.4) });
        let end = (0..10_000).map(|i| f64::from(i) / 4000.).find(|t| motion.is_settled(at(*t))).unwrap();
        let last = motion.sample(at(end - 1. / 4000.)).value;
        assert!((last - 1.).abs() < 1e-4 * speed.abs().max(10.) / 10., "a step of {}", last - 1.);
        assert_eq!(motion.sample(at(end + random.unit())).value, 1.);
    }
}

#[test]
fn a_spring_from_rest_never_passes_its_target() {
    let mut motion = Motion::at(0.);
    motion.pull(at(0.), 1., Spring::MOVE);
    assert!((0..1000).all(|ms| motion.sample(at(f64::from(ms) / 1000.)).value <= 1.));
    let nearly = motion.sample(at(0.2213)).value;
    assert!((nearly - 0.99).abs() < 0.001, "{nearly}");
}

#[test]
fn the_same_target_again_leaves_a_motion_as_it_is() {
    let mut motion = Motion::at(0.);
    motion.to(at(0.), 1., Style::new(250, Curve::EaseOutCubic));
    let before = motion;
    motion.to(at(0.1), 1., Style::new(500, Curve::Linear));
    motion.pull(at(0.1), 1., Spring::QUICK);
    assert_eq!(motion, before);
}

#[test]
fn two_changes_of_mind_in_one_moment_are_one_curve() {
    let style = Style::new(250, Curve::EaseOutCubic);
    let mut twice = Motion::at(0.);
    twice.to(at(1.), 1., style);
    twice.to(at(1.), 2., style);
    let mut once = Motion::at(0.);
    once.to(at(1.), 2., style);
    assert_eq!(twice, once);
}

#[test]
fn twice_the_pace_is_there_in_half_the_time() {
    let slow = Style::new(400, Curve::EaseOutExpo);
    let motions = [(slow, 1.), (slow.at(Pace::new(2.)), 2.)].map(|(style, pace)| {
        let mut motion = Motion::at(0.);
        motion.to(at(0.), 1., style);
        let curve = motion.sample(at(0.12 / pace)).value;
        motion.to(at(0.12 / pace), 0., style);
        (curve, motion.sample(at(0.3 / pace)).value)
    });
    let [(curve, spring), (fast_curve, fast_spring)] = motions;
    assert!((curve - fast_curve).abs() < 1e-6 && (spring - fast_spring).abs() < 1e-6);
    assert!(spring > 0. && spring < curve);

    assert_eq!(slow.at(Pace::new(100.)), slow.at(Pace::new(4.)));
    let mut off = Motion::at(0.);
    off.to(at(0.), 1., slow.at(Pace::OFF));
    assert_eq!((off.sample(at(0.)).value, off.is_settled(at(0.))), (1., true));
    off.pull(at(0.), 2., Spring::MOVE.at(Pace::OFF));
    assert_eq!(off.sample(at(0.)).value, 2.);
}

#[test]
fn counting_from_another_zero_or_the_other_way_keeps_the_motion() {
    let mut motion = Motion::at(2.);
    motion.to(at(0.), 3., Style::new(250, Curve::EaseOutCubic));
    for interrupted in [false, true] {
        if interrupted {
            motion.to(at(0.1), 1., Style::new(250, Curve::EaseOutCubic));
        }
        let mut shifted = motion;
        shifted.shift(-1.);
        assert_eq!(shifted.target(), motion.target() - 1.);
        for ms in [0, 50, 110, 200, 900] {
            let (a, b) = (motion.sample(at(f64::from(ms) / 1000.)), shifted.sample(at(f64::from(ms) / 1000.)));
            assert!((a.value - 1. - b.value).abs() < 1e-12 && (a.speed - b.speed).abs() < 1e-9);
            let other = motion.mirrored().sample(at(f64::from(ms) / 1000.));
            assert!((a.value + other.value).abs() < 1e-12 && (a.speed + other.speed).abs() < 1e-9);
        }
    }
}

#[test]
fn a_thrown_place_leaves_with_the_hands_speed_and_turns_round_with_its_own() {
    let mut place = Place::at(100., 200.);
    place.throw(at(1.), (900., -300.), (400., 250.), Spring::with_omega(25.));
    let (x, y) = place.sample(at(1.));
    assert_eq!((x.value, x.speed, y.value, y.speed), (100., 900., 200., -300.));
    let was = place.sample(at(1.08));
    place.pull(at(1.08), (0., 0.), Spring::with_omega(14.));
    let is = place.sample(at(1.08));
    assert!((was.0.speed - is.0.speed).abs() < 1e-9 && (was.1.value - is.1.value).abs() < 1e-9);
    assert_eq!(place.target(), (0., 0.));
    let (x, y) = place.sample(at(3.));
    assert_eq!((x.value, y.value, place.is_settled(at(3.))), (0., 0., true));
}
