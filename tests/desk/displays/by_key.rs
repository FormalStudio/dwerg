//! How the displays are used, by the key that goes through the ways and by what the shell asks for.

use dwerg_comp::control::Command;
use dwerg_protocol::client::dwerg_desktop_v1::{Arrangement, DwergDesktopV1};
use dwerg_test::{Desk, Role};

use super::{LEFT, RED, SUPER, key, ms};
use crate::windows::{
    client::{App, Part},
    shell,
};

const P: u32 = 25;
const T: u32 = 20;
const TAB: u32 = 15;
const ESCAPE: u32 = 1;
const ENTER: u32 = 28;
const LEFT_ARROW: u32 = 105;
const RIGHT_ARROW: u32 = 106;
const SWITCHES: u32 = 227;
const SIZE: (i32, i32) = (200, 40);
const PANEL: &str = "640x480+notch=60x20";
const TWO: [&str; 2] = ["1280x800", "800x600"];

/// The displays, and a shell with a surface for the choice.
struct Keys {
    desk: Desk,
    shell: App,
    model: DwergDesktopV1,
    part: Part,
}

impl Keys {
    fn new(outputs: &[&str]) -> Self {
        let desk = Desk::start(outputs);
        desk.control(&Command::LockProgram(vec!["true".into()]));
        let mut shell = shell(&desk);
        let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
        let part = shell.part(Role::Switcher, "displays", None, SIZE);
        shell.fill(&part, SIZE, RED);
        shell.sync();
        Self { desk, shell, model, part }
    }

    fn say(&self, toml: &str) {
        self.desk.control(&Command::Settings { toml: toml.into() });
    }

    fn hold(&self, pressed: bool) {
        self.desk.control(&Command::Key { code: SUPER, pressed });
    }

    /// Holds Super, presses these keys one after the other, and lets go.
    fn choose(&mut self, codes: &[u32]) {
        self.hold(true);
        codes.iter().for_each(|code| key(&self.desk, *code));
        self.hold(false);
        self.rest();
    }

    /// Has the shell draw, and all that goes on come to its end. No key is waited for as long.
    fn rest(&mut self) {
        for _ in 0..3 {
            self.shell.sync();
            self.desk.advance(ms(400));
        }
    }

    /// What was selected on the way: the numbers of the ways, in the order they were gone through.
    fn selected(&mut self) -> Vec<String> {
        self.shell.sync();
        let all = self.shell.told(&self.model).into_iter().filter(|told| told.starts_with("DisplaysSelected"));
        let all = all.map(|told| told.split("Value(").nth(1).unwrap().split(')').next().unwrap().to_owned()).collect();
        self.shell.forget();
        all
    }

    /// Which displays are lit, and which are a part of the desktop.
    fn used(&self) -> (Vec<u32>, Vec<u32>) {
        let report = self.desk.report();
        let lit = report.offers.iter().filter(|offer| offer.mode.is_some()).map(|offer| offer.number).collect();
        (lit, report.outputs.iter().map(|output| output.number).collect())
    }

    fn is_open(&self) -> bool {
        self.desk.report().surfaces.iter().any(|surface| surface.name == "displays" && surface.open)
    }

    fn draw(&mut self) {
        self.shell.sync();
        self.part.role.ready(self.shell.serial(&self.part.role));
        self.shell.fill(&self.part, SIZE, RED);
    }

    /// Holds Super and has the ways on the screen, with the next one selected.
    fn begin(&mut self) {
        self.hold(true);
        key(&self.desk, P);
        self.draw();
        self.desk.advance(ms(200));
        assert!(self.is_open());
    }
}

const MIRRORED: ([u32; 2], [u32; 1]) = ([1, 2], [1]);
const JOINED: ([u32; 2], [u32; 2]) = ([1, 2], [1, 2]);

fn are<const A: usize, const B: usize>((lit, used): ([u32; A], [u32; B])) -> (Vec<u32>, Vec<u32>) {
    (lit.into(), used.into())
}

#[test]
fn the_displays_change_once_when_the_key_is_let_go() {
    let mut keys = Keys::new(&TWO);
    // They are joined to begin with, so what comes after that is the first.
    keys.hold(true);
    for _ in 0..5 {
        key(&keys.desk, P);
        keys.rest();
        assert_eq!(keys.used(), are(JOINED), "on the way through");
    }
    assert_eq!(keys.selected(), ["Others", "Main", "Mirror", "Join", "Others"]);
    keys.hold(false);
    keys.rest();
    assert_eq!(keys.used(), are(([2], [2])));
    // It goes on from there.
    keys.choose(&[P]);
    assert_eq!((keys.selected(), keys.used()), (vec!["Main".into()], are(([1], [1]))));
    keys.choose(&[P]);
    assert_eq!((keys.selected(), keys.used()), (vec!["Mirror".into()], are(MIRRORED)));
    keys.choose(&[P]);
    assert_eq!((keys.selected(), keys.used()), (vec!["Join".into()], are(JOINED)));
}

#[test]
fn the_arrows_go_both_ways_and_round_the_other_way_from_the_right() {
    let mut keys = Keys::new(&TWO);
    let arrows = [P, LEFT_ARROW, LEFT_ARROW, RIGHT_ARROW, ESCAPE];
    keys.choose(&arrows);
    assert_eq!(keys.selected(), ["Others", "Join", "Mirror", "Join"]);
    keys.model.set_direction(1);
    keys.shell.sync();
    keys.choose(&arrows);
    assert_eq!(keys.selected(), ["Others", "Main", "Mirror", "Main"]);
    keys.model.set_direction(0);
    keys.shell.sync();
    keys.choose(&arrows[..2]);
    assert_eq!((keys.selected().len(), keys.used()), (2, are(JOINED)), "that is how they were");
}

#[test]
fn escape_and_a_lost_key_and_the_lock_and_a_press_beside_it_change_nothing() {
    let mut keys = Keys::new(&TWO);
    type End<'a> = (&'a str, &'a dyn Fn(&Keys));
    let ends: [End<'_>; 4] = [
        ("escape", &|keys| key(&keys.desk, ESCAPE)),
        ("lost", &|keys| drop(keys.desk.control(&Command::KeyLost { code: SUPER }))),
        ("lock", &|keys| drop(keys.desk.control(&Command::Lock(true)))),
        ("press", &|keys| {
            keys.desk.control(&Command::Pointer { x: 10., y: 780. });
            for pressed in [true, false] {
                keys.desk.control(&Command::Button { code: LEFT, pressed });
            }
        }),
    ];
    for (how, end) in ends {
        keys.begin();
        end(&keys);
        assert!(!keys.is_open(), "{how}");
        keys.hold(false);
        keys.desk.control(&Command::Lock(false));
        keys.rest();
        assert_eq!(keys.used(), are(JOINED), "{how}");
    }
}

#[test]
fn a_click_takes_the_one_it_is_on_and_not_the_selected_one() {
    let mut keys = Keys::new(&TWO);
    keys.begin();
    keys.model.set_displays(Arrangement::Mirror);
    keys.shell.sync();
    assert!(!keys.is_open());
    keys.hold(false);
    keys.rest();
    assert_eq!(keys.used(), are(MIRRORED));
}

#[test]
fn with_one_display_the_key_does_nothing() {
    let mut keys = Keys::new(&["1280x800"]);
    keys.choose(&[P, P]);
    key(&keys.desk, SWITCHES);
    keys.model.set_displays(Arrangement::Others);
    keys.rest();
    keys.rest();
    assert_eq!((keys.selected(), keys.used()), (vec![], are(([1], [1]))));
    assert_eq!(keys.shell.last(&keys.part.role, "Update"), None, "it is not even asked for a picture");
}

#[test]
fn the_key_of_the_keyboard_alone_leaves_time_for_another_press() {
    let mut keys = Keys::new(&TWO);
    key(&keys.desk, SWITCHES);
    keys.draw();
    keys.desk.advance(ms(1000));
    assert!(keys.is_open());
    key(&keys.desk, SWITCHES);
    keys.draw();
    keys.desk.advance(ms(1400));
    assert!(keys.is_open(), "as long as after the first press");
    assert_eq!(keys.used(), are(JOINED));
    keys.desk.advance(ms(200));
    assert!(!keys.is_open());
    keys.rest();
    assert_eq!((keys.selected(), keys.used()), (vec!["Others".into(), "Main".into()], are(([1], [1]))));
    // Enter does not wait, and Escape leaves it.
    key(&keys.desk, SWITCHES);
    key(&keys.desk, ENTER);
    keys.rest();
    assert_eq!(keys.used(), are(MIRRORED));
    key(&keys.desk, SWITCHES);
    key(&keys.desk, ESCAPE);
    keys.desk.advance(ms(1000));
    // What was left does not end the next one.
    key(&keys.desk, SWITCHES);
    keys.draw();
    keys.desk.advance(ms(1000));
    assert!(keys.is_open());
    key(&keys.desk, ESCAPE);
    keys.rest();
    keys.rest();
    assert_eq!(keys.used(), are(MIRRORED));
}

#[test]
fn a_laptops_own_display_is_the_main_one_unless_its_lid_is_closed() {
    let mut keys = Keys::new(&["800x600", PANEL, "640x480"]);
    let told = |keys: &mut Keys| {
        keys.shell.sync();
        keys.shell.last(&keys.model, "DisplaysSelected").unwrap().to_owned()
    };
    keys.say("[[display]]\nmodel = 'Headless 1'\nprimary = true\n");
    keys.choose(&[P]);
    assert!(told(&mut keys).ends_with("builtin: 1, others: 2 }"), "{}", told(&mut keys));
    assert_eq!(keys.used(), are(([1, 3], [1, 3])));
    keys.choose(&[P]);
    assert_eq!(keys.used(), are(([2], [2])));
    // The primary one is what the others show all the same.
    keys.choose(&[P]);
    assert_eq!(keys.used(), are(([1, 2, 3], [1])));
    keys.choose(&[P]);
    assert_eq!(keys.used(), are(([1, 2, 3], [1, 2, 3])));

    keys.desk.control(&Command::Lid(true));
    keys.rest();
    keys.rest();
    keys.choose(&[P]);
    assert!(told(&mut keys).ends_with("builtin: 0, others: 1 }"), "{}", told(&mut keys));
    assert_eq!(keys.used().1, [3]);
}

#[test]
fn a_display_that_goes_takes_the_choice_along() {
    let mut keys = Keys::new(&TWO);
    keys.begin();
    keys.desk.control(&Command::Lose { output: 2 });
    keys.desk.advance(ms(3000));
    key(&keys.desk, P);
    assert!(!keys.is_open());
    keys.hold(false);
    keys.rest();
    assert_eq!(keys.used().1, [1]);
}

/// The one that is off comes on, and what was chosen holds again when the other one is back.
#[test]
fn nobody_is_left_without_a_picture() {
    let cases: [([&str; 2], &[u32], u32); 4] =
        [([PANEL, "800x600"], &[P], 2), ([PANEL, "800x600"], &[P, P], 1), (TWO, &[P], 2), (TWO, &[P, P], 1)];
    for (outputs, codes, only) in cases {
        for away in [1000, 5000] {
            let how = format!("{only} of {outputs:?}, away for {away} ms");
            let mut keys = Keys::new(&outputs);
            keys.choose(codes);
            assert_eq!(keys.used(), are(([only], [only])), "{how}");
            keys.desk.control(&Command::Lose { output: only });
            keys.desk.advance(ms(away));
            let left = 3 - only;
            if away > 1500 {
                keys.rest();
                assert_eq!(keys.used().1, [left], "{how}");
                assert!(keys.desk.report().outputs[0].on, "{how}");
                assert!(keys.desk.report().offers.iter().any(|offer| offer.number == left && offer.mode.is_some()));
            }
            keys.desk.control(&Command::Return { output: only });
            keys.rest();
            keys.rest();
            assert_eq!(keys.used(), are(([only], [only])), "{how}, and back");
            keys.choose(&[P]);
            assert_ne!(keys.used(), are(([only], [only])), "{how}, and the key works");
        }
    }
}

#[test]
fn a_way_that_the_hardware_refuses_leaves_the_displays_as_they_were() {
    for wrong in ["refuses", "drops"] {
        let mut keys = Keys::new(&["1280x800", &format!("1280x800+{wrong}=800x600")]);
        keys.say("[[display]]\nmodel = 'Headless 2'\nmode = '800x600'\nuse = 'off'\n");
        keys.rest();
        assert_eq!(keys.used(), are(([1], [1])));
        for codes in [&[P][..], &[P, P], &[P, P, P]] {
            keys.choose(codes);
            assert_eq!(keys.used(), are(([1], [1])), "{wrong}");
            assert!(keys.desk.report().outputs[0].on);
        }
        assert_eq!(keys.selected()[..3], ["Mirror", "Mirror", "Join"], "it begins at what is in use each time");
        keys.say("[[display]]\nmodel = 'Headless 2'\nuse = 'off'\n");
        keys.choose(&[P]);
        assert_eq!(keys.used(), are(MIRRORED));
    }
}

/// The monitor fell back from it, so it is no reason to refuse something else.
#[test]
fn a_mode_in_the_settings_that_a_monitor_does_not_have_is_in_nobodys_way() {
    let mut keys = Keys::new(&["1280x800", "1280x800+drops=800x600"]);
    let mode = |number: u32, mode: &str| format!("[[display]]\nmodel = 'Headless {number}'\nmode = '{mode}'\n");
    keys.say(&format!("{}{}", mode(1, "3000x2000"), mode(2, "800x600")));
    keys.rest();
    assert_eq!(keys.used(), are(JOINED));
    keys.choose(&[P]);
    assert_eq!(keys.used(), are(([2], [2])));
    keys.choose(&[P]);
    assert_eq!(keys.used(), are(([1], [1])));
}

#[test]
fn another_choice_takes_its_place() {
    let mut keys = Keys::new(&TWO);
    for other in [T, TAB] {
        keys.begin();
        key(&keys.desk, other);
        assert!(!keys.is_open(), "{other}");
        key(&keys.desk, P);
        keys.draw();
        keys.desk.advance(ms(200));
        assert!(keys.is_open(), "{other}, and back");
        key(&keys.desk, ESCAPE);
        keys.hold(false);
        keys.rest();
        assert_eq!(keys.used(), are(JOINED), "{other}");
    }
}

#[test]
fn the_choice_is_in_force_until_the_settings_say_something_of_displays() {
    let mut keys = Keys::new(&TWO);
    keys.choose(&[P, P]);
    assert_eq!(keys.used(), are(([1], [1])));
    keys.say("tiling.gap = 8");
    keys.rest();
    assert_eq!(keys.used(), are(([1], [1])));
    keys.say("[[display]]\nmodel = 'Headless 1'\nscale = 1.25\n");
    keys.rest();
    assert_eq!(keys.used(), are(JOINED));
}

#[test]
fn the_ways_do_not_open_without_their_key() {
    let mut keys = Keys::new(&TWO);
    keys.model.toggle_surface("displays".into());
    keys.rest();
    assert_eq!(keys.shell.last(&keys.part.role, "Update"), None);
    assert!(!keys.is_open());
}
