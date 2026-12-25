//! The other windows for the room beside one that was just tiled.

use dwerg_comp::control::Command;
use dwerg_protocol::client::dwerg_desktop_v1::DwergDesktopV1;
use dwerg_test::{Desk, Role};

use super::{
    BLUE, ESCAPE, app, button, carry, grab, ms, place, pointer,
    rules::settings,
    switch::{draw, key, says, switcher, tap, told, used, windows},
};
use crate::windows::{
    client::{App, Part, Window},
    window_at,
};

const TAB: u32 = 15;
const ENTER: u32 = 28;
const CTRL: u32 = 29;
const SHIFT: u32 = 42;
const X: u32 = 45;
const ALT: u32 = 56;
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
    stage_with(outputs, "")
}

fn stage_with(outputs: &[&str], toml: &str) -> Stage {
    let desk = Desk::start(outputs);
    settings(&desk, toml);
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

    /// How large it may be, when that is new.
    fn room(&mut self) -> String {
        self.shell.sync();
        self.shell.last(&self.part.role, "Bounds").unwrap_or_default().to_owned()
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
    assert_eq!(stage.room(), "Bounds { width: 616, height: 320 }");
    assert_eq!(stage.shown(), Some([220., 580., 200., 40.]));
    assert_eq!(stage.told(), says(3, &[&[3], &[2], &[1]], "Windows"));
    stage.desk.advance(ms(5_000));
    tap(&stage.desk, RIGHT);
    assert_eq!(stage.told(), says(2, &[&[3], &[2], &[1]], "Windows"));
    tap(&stage.desk, ENTER);
    assert_eq!((place(&stage.desk, 2), used(&stage.desk)), ([0., 400., 640., 400.], 2));
    // Then for the other half, by a click.
    assert_eq!(stage.shown(), Some([860., 380., 200., 40.]));
    assert_eq!(stage.told(), says(3, &[&[3], &[1]], "Windows"));
    stage.model.activate_window(1);
    stage.shell.sync();
    assert_eq!((place(&stage.desk, 1), used(&stage.desk)), ([640., 0., 640., 800.], 1));
    assert_eq!((stage.shown(), stage.told()), (None, String::new()));
    // The next switch has the whole display.
    key(&stage.desk, ALT, true);
    tap(&stage.desk, TAB);
    assert_eq!(stage.room(), "Bounds { width: 1256, height: 720 }");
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
    key(&stage.desk, SUPER, true);
    for (side, there) in [(LEFT, 0.), (RIGHT, 640.)] {
        tap(&stage.desk, side);
        assert_eq!(place(&stage.desk, 4), [there, 0., 640., 800.], "without letting go of Super");
        assert!(stage.shown().is_some());
    }
    key(&stage.desk, SUPER, false);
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
    assert_eq!([4, 3].map(|number| place(desk, number)), [[0., 0., 640., 400.], [0., 400., 640., 400.]]);
    // At an edge without a tile it is as without the key.
    carry(desk, app, &windows[1], (230., 110.), (1279., 400.));
    key(desk, CTRL, false);
    assert_eq!(place(desk, 2), [640., 0., 640., 800.]);
}

#[test]
fn only_windows_that_can_go_there_are_offered() {
    let some = says(3, &[&[3], &[1]], "Windows");
    for rule in ["workspace = 2", "every-workspace = true", "state = \"fullscreen\""] {
        let mut stage = stage_with(&["1280x800"], &format!("[[windows.rule]]\napp = \"b\"\n{rule}"));
        stage.with_super(LEFT);
        assert_eq!(stage.told(), some, "{rule}");
    }
    for (least, most) in [((641, 0), (0, 0)), ((0, 801), (0, 0)), ((100, 100), (100, 100))] {
        let mut stage = stage(&["1280x800"]);
        stage.windows[1].toplevel.set_min_size(least.0, least.1);
        stage.windows[1].toplevel.set_max_size(most.0, most.1);
        stage.windows[1].surface.commit();
        stage.app.sync();
        stage.with_super(LEFT);
        assert_eq!(stage.told(), some, "{least:?} {most:?}");
    }
}

#[test]
fn shift_turns_tab_round_and_does_nothing_else() {
    let mut stage = stage(&["1280x800"]);
    stage.with_super(LEFT);
    assert!(stage.shown().is_some());
    key(&stage.desk, SHIFT, true);
    tap(&stage.desk, TAB);
    key(&stage.desk, SHIFT, false);
    assert_eq!(stage.told(), says(1, &[&[3], &[2], &[1]], "Windows"));
    tap(&stage.desk, TAB);
    assert_eq!(stage.told(), says(3, &[&[3], &[2], &[1]], "Windows"));
}

#[test]
fn it_is_over_where_the_window_that_was_chosen_has_a_dialog() {
    let mut stage = stage(&["1280x800"]);
    let dialog = stage.app.bare_window();
    dialog.toplevel.set_parent(Some(&stage.windows[1].toplevel));
    stage.app.paint(&dialog.surface, (50, 50), BLUE);
    dialog.surface.commit();
    stage.app.sync();
    stage.model.activate_window(4);
    stage.shell.sync();
    stage.with_super(KEYPAD_7);
    assert!(stage.shown().is_some());
    assert_eq!(stage.told(), says(2, &[&[2], &[3], &[1]], "Windows"));
    tap(&stage.desk, ENTER);
    assert_eq!((place(&stage.desk, 2), used(&stage.desk)), ([0., 400., 640., 400.], 5));
    assert_eq!(stage.shown(), None, "the dialog is in use, and it is no tile");
}

#[test]
fn it_is_over_when_the_room_changes() {
    let mut stage = stage(&["1280x800"]);
    stage.with_super(LEFT);
    assert!(stage.shown().is_some());
    let panel = stage.shell.part(Role::Panel, "", Some(0), (0, 32));
    stage.shell.fill(&panel, (1280, 32), BLUE);
    assert_eq!(stage.shown(), None);
}

#[test]
fn it_is_on_the_display_of_the_window_and_not_on_that_of_the_pointer() {
    let mut stage = stage(&["1280x800", "1280x800"]);
    pointer(&stage.desk, 2000., 700.);
    for x in [1400., 1600.] {
        window_at(&stage.desk, &mut stage.app, "e", (x, 300.), (100, 100), BLUE);
    }
    pointer(&stage.desk, 1000., 700.);
    stage.with_super(LEFT);
    let on = stage.shown().unwrap();
    assert_eq!((on, stage.desk.report().surfaces[0].output), ([860., 380., 200., 40.], 2));
    assert_eq!((place(&stage.desk, 6), stage.told()), ([1280., 0., 640., 800.], says(5, &[&[5]], "Windows")));
}

#[test]
fn nothing_is_offered_for_a_drop_in_the_overview() {
    let mut stage = stage(&["1280x800"]);
    let Stage { desk, app, windows, .. } = &mut stage;
    grab(desk, app, &windows[3], 480., 110.);
    pointer(desk, 200., 400.);
    pointer(desk, 0., 400.);
    desk.control(&Command::Overview { view: 1 });
    button(desk, false);
    app.sync();
    assert_eq!((stage.shown(), stage.told()), (None, String::new()));
}
