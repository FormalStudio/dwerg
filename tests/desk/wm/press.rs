//! A press on a window that lies behind another.

use dwerg_comp::control::{Command, Touch};
use dwerg_test::Desk;

use super::{
    BLUE, GREEN, app, button, grab, ms, pointer,
    rules::{two, used_and_in_front},
};
use crate::windows::window_at;

const SUPER: u32 = 125;

#[test]
fn a_window_that_is_pressed_is_used_at_once_and_comes_to_the_front_at_the_release() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let _windows = two(&desk, &mut app);
    pointer(&desk, 150., 150.);
    button(&desk, true);
    assert_eq!(used_and_in_front(&desk), (1, "green"));
    desk.advance(ms(150));
    assert_eq!(used_and_in_front(&desk), (1, "green"));
    button(&desk, false);
    assert_eq!(used_and_in_front(&desk), (1, "blue"));
}

#[test]
fn a_window_whose_button_stays_down_comes_to_the_front_by_itself() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let _windows = two(&desk, &mut app);
    pointer(&desk, 150., 150.);
    button(&desk, true);
    desk.advance(ms(200));
    assert_eq!(used_and_in_front(&desk), (1, "blue"));
    button(&desk, false);
    assert_eq!(used_and_in_front(&desk), (1, "blue"));
}

#[test]
fn a_finger_is_like_a_button() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let _windows = two(&desk, &mut app);
    desk.control(&Command::Touch(Touch::Down { finger: 0, x: 150., y: 150. }));
    assert_eq!(used_and_in_front(&desk), (1, "green"));
    desk.control(&Command::Touch(Touch::Up { finger: 0 }));
    assert_eq!(used_and_in_front(&desk), (1, "blue"));
}

#[test]
fn a_window_that_is_taken_by_its_title_bar_comes_to_the_front_at_once() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let [blue, _green] = two(&desk, &mut app);
    grab(&desk, &mut app, &blue, 150., 110.);
    assert_eq!(used_and_in_front(&desk), (1, "blue"));
    button(&desk, false);

    // The same with the key that carries from anywhere.
    desk.control(&Command::Key { code: SUPER, pressed: true });
    pointer(&desk, 500., 200.);
    button(&desk, true);
    assert_eq!(used_and_in_front(&desk), (2, "green"));
    button(&desk, false);
    desk.control(&Command::Key { code: SUPER, pressed: false });
}

#[test]
fn a_window_that_opens_by_the_press_stays_in_front() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let _green = window_at(&desk, &mut app, "green", (100., 100.), (300, 200), GREEN);
    pointer(&desk, 150., 150.);
    button(&desk, true);
    let _blue = window_at(&desk, &mut app, "blue", (300., 100.), (300, 200), BLUE);
    assert_eq!(used_and_in_front(&desk), (2, "blue"));
    button(&desk, false);
    assert_eq!(used_and_in_front(&desk), (2, "blue"));
}

#[test]
fn a_pressed_window_that_closes_leaves_nothing_behind() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let [blue, _green] = two(&desk, &mut app);
    pointer(&desk, 150., 150.);
    button(&desk, true);
    blue.toplevel.destroy();
    blue.xdg.destroy();
    blue.surface.destroy();
    app.sync();
    desk.advance(ms(300));
    button(&desk, false);
    assert_eq!(used_and_in_front(&desk), (2, "green"));
}

#[test]
fn a_second_finger_has_a_time_of_its_own() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let _windows = two(&desk, &mut app);
    desk.control(&Command::Touch(Touch::Down { finger: 0, x: 550., y: 150. }));
    desk.advance(ms(150));
    desk.control(&Command::Touch(Touch::Down { finger: 1, x: 150., y: 150. }));
    desk.advance(ms(100));
    assert_eq!(used_and_in_front(&desk), (1, "green"));
    desk.advance(ms(100));
    assert_eq!(used_and_in_front(&desk), (1, "blue"));
}
