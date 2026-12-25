//! The other windows for the room beside one that was just tiled.

use dwerg_comp::control::Command;
use dwerg_protocol::client::dwerg_desktop_v1::DwergDesktopV1;
use dwerg_test::Desk;

use super::{
    BLUE, ESCAPE, app, button, carry, ms, place, pointer,
    rules::settings,
    switch::{draw, key, says, switcher, tap, told, used, windows},
};
use crate::windows::{
    client::{App, Part, Window},
    window_at,
};

const ENTER: u32 = 28;
const CTRL: u32 = 29;
const X: u32 = 45;
const LEFT: u32 = 105;
const RIGHT: u32 = 106;
const SUPER: u32 = 125;
/// `Super+KP_7`.
const KEYPAD_7: u32 = 71;

struct Stage {
    desk: Desk,
    shell: App,
    part: Part,
    model: DwergDesktopV1,
    app: App,
    windows: Vec<Window>,
}

/// Four windows of 100 x 100 beside each other, and a shell that shows the switcher.
fn stage(outputs: &[&str]) -> Stage {
    let desk = Desk::start(outputs);
    let (shell, part, model) = switcher(&desk);
    let mut app = app(&desk);
    let windows = windows(&desk, &mut app, &["a", "b", "c", "d"]);
    Stage { desk, shell, part, model, app, windows }
}

impl Stage {
    fn with_super(&self, code: u32) {
        key(&self.desk, SUPER, true);
        tap(&self.desk, code);
        key(&self.desk, SUPER, false);
    }

    fn told(&mut self) -> String {
        told(&mut self.shell, &self.model)
    }

    /// Where the switcher is, once it has drawn what it was told, or none while it is closed.
    fn shown(&mut self) -> Option<[f64; 4]> {
        self.shell.sync();
        if self.shell.last(&self.part.role, "Update").is_some() {
            draw(&mut self.shell, &self.part);
        }
        self.desk.advance(ms(200));
        let switcher = self.desk.report().surfaces.remove(0);
        switcher.rect.filter(|_| switcher.open)
    }
}

#[test]
fn a_window_that_is_chosen_goes_into_the_room_until_there_is_none() {
    let mut stage = stage(&["1280x800"]);
    stage.with_super(KEYPAD_7);
    assert_eq!(place(&stage.desk, 4), [0., 0., 640., 400.]);
    // It stays without a key that is held, and lies in the middle of the room.
    assert_eq!(stage.shown(), Some([220., 580., 200., 40.]));
    assert_eq!(stage.told(), says(3, &[3, 2, 1], "Windows"));
    stage.desk.advance(ms(5_000));
    tap(&stage.desk, RIGHT);
    assert_eq!(stage.told(), says(2, &[3, 2, 1], "Windows"));
    tap(&stage.desk, ENTER);
    assert_eq!((place(&stage.desk, 2), used(&stage.desk)), ([0., 400., 640., 400.], 2));
    // Then for the other half, by a click.
    assert_eq!(stage.shown(), Some([860., 380., 200., 40.]));
    assert_eq!(stage.told(), says(3, &[3, 1], "Windows"));
    stage.model.activate_window(1);
    stage.shell.sync();
    assert_eq!((place(&stage.desk, 1), used(&stage.desk)), ([640., 0., 640., 800.], 1));
    assert_eq!((stage.shown(), stage.told()), (None, String::new()));
}

#[test]
fn whatever_else_the_user_does_ends_it() {
    let mut stage = stage(&["1280x800"]);
    let offers = |stage: &mut Stage| {
        // From where it was, or else that key puts it back there.
        stage.with_super(LEFT);
        assert!(stage.shown().is_some());
        stage.app.sync();
        stage.app.forget();
    };
    let is_over = |stage: &mut Stage| {
        assert_eq!(stage.shown(), None);
        assert_eq!((place(&stage.desk, 4), used(&stage.desk)), ([0., 0., 640., 800.], 4));
        stage.with_super(LEFT);
        assert_eq!(place(&stage.desk, 4)[2], 100.);
        assert_eq!(stage.shown(), None, "it was put back");
    };
    offers(&mut stage);
    tap(&stage.desk, ESCAPE);
    is_over(&mut stage);

    offers(&mut stage);
    tap(&stage.desk, X);
    stage.app.sync();
    assert!(stage.app.last(&stage.app.keyboard, "Key ").is_some(), "the window gets what is typed");
    is_over(&mut stage);

    offers(&mut stage);
    pointer(&stage.desk, 1200., 700.);
    [true, false].into_iter().for_each(|pressed| button(&stage.desk, pressed));
    is_over(&mut stage);

    offers(&mut stage);
    stage.desk.control(&Command::Overview { view: 1 });
    assert_eq!(stage.shown(), None);
    stage.desk.control(&Command::Overview { view: 0 });
    stage.desk.advance(ms(600));
    is_over(&mut stage);

    offers(&mut stage);
    stage.with_super(RIGHT);
    assert_eq!(place(&stage.desk, 4), [640., 0., 640., 800.], "another shortcut does what it does");
    assert_eq!(stage.shown(), Some([220., 380., 200., 40.]), "and has other room beside it");
    window_at(&stage.desk, &mut stage.app, "e", (300., 300.), (100, 100), BLUE);
    assert_eq!(stage.shown(), None);
}

#[test]
fn it_is_offered_after_a_drag_and_where_the_window_is() {
    let mut stage = stage(&["1280x800", "1280x800"]);
    let Stage { desk, app, .. } = &mut stage;
    let other = window_at(desk, app, "e", (1600., 300.), (100, 100), BLUE);
    carry(desk, app, &other, (1650., 320.), (2559., 400.));
    assert_eq!(place(desk, 5), [1920., 0., 640., 800.]);
    assert_eq!(stage.shown(), None, "there is no other window");
    let Stage { desk, app, windows: all, .. } = &mut stage;
    carry(desk, app, &all[0], (70., 110.), (2000., 300.));
    carry(desk, app, &all[1], (220., 110.), (1280., 400.));
    assert_eq!(place(desk, 2), [1280., 0., 640., 800.]);
    assert_eq!(stage.shown(), None, "both halves are taken");
}

#[test]
fn the_file_can_turn_it_off() {
    let mut stage = stage(&["1280x800"]);
    settings(&stage.desk, "tiling.offer = false");
    stage.with_super(LEFT);
    assert_eq!((stage.shown(), used(&stage.desk)), (None, 4));
}

#[test]
fn with_ctrl_a_window_goes_among_those_that_are_tiled() {
    let mut stage = stage(&["1280x800"]);
    stage.with_super(LEFT);
    tap(&stage.desk, ESCAPE);
    key(&stage.desk, CTRL, true);
    let Stage { desk, app, windows, .. } = &mut stage;
    carry(desk, app, &windows[2], (380., 110.), (320., 750.));
    key(desk, CTRL, false);
    assert_eq!([4, 3].map(|number| place(desk, number)), [[0., 0., 640., 400.], [0., 400., 640., 400.]]);
}
