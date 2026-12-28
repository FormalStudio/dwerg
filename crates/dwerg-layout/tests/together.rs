//! Windows at a border that is pulled, whose apps take their time.

#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

mod common;

use std::time::Duration;

use common::{Random, w};
use dwerg_layout::{Point, Together};

fn at(x: u32) -> Point {
    Point::new(f64::from(x), 0.)
}

fn ms(ms: u64) -> Duration {
    Duration::from_millis(ms)
}

/// What was on the screen in each millisecond.
struct Pull {
    shown: Vec<f64>,
    /// How many sizes each app was sent.
    sent: Vec<usize>,
    /// The first moment at which every app had the last size, after the hand let go.
    settled: Option<usize>,
}

/// The border goes one pixel to the right in each millisecond for `long`. An app answers after its time, or never.
fn pull(answers: &[Option<u64>], long: u64) -> Pull {
    let mut border = Together::new((1..=answers.len() as u32).map(w), at(0));
    let mut owes: Vec<Option<(u64, Point)>> = vec![None; answers.len()];
    let mut has = vec![at(0); answers.len()];
    let mut pull = Pull { shown: Vec::new(), sent: vec![0; answers.len()], settled: None };
    for now in 0..long + 1000 {
        border.pull(at(now.min(long) as u32));
        for (i, owed) in owes.iter_mut().enumerate() {
            if let Some((_, what)) = owed.take_if(|(when, _)| *when <= now) {
                has[i] = what;
                border.answered(w(i as u32 + 1), ms(now));
            }
        }
        for (id, what) in border.next(ms(now)) {
            let i = id.raw() as usize - 1;
            assert_eq!(owes[i], None, "two sizes without an answer");
            owes[i] = Some((answers[i].map_or(u64::MAX, |after| now + after), what));
            pull.sent[i] += 1;
        }
        // Nobody who is in time is seen with another size than the border has.
        for (i, has) in has.iter().enumerate().filter(|(i, _)| answers[*i].is_some_and(|after| after < 100)) {
            assert!(has.x >= border.shown().x, "{i} at {now} has {has:?}, not {:?}", border.shown());
        }
        assert!(border.due().is_none_or(|due| due > ms(now)));
        let settled = now >= long && border.due().is_none() && border.shown() == at(long as u32);
        pull.settled = pull.settled.or(settled.then(|| (now - long) as usize));
        pull.shown.push(border.shown().x);
    }
    assert!(pull.shown.is_sorted(), "the border went back");
    assert_eq!(pull.shown.last(), Some(&(long as f64)));
    pull
}

/// How far the picture was behind the pointer at most, but for the first moments.
fn lag(pull: &Pull, long: usize) -> f64 {
    (200..long).map(|now| now as f64 - pull.shown[now]).fold(0., f64::max)
}

#[test]
fn the_border_is_as_far_behind_as_the_slowest_app_that_is_in_time() {
    let quick = pull(&[Some(0), Some(0)], 1000);
    assert!(lag(&quick, 1000) <= 2., "{}", lag(&quick, 1000));
    let slow = pull(&[Some(0), Some(50)], 1000);
    // Its answer, and what the pointer did while it drew.
    assert!((49. ..=101.).contains(&lag(&slow, 1000)), "{}", lag(&slow, 1000));
    assert_eq!(slow.sent[0], slow.sent[1]);
    assert!(slow.settled.unwrap() <= 101);
}

#[test]
fn one_window_can_follow_the_hand_without_queueing_sizes() {
    let mut border = Together::new([w(1)], at(0));
    for x in 1..=50 {
        border.pull(at(x));
        border.follow_hand();
        let sent = border.next(ms(x.into()));
        assert_eq!(sent.len(), usize::from(x == 1));
        assert_eq!(border.shown(), at(x));
        assert!(!border.fits(w(1)));
    }
    border.answered(w(1), ms(51));
    assert_eq!(border.next(ms(51)), [(w(1), at(50))]);
    assert_eq!(border.shown(), at(50));
    border.answered(w(1), ms(60));
    assert!(border.next(ms(60)).is_empty());
    assert!(border.fits(w(1)));
    assert_eq!(border.due(), None);
}

#[test]
fn nobody_waits_twice_for_an_app_that_is_late() {
    let late = pull(&[Some(10), Some(300)], 1000);
    // The first size went out at 1, and the next one 100 later.
    assert!(late.shown[100] == 0. && late.shown[111] == 101., "{:?}", &late.shown[90..120]);
    assert!(lag(&late, 1000) <= 22., "{}", lag(&late, 1000));
    // It gets the next size when it has answered the last.
    assert!(late.sent[1] <= 5 && late.sent[0] > 50, "{:?}", late.sent);
    assert!(late.settled.unwrap() <= 600);

    let never = pull(&[Some(10), None], 1000);
    // One that never answers is not waited for in the end either.
    assert_eq!((never.sent[1], never.settled), (1, Some(11)));
    assert!(lag(&never, 1000) <= 22., "{}", lag(&never, 1000));
}

#[test]
fn an_app_that_is_in_time_again_is_waited_for_again() {
    let mut border = Together::new([w(1), w(2)], at(0));
    border.pull(at(10));
    assert_eq!(border.next(ms(0)), [(w(1), at(10)), (w(2), at(10))]);
    assert_eq!(border.due(), Some(ms(100)));
    border.answered(w(1), ms(5));
    border.pull(at(20));
    assert_eq!((border.next(ms(5)), border.shown()), (vec![], at(0)));
    assert_eq!((border.next(ms(100)), border.shown()), (vec![(w(1), at(20))], at(10)));
    // Late, so it gets the size under way and nobody waits.
    border.answered(w(2), ms(150));
    assert_eq!(border.next(ms(150)), [(w(2), at(20))]);
    border.answered(w(2), ms(160));
    border.answered(w(1), ms(161));
    border.pull(at(30));
    assert_eq!((border.next(ms(161)).len(), border.shown()), (2, at(20)));
    border.answered(w(1), ms(162));
    assert_eq!((border.next(ms(162)), border.shown()), (vec![], at(20)));
    // One that is gone holds nobody up.
    border.remove(w(2));
    assert_eq!((border.next(ms(163)), border.shown(), border.due()), (vec![], at(30), None));
}

#[test]
fn any_mix_of_apps_ends_with_the_last_size() {
    let mut random = Random(5);
    for _ in 0..200 {
        let answers: Vec<_> = (0..1 + random.below(5)).map(|_| Some(u64::from(random.below(320)))).collect();
        let long = u64::from(random.below(500));
        let pull = pull(&answers, long);
        assert!(pull.settled.is_some_and(|after| after <= 660), "{answers:?} for {long}: {:?}", pull.settled);
    }
}
