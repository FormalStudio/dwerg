//! The two things that keys go through while Super is held: the windows of the switcher and the layouts of a workspace.

use dwerg_comp::control::{Command, Pen, Touch};
use dwerg_protocol::client::dwerg_desktop_v1::DwergDesktopV1;
use dwerg_test::{Desk, Role};

use super::{
    button, grab, pointer,
    switch::{F9, SHIFT, SUPER, TAB, key, tap, used, windows},
};
use crate::{
    input::pen::tablets,
    windows::{
        GREEN, app,
        client::{App, Part},
        ms, shell,
    },
};

const T: u32 = 20;
const RIGHT: u32 = 106;
const SIZE: (i32, i32) = (200, 40);
/// Each with the key that begins it and its surface.
const BOTH: [(u32, &str); 2] = [(TAB, "switcher"), (T, "window-layout")];

/// The number that a line of what the shell heard begins with.
fn number(told: &str) -> u32 {
    told.split(['{', ',', ':']).nth(2).unwrap().trim().parse().unwrap()
}

/// Two windows, the second one in use, and a shell with a surface for both.
struct Held {
    desk: Desk,
    app: App,
    shell: App,
    model: DwergDesktopV1,
    parts: [Part; 2],
    workspace: u32,
}

impl Held {
    fn new() -> Self {
        let desk = Desk::start(&["1280x800"]);
        desk.control(&Command::LockProgram(vec!["true".into()]));
        let mut app = app(&desk);
        windows(&desk, &mut app, &["a", "b"]);
        let mut shell = shell(&desk);
        let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
        let parts = BOTH.map(|(_, name)| shell.part(Role::Switcher, name, None, SIZE));
        parts.iter().for_each(|part| shell.fill(part, SIZE, GREEN));
        shell.sync();
        let shown = |told: &&str| told.starts_with("Workspace {") && told.ends_with("active: 1 }");
        let workspace = number(shell.told(&model).into_iter().find(shown).unwrap());
        pointer(&desk, 640., 780.);
        Self { desk, app, shell, model, parts, workspace }
    }

    fn draw(&mut self, at: usize) {
        self.shell.sync();
        let part = &self.parts[at];
        part.role.ready(self.shell.serial(&part.role));
        self.shell.fill(part, SIZE, GREEN);
    }

    /// Holds Super, presses the key of one of them, and has it on the screen.
    fn begin(&mut self, at: usize) {
        key(&self.desk, SUPER, true);
        tap(&self.desk, BOTH[at].0);
        self.draw(at);
        self.desk.advance(ms(200));
        assert_eq!(self.open(), [BOTH[at].1]);
    }

    fn open(&self) -> Vec<String> {
        let all = self.desk.report().surfaces.into_iter();
        all.filter(|surface| surface.open && surface.name != "question").map(|surface| surface.name).collect()
    }

    /// The layout that the first workspace has now.
    fn layout(&mut self) -> String {
        self.shell.sync();
        let line = format!("WorkspaceLayout {{ workspace: {},", self.workspace);
        self.shell.last(&self.model, &line).unwrap().split('"').nth(1).unwrap().to_owned()
    }

    /// Nothing was chosen, nothing goes on after a while, and the app has the keyboard.
    fn is_as_before(&mut self, how: &str) {
        self.desk.advance(ms(2000));
        assert_eq!(self.open(), [""; 0], "{how}");
        assert_eq!((used(&self.desk), self.layout()), (2, "free".into()), "{how}");
        // The arrow is a step of neither any more.
        assert!([F9, RIGHT].into_iter().all(|code| self.app_hears(code)), "{how}");
    }

    fn app_hears(&mut self, code: u32) -> bool {
        self.app.sync();
        self.app.forget();
        tap(&self.desk, code);
        self.app.sync();
        self.app.last(&self.app.keyboard, "Key { ").is_some_and(|told| told.contains(&format!("key: {code},")))
    }

    /// A place on one of them.
    fn spot(&self, at: usize) -> (f64, f64) {
        let surfaces = self.desk.report().surfaces;
        let [x, y, ..] = surfaces.iter().find(|surface| surface.name == BOTH[at].1).unwrap().rect.unwrap();
        (x + 5., y + 5.)
    }

    fn press_on(&self, at: usize) {
        let (x, y) = self.spot(at);
        pointer(&self.desk, x, y);
        button(&self.desk, true);
    }
}

#[test]
fn one_ends_the_other_without_choosing() {
    let mut held = Held::new();
    for (first, second) in [(0, 1), (1, 0)] {
        let how = format!("{} during {}", BOTH[second].1, BOTH[first].1);
        held.begin(first);
        // It stays down longer than a key takes to repeat.
        key(&held.desk, BOTH[second].0, true);
        assert_eq!(held.open(), [""; 0], "{how}");
        assert_eq!((used(&held.desk), held.layout()), (2, "free".into()), "{how}");
        held.draw(second);
        held.desk.advance(ms(200));
        assert_eq!(held.open(), [BOTH[second].1], "{how}");
        key(&held.desk, SUPER, false);
        // What was selected in the second one is chosen, and only that.
        let chosen = if second == 0 { (1, "free") } else { (2, "dwindle") };
        assert_eq!((used(&held.desk), held.layout()), (chosen.0, chosen.1.into()), "{how}");
        held.desk.advance(ms(1000));
        key(&held.desk, BOTH[second].0, false);
        held.desk.advance(ms(2000));
        assert_eq!((used(&held.desk), held.layout()), (chosen.0, chosen.1.into()), "{how}");
        assert_eq!(held.open(), [""; 0], "{how}");
        assert!(held.app_hears(F9), "{how}");
        held.model.set_workspace_layout(held.workspace, Some("free".into()));
        held.model.activate_window(2);
        held.shell.sync();
        held.desk.advance(ms(2000));
    }

    // To and fro, and out of the last one.
    held.begin(0);
    for at in [1, 0, 1, 0] {
        tap(&held.desk, BOTH[at].0);
    }
    tap(&held.desk, super::ESCAPE);
    key(&held.desk, SUPER, false);
    held.is_as_before("escape after five of them");
}

#[test]
fn both_end_in_the_same_ways() {
    let mut held = Held::new();
    let dialog = held.shell.part(Role::Dialog, "question", None, (100, 100));
    held.shell.fill(&dialog, (100, 100), GREEN);
    for (at, (_, name)) in BOTH.into_iter().enumerate() {
        held.begin(at);
        held.desk.control(&Command::KeyLost { code: SUPER });
        held.is_as_before(&format!("{name}: the key is lost"));

        held.begin(at);
        held.desk.control(&Command::Lock(true));
        assert_eq!(held.open(), [""; 0], "{name}: the lock");
        key(&held.desk, SUPER, false);
        held.desk.control(&Command::Lock(false));
        held.is_as_before(&format!("{name}: the lock"));

        held.begin(at);
        dialog.role.open();
        dialog.surface.commit();
        held.shell.sync();
        assert_eq!(held.open(), [""; 0], "{name}: a dialog");
        key(&held.desk, SUPER, false);
        dialog.role.close();
        held.shell.sync();
        held.is_as_before(&format!("{name}: a dialog"));

        held.begin(at);
        let other = held.shell.told(&held.model).into_iter().filter(|told| told.starts_with("Workspace {"));
        let other = other.map(number).find(|other| *other != held.workspace).unwrap();
        held.model.activate_workspace(other);
        held.shell.sync();
        assert_eq!(held.open(), [""; 0], "{name}: another workspace");
        key(&held.desk, SUPER, false);
        assert_eq!(used(&held.desk), 2);
        held.model.activate_workspace(held.workspace);
        held.shell.sync();
        held.is_as_before(&format!("{name}: another workspace"));

        // The shell takes its surface off the screen.
        held.begin(at);
        held.model.toggle_surface(name.into());
        held.shell.sync();
        key(&held.desk, SUPER, false);
        held.is_as_before(&format!("{name}: the shell closes it"));

        // Also before it is on the screen.
        key(&held.desk, SUPER, true);
        tap(&held.desk, BOTH[at].0);
        button(&held.desk, true);
        key(&held.desk, SUPER, false);
        button(&held.desk, false);
        held.is_as_before(&format!("{name}: a press beside it"));
    }
}

#[test]
fn with_a_button_down_on_either_of_them_the_click_decides() {
    let mut held = Held::new();
    for (at, (_, name)) in BOTH.into_iter().enumerate() {
        held.begin(at);
        held.press_on(at);
        key(&held.desk, SUPER, false);
        held.desk.advance(ms(2000));
        assert_eq!(held.open(), [name], "the button is still down");
        assert_eq!((used(&held.desk), held.layout()), (2, "free".into()), "{name}");
        button(&held.desk, false);
        assert_eq!(held.open(), [name], "{name}: the shell can still tell of a click");
        held.draw(at);
        held.shell.sync();
        held.is_as_before(&format!("{name}: beside all that is in it"));

        for (code, how) in [(super::ESCAPE, "escape"), (SHIFT, "another key")] {
            held.begin(at);
            held.press_on(at);
            key(&held.desk, SUPER, false);
            tap(&held.desk, code);
            assert_eq!(held.open(), [""; 0], "{name}: {how}");
            button(&held.desk, false);
            held.is_as_before(&format!("{name}: {how}"));
        }

        // The surface is gone before the answer.
        held.begin(at);
        held.press_on(at);
        key(&held.desk, SUPER, false);
        button(&held.desk, false);
        held.app.sync();
        held.app.forget();
        held.parts[at].role.destroy();
        held.parts[at].surface.destroy();
        held.shell.sync();
        held.app.sync();
        // The layouts leave the app its keyboard.
        let has = at == 1 || held.app.last(&held.app.keyboard, "Enter").is_some();
        assert!(has, "{name}: no other key has to end it first");
        held.is_as_before(&format!("{name}: the shell takes it away"));
        held.parts[at] = held.shell.part(Role::Switcher, name, None, SIZE);
        held.shell.fill(&held.parts[at], SIZE, GREEN);
        held.shell.sync();
    }

    held.begin(0);
    held.press_on(0);
    key(&held.desk, SUPER, false);
    button(&held.desk, false);
    held.model.activate_window(1);
    held.draw(0);
    held.shell.sync();
    assert_eq!((used(&held.desk), held.open()), (1, vec![]), "a click on the first window");
}

#[test]
fn a_finger_and_a_pen_are_waited_for_as_a_button_is() {
    let mut held = Held::new();
    for knows_pens in [false, true] {
        let _seat = knows_pens.then(|| tablets(&mut held.shell));
        for (at, (_, name)) in BOTH.into_iter().enumerate() {
            for hand in ["finger", "pen"] {
                let how = format!("{name} with a {hand}, the shell knows pens: {knows_pens}");
                held.begin(at);
                let (x, y) = held.spot(at);
                let up = if hand == "pen" {
                    held.desk.control(&Command::Pen(Pen::Near { x, y }));
                    held.desk.control(&Command::Pen(Pen::Tip { down: true }));
                    Command::Pen(Pen::Tip { down: false })
                } else {
                    held.desk.control(&Command::Touch(Touch::Down { finger: 1, x, y }));
                    Command::Touch(Touch::Up { finger: 1 })
                };
                key(&held.desk, SUPER, false);
                held.desk.advance(ms(2000));
                assert_eq!(held.open(), [name], "{how}: it is still down");
                held.desk.control(&up);
                assert_eq!(held.open(), [name], "{how}: the shell can still tell of a click");
                held.draw(at);
                held.shell.sync();
                held.desk.control(&Command::Pen(Pen::Gone));
                held.is_as_before(&how);
            }
        }
    }
}

#[test]
fn neither_begins_with_a_window_in_the_hand() {
    let mut held = Held::new();
    let window = windows(&held.desk, &mut held.app, &["c"]).remove(0);
    grab(&held.desk, &mut held.app, &window, 60., 150.);
    pointer(&held.desk, 100., 300.);
    for (code, name) in BOTH {
        key(&held.desk, SUPER, true);
        tap(&held.desk, code);
        held.desk.advance(ms(300));
        key(&held.desk, SUPER, false);
        assert_eq!((used(&held.desk), held.layout()), (3, "free".into()), "{name}");
    }
}
