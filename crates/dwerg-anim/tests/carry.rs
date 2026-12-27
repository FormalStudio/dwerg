//! The carried object held against the prototype the film was made with, and its interruptions.

#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

use std::time::Duration;

use dwerg_anim::{Carry, Hand, Over, Pace, Time, Way};

#[allow(dead_code, clippy::all, clippy::unwrap_used, reason = "the prototype is a document, kept as it was filmed")]
#[rustfmt::skip]
#[path = "../../../docs/design/drag-and-drop/prototype/src/motion.rs"]
mod prototype;

use prototype::{FILES, Phase, Scene};

/// The prototype's own step.
const STEP: f32 = 1. / 480.;

fn at(seconds: f64) -> Time {
    Time::from_start(Duration::from_secs_f64(seconds))
}

fn wide((x, y): (f32, f32)) -> (f64, f64) {
    (f64::from(x), f64::from(y))
}

fn over(scene: &Scene) -> Over {
    match scene.over {
        prototype::Over::Own => Over::Nothing,
        prototype::Over::Folder => Over::Thing,
        prototype::Over::View => Over::Place,
        prototype::Over::Refuses => Over::Refused,
    }
}

fn middles(scene: &Scene) -> [(f64, f64); 3] {
    let tiles = if scene.inside { &scene.harbour } else { &scene.pictures };
    FILES.map(|name| wide(tiles.iter().find(|tile| tile.name == name).unwrap().centre()))
}

/// Plays the film's hand to ours, which hears of the pointer `rate` times a second and of all else when it happens, and
/// compares at `moments`.
fn play(rate: f64, moments: &[f64]) -> f64 {
    let mut scene = Scene::new();
    let mut hand = Hand::at(at(0.), f64::from(scene.pointer.0), f64::from(scene.pointer.1));
    let mut carry: Option<Carry> = None;
    let mut pressed = (0., 0.);
    let mut lay = [(0., 0.); 3];
    let mut worst: f64 = 0.;
    let mut events = 0.;
    let mut compared = 0;
    for step in 1..=(f64::from(prototype::LENGTH) * 480.) as u32 {
        let before = (scene.phase, over(&scene));
        let was = f64::from(step - 1) / 480.;
        let time = f64::from(step) / 480.;
        let from = wide(scene.pointer);
        scene.step(STEP);
        let to = wide(scene.pointer);
        let mut moved = |now, (x, y): (f64, f64)| {
            hand.moved(now, x, y);
            if let Some(carry) = &mut carry {
                carry.moved(now, x, y);
            }
        };
        // The prototype decides at the end of a step and moves its springs from the step's start.
        let decides = before != (scene.phase, over(&scene));
        let lets_go = before.0 == Phase::Carried && scene.phase != Phase::Carried;
        if lets_go {
            moved(at(time), to);
        } else if decides {
            moved(at(was), from);
        } else if time * rate >= events {
            events = (time * rate).floor() + 1.;
            moved(at(time), to);
        }
        if decides {
            match (before.0, scene.phase) {
                (Phase::Rest, Phase::Pressed) => {
                    pressed = to;
                    lay = middles(&scene);
                }
                (Phase::Pressed, Phase::Carried) => {
                    carry = Some(Carry::lift(at(was), hand, pressed, &lay, Pace::default()));
                }
                (Phase::Carried, Phase::SetDown) => {
                    carry.as_mut().unwrap().release(at(time), Way::SetDown, &middles(&scene));
                }
                (Phase::Carried, Phase::Home) => carry.as_mut().unwrap().release(at(time), Way::Home, &lay),
                _ => {}
            }
            if scene.phase == Phase::Carried {
                carry.as_mut().unwrap().over(at(was), over(&scene));
            }
        }
        if !moments.iter().any(|moment| (moment - time).abs() < 0.5 / 480.) {
            continue;
        }
        let mut carry = carry.unwrap();
        // It lets go with the hand of a step's end and flies through that step as well: its flight is one step ahead.
        let flies = matches!(scene.phase, Phase::SetDown | Phase::Home);
        let time = if flies { time + 1. / 480. } else { time };
        if !flies {
            // A frame is drawn with the pointer of its own moment.
            carry.moved(at(time), to.0, to.1);
        }
        for i in 0..3 {
            let (sheet, theirs) = (carry.sheet(i, at(time)), scene.sheets[i]);
            let (x, y) = wide(scene.sheet_centre(i));
            let off = (sheet.x - x).hypot(sheet.y - y);
            // A picture is 96 px at most, and so is what a wrong scale can move.
            let scale = (sheet.scale - f64::from(theirs.scale)).abs() * 96.;
            // The shadow is 18 px down at full height.
            let height = (sheet.height - f64::from(theirs.height)).abs() * 18.;
            let apart = (sheet.apart - f64::from(theirs.apart)).abs();
            worst = worst.max(off).max(scale).max(height).max(apart);
            assert!(
                off < 0.1 && scale < 0.1 && height < 0.1 && apart < 0.1,
                "sheet {i} at {time} and {rate} Hz: {off} {scale} {height} {apart}"
            );
        }
        // The circle is 23 px. It starts when the second sheet arrives, which the prototype sees up to a step off.
        let badge = [-1.5, 0., 1.5].map(|steps| carry.badge(at(time + steps / 480.)) * 23.);
        let theirs = f64::from(scene.badge.x) * 23.;
        let (least, most) = badge.into_iter().fold((f64::MAX, f64::MIN), |(a, b), v| (a.min(v), b.max(v)));
        assert!(theirs > least - 0.1 && theirs < most + 0.1, "badge at {time}: {theirs} {badge:?}");
        assert!((carry.opacity(at(time)) - f64::from(scene.opacity.x)).abs() < 0.004, "opacity at {time}");
        compared += 1;
    }
    assert_eq!(compared, moments.len());
    worst
}

/// Both drags of the film: gathering, over the clocks that refuse, over the folder, into it and set down; then
/// away again, refused and home.
const MOMENTS: [f64; 20] =
    [1.05, 1.15, 1.25, 1.4, 1.6, 1.9, 2.1, 2.3, 2.5, 2.7, 3.1, 3.5, 3.7, 3.9, 4.0, 4.05, 5.7, 6.0, 6.45, 6.6];

#[test]
fn the_carried_object_is_the_prototypes_within_a_tenth_of_a_pixel_at_60_hz() {
    println!("worst {}", play(60., &MOMENTS));
}

#[test]
fn the_carried_object_is_the_prototypes_within_a_tenth_of_a_pixel_at_165_hz() {
    println!("worst {}", play(165., &MOMENTS));
}

fn held() -> Carry {
    let hand = Hand::at(at(0.), 510., 520.);
    let mut carry =
        Carry::lift(at(0.), hand, (500., 510.), &[(490., 500.), (620., 500.), (350., 650.)], Pace::default());
    for i in 1..=60 {
        carry.moved(at(f64::from(i) / 120.), 510. + 6. * f64::from(i), 520. - 2. * f64::from(i));
    }
    carry
}

#[test]
fn the_first_frame_has_everything_where_it_lay() {
    let middles = [(490., 500.), (620., 500.), (350., 650.)];
    let carry = Carry::lift(at(0.), Hand::at(at(0.), 510., 520.), (500., 510.), &middles, Pace::default());
    for (i, middle) in middles.into_iter().enumerate() {
        let sheet = carry.sheet(i, at(0.));
        assert!((sheet.x - middle.0).hypot(sheet.y - middle.1) < 1e-9);
        assert_eq!((sheet.scale, sheet.height), (1., 0.));
    }
    assert_eq!((carry.badge(at(0.)), carry.sheets()), (0., 3));
}

#[test]
fn what_is_held_has_no_lag() {
    let mut carry = held();
    let before = carry.sheet(0, at(0.6));
    carry.moved(at(0.6), 1000., 300.);
    let after = carry.sheet(0, at(0.6));
    assert!((after.x - before.x - (1000. - 870.)).abs() < 1e-9 && (after.y - before.y - (300. - 400.)).abs() < 1e-9);
}

#[test]
fn neither_a_release_nor_a_catch_makes_a_sheet_jump() {
    let near = |a: &Carry, b: &Carry, now: Time| {
        for i in 0..3 {
            let (a, b) = (a.sheet(i, now), b.sheet(i, now));
            assert!((a.x - b.x).hypot(a.y - b.y) < 1e-9 && (a.scale - b.scale).abs() < 1e-9, "{a:?} {b:?}");
            assert!((a.height - b.height).abs() < 1e-9);
        }
        for ms in [0, 1] {
            let (a, b) = (a.badge(now), b.badge(now + Duration::from_millis(ms)));
            assert!((a - b).abs() < 0.03, "the count goes from {a} to {b} at {now:?} in {ms} ms");
        }
    };
    let places = [(100., 100.), (400., 100.), (700., 100.)];
    for way in [Way::SetDown, Way::Home] {
        for ms in [0, 40, 120, 250, 400] {
            let mut carry = held();
            let mut before = carry;
            carry.release(at(0.5), way, &places);
            near(&before, &carry, at(0.5));
            let now = at(0.5 + f64::from(ms) / 1000.);
            before = carry;
            let top = carry.sheet(0, now);
            let mut hand = Hand::at(now, top.x + 9., top.y - 4.);
            carry.catch(now, hand);
            near(&before, &carry, now);
            // The point that was pressed stays under the hand.
            let later = now + Duration::from_millis(500);
            hand.moved(later, top.x + 300., top.y);
            carry.moved(later, top.x + 300., top.y);
            let (sheet, x) = (carry.sheet(0, later), hand.position().0);
            assert!((x - sheet.x - 9. * sheet.scale / top.scale).abs() < 0.05, "{} {}", x - sheet.x, sheet.scale);
        }
    }
}

#[test]
fn the_count_waits_for_the_second_sheet_at_any_pace() {
    let far = [(500., 500.), (4500., 500.)];
    let gathers = |carry: &Carry, start: f64, pace: f64| {
        for ms in 0..5000 {
            let now = at(start + f64::from(ms) / 1000.);
            let (badge, apart) = (carry.badge(now), carry.sheet(1, now).apart);
            assert!(apart < 27. || badge == 0., "{badge} after {ms} ms at pace {pace}, {apart} px away");
        }
        assert!(carry.badge(at(start + 5.)) == 1. && carry.is_settled(at(start + 5.)), "pace {pace}");
    };
    for pace in [0.25, 1., 4.] {
        let mut carry = Carry::lift(at(0.), Hand::at(at(0.), 500., 500.), (500., 500.), &far, Pace::new(pace));
        assert!(!carry.is_settled(at(0.)));
        gathers(&carry, 0., pace);
        carry.release(at(6.), Way::Home, &far);
        carry.catch(at(12.), Hand::at(at(12.), 500., 500.));
        gathers(&carry, 12., pace);
    }
}

#[test]
fn a_released_object_lands_and_rests() {
    let mut carry = held();
    carry.release(at(0.5), Way::SetDown, &[(100., 100.)]);
    assert!(!carry.has_landed(0, at(0.52)) && !carry.is_settled(at(0.52)));
    let end = at(2.);
    assert!((0..3).all(|i| carry.has_landed(i, end)) && carry.is_settled(end));
    let sheet = carry.sheet(2, end);
    assert_eq!((sheet.x, sheet.y, sheet.scale, sheet.height), (100., 100., 1., 0.));
}

#[test]
fn without_motion_the_object_is_in_the_stack_at_once() {
    let hand = Hand::at(at(0.), 510., 520.);
    let mut carry = Carry::lift(at(0.), hand, (500., 510.), &[(490., 500.), (900., 900.)], Pace::OFF);
    let sheet = carry.sheet(1, at(0.));
    assert_eq!((sheet.apart, sheet.scale, carry.badge(at(0.))), (0., 1.06, 1.));
    carry.release(at(0.), Way::Home, &[(490., 500.), (900., 900.)]);
    let sheet = carry.sheet(1, at(0.));
    assert_eq!((sheet.x, sheet.y, carry.is_settled(at(0.))), (900., 900., true));
}

#[test]
fn the_speed_of_a_hand_does_not_depend_on_the_rate_of_its_events() {
    let speed = |rate: u32| {
        let mut hand = Hand::at(at(0.), 0., 0.);
        for i in 1..=rate / 5 {
            let t = f64::from(i) / f64::from(rate);
            hand.moved(at(t), 2000. * t * t, 0.);
        }
        hand
    };
    let (slow, fast) = (speed(60), speed(1000));
    assert!((slow.speed(at(0.2)).0 - fast.speed(at(0.2)).0).abs() < 5.);
    assert!(fast.speed(at(0.5)).0.abs() < 0.01, "it stands still by now");
}

#[test]
fn what_hangs_comes_in_at_its_point_and_is_as_large_as_it_was_made() {
    let mut carry = Carry::hang(at(0.), Hand::at(at(0.), 300., 200.), Pace::default());
    let first = carry.sheet(0, at(0.));
    assert_eq!((first.x, first.y, first.scale, first.height), (300., 200., 0.92, 0.));
    assert_eq!(carry.opacity(at(0.)), 0.);
    carry.moved(at(0.05), 340., 200.);
    let moved = carry.sheet(0, at(0.05));
    assert_eq!((moved.x, moved.y), (340., 200.), "it is under the hand while it comes in");
    carry.over(at(0.5), Over::Place);
    let there = carry.sheet(0, at(1.));
    assert!((there.scale - 1.).abs() < 1e-3 && there.height == 0. && carry.opacity(at(1.)) > 0.999, "{there:?}");
    carry.over(at(1.), Over::Refused);
    let refused = carry.sheet(0, at(2.));
    assert!((refused.scale - 0.86).abs() < 1e-3 && (carry.opacity(at(2.)) - 0.72).abs() < 1e-3, "{refused:?}");
    assert_eq!((refused.x, refused.y), (340., 200.), "it gets smaller around its point");
    carry.release(at(2.), Way::Home, &[(300., 200.)]);
    let home = carry.sheet(0, at(4.));
    assert!(carry.has_landed(0, at(4.)) && (home.scale - 1.).abs() < 1e-3 && carry.opacity(at(4.)) > 0.999);
}

#[test]
fn what_hangs_is_there_at_once_without_motion() {
    let carry = Carry::hang(at(0.), Hand::at(at(0.), 300., 200.), Pace::OFF);
    assert_eq!((carry.sheet(0, at(0.)).scale, carry.opacity(at(0.))), (1., 1.));
}
