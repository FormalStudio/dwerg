//! Displays that come and go in any order, with hands, keys and locks in between.

use dwerg_comp::control::{Command, Swipe};
use dwerg_test::Desk;

use super::{A, BLUE, key, ms};
use crate::windows::{app, client::App, window_at};

const DISPLAYS: u32 = 3;

struct Dice(u64);

impl Dice {
    fn below(&mut self, end: u32) -> u32 {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as u32 % end
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Link {
    Lit,
    Down,
    Comes,
}

/// Where each window is: the number of its display, or 0 without any, and its place there.
fn places(desk: &Desk) -> Vec<(u32, u32, [f64; 4])> {
    let report = desk.report();
    let on = |x: f64| report.outputs.get((x / 1280.) as usize).map_or(0, |output| output.number);
    let mut places: Vec<_> =
        report.places.iter().map(|(id, [x, y, w, h])| (*id, on(*x), [x % 1280., *y, *w, *h])).collect();
    places.sort_by_key(|(id, ..)| *id);
    places
}

fn windows(desk: &Desk, app: &mut App) {
    for display in 0..DISPLAYS {
        for i in 0..2 {
            desk.control(&Command::Pointer { x: f64::from(display) * 1280. + 700., y: 400. });
            let at = (f64::from(display) * 1280. + 100. + f64::from(i) * 150., 200. + f64::from(i) * 60.);
            window_at(desk, app, "app", at, (300, 200), BLUE);
        }
    }
}

#[test]
fn whatever_comes_and_goes_no_window_is_lost_and_all_go_back() {
    let desk = Desk::start(&["1280x800"; DISPLAYS as usize]);
    let mut app = app(&desk);
    windows(&desk, &mut app);
    desk.advance(ms(1000));
    let first = places(&desk);
    assert_eq!(first.iter().map(|(_, on, _)| *on).collect::<Vec<_>>(), [1, 1, 2, 2, 3, 3]);
    let mut dice = Dice(7);
    for row in 0..40 {
        let mut links = [Link::Lit; DISPLAYS as usize];
        // A hand moves the desktop.
        let mut hand = false;
        let mut locked = false;
        let mut done = Vec::new();
        for _ in 0..12 {
            let i = dice.below(DISPLAYS) as usize;
            let output = i as u32 + 1;
            let before = places(&desk);
            let report = desk.report();
            let below = report.outputs.get((report.pointer.0 / 1280.) as usize).map(|output| output.number);
            let event = match (dice.below(12), links[i]) {
                (0..5, Link::Lit) => {
                    links[i] = Link::Down;
                    Command::Lose { output }
                }
                (0..2, Link::Down) => {
                    links[i] = Link::Lit;
                    Command::Return { output }
                }
                (2..5, Link::Down) => {
                    links[i] = Link::Comes;
                    Command::ComeBack { output }
                }
                (0..1, Link::Comes) => {
                    links[i] = Link::Down;
                    Command::StayAway { output }
                }
                (1..5, Link::Comes) => {
                    // It has its first picture at the latest now.
                    desk.advance(ms(501));
                    links[i] = Link::Lit;
                    Command::Lit { output }
                }
                (5, _) => {
                    locked = !locked;
                    hand = false;
                    desk.swipe(Swipe::End { cancelled: true });
                    Command::Lock(locked)
                }
                (6, _) if !hand && !locked => {
                    hand = below.is_some();
                    desk.swipe(Swipe::Begin { fingers: 3 });
                    Command::Swipe(Swipe::Move { x: 0., y: -3. })
                }
                (7, _) => {
                    hand = false;
                    Command::Swipe(Swipe::End { cancelled: true })
                }
                (8, _) if !hand && !locked => {
                    key(&desk, A);
                    Command::PointerBy { x: 5., y: 0. }
                }
                _ => {
                    let wait = u64::from(dice.below(1200));
                    desk.advance(ms(wait));
                    Command::Pointer { x: desk.report().pointer.0, y: 400. }
                }
            };
            let is_pointer = matches!(event, Command::Pointer { .. });
            if !is_pointer {
                desk.control(&event);
            }
            done.push(event);
            let after = places(&desk);
            assert_eq!(after.len(), first.len(), "row {row}: {done:?}");
            if hand && below.is_some_and(|on| links[on as usize - 1] == Link::Lit) {
                assert_eq!(before, after, "row {row}: {done:?}");
            }
            for ((id, on, _), (_, was, _)) in after.iter().zip(&before) {
                let there = |on: u32| on == 0 || links[on as usize - 1] == Link::Lit;
                assert!(there(*on) || on == was, "row {row}: window {id} went to {on}, which is dark: {done:?}");
            }
        }
        desk.swipe(Swipe::End { cancelled: true });
        desk.control(&Command::Lock(false));
        for (i, link) in links.into_iter().enumerate() {
            let output = i as u32 + 1;
            match link {
                Link::Lit => {}
                Link::Down => drop(desk.control(&Command::Return { output })),
                Link::Comes => {
                    desk.advance(ms(501));
                    desk.control(&Command::Lit { output });
                }
            }
        }
        desk.advance(ms(3100));
        assert_eq!(places(&desk), first, "row {row}: {done:?}");
        let report = desk.report();
        assert_eq!(report.outputs.iter().map(|output| output.number).collect::<Vec<_>>(), [1, 2, 3]);
        app.sync();
    }
}
