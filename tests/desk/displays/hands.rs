//! Nothing moves under a hand that has a window, a border, an object of the shell, or the desktop itself.

use dwerg_comp::control::{Command, Swipe};
use dwerg_test::Desk;

use super::{
    BLUE, LEFT,
    comes::{GREEN, PAPER, bar, come, count, outputs, pictures, stage},
    ms, on, two,
};
use crate::windows::{
    app,
    client::{App, Window},
    rgba, window_at,
};

const RED: u32 = 0xffe0_1b24;

/// Takes a window of 300 by 200 at 100, 300 of the first display with the pointer.
fn take(desk: &Desk, app: &mut App) -> Window {
    let window = window_at(desk, app, "held", (100., 300.), (300, 200), RED);
    desk.control(&Command::Pointer { x: 200., y: 400. });
    desk.control(&Command::Button { code: LEFT, pressed: true });
    app.sync();
    window.toplevel._move(&app.seat, app.serial(&app.pointer));
    app.sync();
    desk.control(&Command::Pointer { x: 300., y: 400. });
    window
}

fn let_go(desk: &Desk) {
    desk.control(&Command::Button { code: LEFT, pressed: false });
}

fn swipe(desk: &Desk) {
    desk.swipe(Swipe::Begin { fingers: 3 });
    desk.swipe(Swipe::Move { x: 0., y: -60. });
}

fn lift(desk: &Desk) {
    desk.swipe(Swipe::End { cancelled: false });
}

#[test]
fn what_was_on_a_display_that_is_gone_comes_once_the_hand_has_let_go() {
    for swipes in [false, true] {
        let (desk, _app, _window) = two();
        let mut other = app(&desk);
        let _held = (!swipes).then(|| take(&desk, &mut other));
        if swipes {
            swipe(&desk);
        }
        desk.control(&Command::Lose { output: 2 });
        desk.advance(ms(5000));
        assert_eq!((on(&desk), outputs(&desk)), (2, vec![1, 2]), "swipes: {swipes}");
        if swipes {
            lift(&desk)
        } else {
            let_go(&desk)
        }
        assert_eq!((on(&desk), outputs(&desk)), (1, vec![1]), "swipes: {swipes}");
    }
}

#[test]
fn a_display_that_is_back_before_the_hand_lets_go_was_never_gone() {
    let (desk, _app, _window) = two();
    let mut other = app(&desk);
    let _held = take(&desk, &mut other);
    desk.control(&Command::Lose { output: 2 });
    desk.advance(ms(5000));
    desk.control(&Command::Return { output: 2 });
    let_go(&desk);
    desk.advance(ms(5000));
    assert_eq!((on(&desk), outputs(&desk)), (2, vec![1, 2]));
    // The next loss waits as long as any.
    desk.control(&Command::Lose { output: 2 });
    desk.advance(ms(1400));
    assert_eq!(on(&desk), 2);
    desk.advance(ms(200));
    assert_eq!(on(&desk), 1);
}

#[test]
fn a_display_that_goes_again_under_the_same_hand_is_a_new_loss() {
    let (desk, _app, _window) = two();
    let mut other = app(&desk);
    let _held = take(&desk, &mut other);
    desk.control(&Command::Lose { output: 2 });
    desk.advance(ms(5000));
    desk.control(&Command::Return { output: 2 });
    desk.advance(ms(5000));
    desk.control(&Command::Lose { output: 2 });
    desk.advance(ms(100));
    let_go(&desk);
    assert_eq!(on(&desk), 2, "the wait has only begun");
    desk.advance(ms(1500));
    assert_eq!(on(&desk), 1);
}

#[test]
fn a_window_in_the_hand_goes_along_with_the_display_it_is_on() {
    let (desk, _app, _window) = two();
    desk.control(&Command::Pointer { x: 1700., y: 400. });
    let mut other = app(&desk);
    let _held = take(&desk, &mut other);
    desk.control(&Command::Pointer { x: 1800., y: 400. });
    desk.control(&Command::Lose { output: 2 });
    desk.advance(ms(1600));
    assert_eq!((on(&desk), outputs(&desk)), (1, vec![1]));
    let last = |desk: &Desk| desk.report().places.iter().max_by_key(|(id, _)| *id).unwrap().1;
    let was = last(&desk);
    desk.control(&Command::PointerBy { x: 0., y: 50. });
    desk.advance(ms(500));
    assert_eq!(last(&desk)[1], was[1] + 50., "the hand still has it");
    let_go(&desk);
}

#[test]
fn a_display_is_lit_while_a_hand_holds_something_and_has_its_windows_after_that() {
    let (desk, mut shell) = stage();
    let mut other = app(&desk);
    let _held = take(&desk, &mut other);
    come(&desk, "800x600");
    let panel = bar(&mut shell);
    shell.fill(&panel, (800, 32), GREEN);
    assert_eq!(pictures(&desk), [(2, true)]);
    desk.control(&Command::Lit { output: 2 });
    desk.advance(ms(1000));
    assert_eq!((outputs(&desk), count(&mut other)), (vec![1], 1));
    // What the shell has for it is seen all the same.
    shell.fill(&panel, (800, 32), BLUE);
    desk.advance(ms(100));
    let picture = desk.capture(2);
    assert_eq!([picture.at(400, 10), picture.at(400, 300)], [BLUE, PAPER].map(rgba));
    let_go(&desk);
    assert_eq!((outputs(&desk), count(&mut other)), (vec![1, 2], 2));
}

#[test]
fn a_display_that_comes_and_goes_under_a_hand_leaves_nothing() {
    let (desk, mut shell) = stage();
    let mut other = app(&desk);
    let _held = take(&desk, &mut other);
    for _ in 0..3 {
        come(&desk, "800x600");
        let panel = bar(&mut shell);
        shell.fill(&panel, (800, 32), GREEN);
        pictures(&desk);
        let number = desk.report().first_pictures.last().unwrap().0;
        desk.control(&Command::Lit { output: number });
        desk.advance(ms(100));
        desk.control(&Command::Lose { output: number });
        shell.sync();
        assert!(shell.last(&panel.role, "Finished").is_some());
    }
    let_go(&desk);
    desk.advance(ms(2000));
    assert_eq!((outputs(&desk), count(&mut other)), (vec![1], 1));
    assert_eq!(desk.report().surfaces.len(), 1);
}

#[test]
fn a_lock_ends_what_a_hand_holds_up() {
    let (desk, mut shell) = stage();
    let mut other = app(&desk);
    let _held = take(&desk, &mut other);
    come(&desk, "800x600");
    let panel = bar(&mut shell);
    shell.fill(&panel, (800, 32), GREEN);
    pictures(&desk);
    desk.control(&Command::Lit { output: 2 });
    assert_eq!(outputs(&desk), [1]);
    desk.control(&Command::Lock(true));
    assert_eq!(outputs(&desk), [1, 2]);
    assert_eq!(desk.report().locked, (true, false), "both have yet to show it");
    desk.frame();
    assert_eq!(desk.report().locked, (true, true));
    // The desktop's own colour, for there is no wallpaper. The bar is under it.
    let shown = desk.capture(2);
    let ground = shown.at(400, 300);
    assert_ne!(ground, rgba(GREEN));
    // Dimmed, that colour lies between two of the display, which take turns.
    let is_ground = |(x, y)| shown.at(x, y).iter().zip(ground).all(|(is, ground)| is.abs_diff(ground) <= 1);
    assert!([(0, 0), (799, 0), (0, 599), (799, 599)].into_iter().all(is_ground));
}
