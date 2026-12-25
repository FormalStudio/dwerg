//! Sets of displays that a program tries, and what the monitors offer it.

use dwerg_comp::control::Command;
use dwerg_test::Desk;

use super::{comes::outputs, ms, on, two};

const SMALL: &str = "[[display]]\nmodel = 'Headless 1'\nmode = '800x600'\n";
const OFF: &str = "[[display]]\nmodel = 'Headless 2'\nuse = 'off'\n";

fn say(desk: &Desk, toml: &str) {
    desk.control(&Command::Settings { toml: toml.into() });
}

/// Tries a set, and says whether it is in force, or could be.
fn is_tried(desk: &Desk, toml: &str, test: bool) -> bool {
    let before = desk.report().decided.len();
    desk.control(&Command::TryDisplays { toml: toml.into(), test });
    let decided = desk.report().decided;
    assert_eq!(decided.len(), before + 1, "{decided:?}");
    decided[before].is_ok()
}

/// The size that each monitor shows, or none.
fn sizes(desk: &Desk) -> Vec<Option<(i32, i32)>> {
    let size = |offer: dwerg_comp::control::Offer| {
        assert_eq!(offer.mode.is_some(), offer.shown);
        offer.mode.map(|at| (offer.modes[at].0, offer.modes[at].1))
    };
    desk.report().offers.into_iter().map(size).collect()
}

const BOTH: [Option<(i32, i32)>; 2] = [Some((1280, 800)); 2];

#[test]
fn a_set_is_in_force_whole_until_the_settings_say_something_else() {
    let (desk, _app, _window) = two();
    assert!(is_tried(&desk, &format!("{SMALL}{OFF}"), true));
    assert_eq!((sizes(&desk), on(&desk)), (BOTH.to_vec(), 2), "it was only a question");
    assert!(is_tried(&desk, &format!("{SMALL}{OFF}"), false));
    assert_eq!((sizes(&desk), outputs(&desk)), (vec![Some((800, 600)), None], vec![1]));
    desk.advance(ms(1000));
    assert_eq!(on(&desk), 1);
    // The layout of its windows is no part of what was tried.
    say(&desk, "[[display]]\nmodel = 'Headless 1'\nlayout = 'dwindle'");
    assert_eq!(sizes(&desk), [Some((800, 600)), None]);
    say(&desk, "[[display]]\nmodel = 'Headless 1'\nmode = '1024x768'");
    assert_eq!(sizes(&desk), [Some((1024, 768)), Some((1280, 800))]);
    desk.advance(ms(1000));
    assert_eq!(on(&desk), 2, "its window goes back");
}

#[test]
fn after_a_refusal_everything_is_as_it_was() {
    let desk = Desk::start(&["1280x800", "1280x800+refuses=800x600+drops=1024x768"]);
    let two = |what: &str| format!("{SMALL}[[display]]\nmodel = 'Headless 2'\n{what}\n");
    for wrong in ["mode = '800x600'", "mode = '1024x768'", "mode = '640x480'", "rate = 75"] {
        assert!(!is_tried(&desk, &two(wrong), false), "{wrong}");
        assert_eq!(sizes(&desk), BOTH, "{wrong}");
    }
    let off = "[[display]]\nmodel = 'Headless 1'\nuse = 'off'\n";
    assert!(!is_tried(&desk, &format!("{off}{OFF}"), false), "no display is used");
    // What was in force before is, and not what the settings say.
    assert!(is_tried(&desk, SMALL, false));
    assert!(!is_tried(&desk, &format!("{OFF}[[display]]\nmodel = 'Headless 1'\nmode = '1x1'"), false));
    assert_eq!(sizes(&desk), [Some((800, 600)), Some((1280, 800))]);
}
