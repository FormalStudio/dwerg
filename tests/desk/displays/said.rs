//! What the settings say of single displays: scale, place, which one is primary and which one is not used.

use dwerg_comp::control::Command;
use dwerg_test::Desk;

use super::{
    SUPER,
    comes::{come, outputs, pictures, stage},
    key, ms, on, place, two,
};

const TWO: u32 = 3;

fn say(desk: &Desk, toml: &str) {
    desk.control(&Command::Settings { toml: toml.into() });
}

fn scales(desk: &Desk) -> Vec<f64> {
    desk.report().outputs.iter().map(|output| output.scale).collect()
}

#[test]
fn a_display_has_its_scale_and_its_place_at_once_and_a_window_stays_on_it() {
    let (desk, _app, _window) = two();
    let [x, y, ..] = place(&desk);
    let first = "[[display]]\nmodel = 'Headless 1'\nplace = [0, 0]\n";
    say(&desk, &format!("{first}[[display]]\nmodel = 'Headless 2'\nplace = [0, -800]"));
    desk.advance(ms(1000));
    // The desktop begins with the upper one now.
    assert_eq!(place(&desk)[..2], [x - 1280., y]);
    assert!(desk.capture(2).bounds([0x35, 0x84, 0xe4, 0xff]).is_some());
    desk.control(&Command::Pointer { x: 100., y: 799. });
    desk.control(&Command::PointerBy { x: 0., y: 200. });
    assert!(desk.report().pointer.1 > 800., "the pointer goes from one to the other");

    say(&desk, &format!("{first}[[display]]\nmodel = 'Headless 2'\nplace = [1280, 0]\nscale = 1.6"));
    desk.advance(ms(1000));
    assert_eq!((scales(&desk), on(&desk)), (vec![1., 1.6], 2));
    say(&desk, "");
    desk.advance(ms(1000));
    assert_eq!((scales(&desk), on(&desk)), (vec![1., 1.], 2));
}

#[test]
fn a_display_that_comes_is_lit_at_its_own_scale() {
    let (desk, _shell) = stage();
    say(&desk, "[[display]]\nmodel = 'Headless 2'\nscale = 2.0\nplace = [-400, 0]");
    come(&desk, "800x600");
    desk.advance(ms(600));
    assert_eq!(pictures(&desk).len(), 1);
    desk.control(&Command::Lit { output: 2 });
    assert_eq!((outputs(&desk), scales(&desk)), (vec![1, 2], vec![1., 2.]));
    desk.control(&Command::Pointer { x: 0., y: 0. });
    desk.control(&Command::PointerBy { x: 5000., y: 0. });
    assert_eq!(desk.report().pointer.0.floor(), 1679., "both are as wide as they are drawn");
}

#[test]
fn the_primary_display_is_the_one_in_the_settings_while_it_is_there() {
    let (desk, _app, _window) = two();
    let is_seen = |display| {
        desk.advance(ms(1000));
        desk.capture(display).bounds([0x35, 0x84, 0xe4, 0xff]).is_some()
    };
    let next = || {
        desk.control(&Command::Key { code: SUPER, pressed: true });
        key(&desk, TWO);
        desk.control(&Command::Key { code: SUPER, pressed: false });
    };
    let primary =
        "[[display]]\nmodel = 'Headless 9'\nprimary = true\n[[display]]\nmodel = 'Headless 2'\nprimary = true";
    // The numbers are the first display's, and the window is on the other one's own workspace.
    next();
    assert!(is_seen(2));
    say(&desk, primary);
    assert!(is_seen(1) && !is_seen(2), "the two change places");
    desk.control(&Command::Lose { output: 2 });
    desk.advance(ms(2000));
    desk.control(&Command::Return { output: 2 });
    assert!(is_seen(1) && !is_seen(2), "it is that again when it is back");
    say(&desk, "");
    assert!(is_seen(2) && !is_seen(1));
}

#[test]
fn nobody_waits_for_a_display_that_the_settings_put_out() {
    let (desk, _app, _window) = two();
    desk.control(&Command::Lose { output: 2 });
    assert_eq!((on(&desk), outputs(&desk)), (2, vec![1, 2]));
    say(&desk, "[[display]]\nmodel = 'Headless 2'\nuse = 'off'");
    assert_eq!((on(&desk), outputs(&desk)), (1, vec![1]));
}
