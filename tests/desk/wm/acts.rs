//! What keys and the window menu do with a window.

use dwerg_comp::control::{Command, Pen, Touch};
use dwerg_protocol::client::{
    dwerg_desktop_v1::{DwergDesktopV1, WindowAction},
    dwerg_surface_v1::Placement,
};
use dwerg_test::{Desk, Role};

use super::{ESCAPE, button, place, pointer, seen};
use crate::input::pen::{tablets, tool};
use crate::windows::{
    BLUE, GREEN, app,
    client::{App, Part, Window},
    ms, plain, shell, window_at,
};

pub const ENTER: u32 = 28;
pub const CTRL: u32 = 29;
pub const ALT: u32 = 56;
pub const F7: u32 = 65;
pub const F8: u32 = 66;
pub const UP: u32 = 103;
pub const LEFT: u32 = 105;
pub const RIGHT: u32 = 106;
pub const DOWN: u32 = 108;
pub const SPACE: u32 = 57;

fn key(desk: &Desk, code: u32, pressed: bool) {
    desk.control(&Command::Key { code, pressed });
}

/// Presses keys together and lets go of them.
pub fn keys(desk: &Desk, codes: &[u32]) {
    codes.iter().for_each(|code| key(desk, *code, true));
    codes.iter().rev().for_each(|code| key(desk, *code, false));
}

/// Draws what a window was asked for with the last frame.
pub fn answer(desk: &Desk, app: &mut App, window: &Window, color: u32) {
    desk.frame();
    app.sync();
    let told = app.last(&window.toplevel, "Configure ").unwrap();
    let number = |name: &str| {
        let from = told.find(name).unwrap() + name.len();
        told[from..].split(|c: char| !c.is_ascii_digit()).next().unwrap().parse().unwrap()
    };
    let size = (number("width: "), number("height: "));
    app.ack(&window.xdg);
    app.paint(&window.surface, size, color);
    window.surface.commit();
    app.sync();
}

#[test]
fn arrow_keys_carry_a_window_and_the_pointer_goes_along() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    window_at(&desk, &mut app, "app", (100., 100.), (400, 200), BLUE);
    keys(&desk, &[ALT, F7]);
    keys(&desk, &[RIGHT]);
    keys(&desk, &[DOWN]);
    keys(&desk, &[CTRL, DOWN]);
    assert_eq!(place(&desk, 1), [110., 111., 400., 200.]);
    pointer(&desk, 400., 300.);
    assert_eq!(place(&desk, 1), [200., 200., 400., 200.], "it hangs from the pointer by its middle");
    app.sync();
    let typed = app.told(&app.keyboard).iter().filter(|event| event.starts_with("Key ")).count();
    app.forget();
    keys(&desk, &[ENTER]);
    keys(&desk, &[RIGHT]);
    app.sync();
    assert_eq!(place(&desk, 1), [200., 200., 400., 200.]);
    let after = app.told(&app.keyboard).iter().filter(|event| event.starts_with("Key ")).count();
    assert!(typed <= 4 && after == 2, "only the modifiers before, and the arrow is the app's again: {typed} {after}");

    keys(&desk, &[ALT, F7]);
    key(&desk, LEFT, true);
    desk.advance(ms(1500));
    key(&desk, LEFT, false);
    assert!(place(&desk, 1)[0] < 100., "a key that is held goes on");
    keys(&desk, &[ESCAPE]);
    assert_eq!(place(&desk, 1), [200., 200., 400., 200.]);

    keys(&desk, &[ALT, F7]);
    keys(&desk, &[UP]);
    button(&desk, true);
    button(&desk, false);
    pointer(&desk, 900., 700.);
    assert_eq!(place(&desk, 1), [200., 190., 400., 200.], "a click lets go");
}

#[test]
fn arrow_keys_choose_an_edge_and_pull_it() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (100., 100.), (400, 200), BLUE);
    keys(&desk, &[ALT, F8]);
    keys(&desk, &[RIGHT]);
    assert_eq!(place(&desk, 1), [100., 100., 400., 200.], "the first one says which edge");
    for _ in 0..3 {
        keys(&desk, &[RIGHT]);
        answer(&desk, &mut app, &window, BLUE);
    }
    assert_eq!(place(&desk, 1), [100., 100., 430., 200.]);
    keys(&desk, &[UP]);
    keys(&desk, &[UP]);
    answer(&desk, &mut app, &window, BLUE);
    assert_eq!(place(&desk, 1), [100., 90., 430., 210.]);
    keys(&desk, &[ESCAPE]);
    answer(&desk, &mut app, &window, BLUE);
    assert_eq!(place(&desk, 1), [100., 100., 400., 200.], "both ways are taken back");

    keys(&desk, &[ALT, F8]);
    pointer(&desk, 90., 200.);
    pointer(&desk, 60., 200.);
    answer(&desk, &mut app, &window, BLUE);
    keys(&desk, &[ENTER]);
    let [left, _, width, _] = place(&desk, 1);
    assert!(left < 100. && left + width == 500., "the pointer took the edge it came to: {left} {width}");
}

#[test]
fn the_shell_is_told_what_can_be_done_and_does_it() {
    let desk = Desk::start(&["1280x800", "1280x800"]);
    let (mut app, mut shell) = (app(&desk), shell(&desk));
    let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    let window = window_at(&desk, &mut app, "app", (100., 100.), (400, 200), BLUE);
    let mut other = crate::windows::app(&desk);
    let behind = window_at(&desk, &mut other, "other", (600., 100.), (100, 100), GREEN);
    let menu_for = |shell: &mut App, app: &mut App, window: &Window, serial: u32, (x, y): (i32, i32)| {
        shell.sync();
        shell.forget();
        window.toplevel.show_window_menu(&app.seat, serial, x, y);
        app.sync();
        shell.sync();
        shell.last(&model, "WindowMenu").map(ToString::to_string)
    };
    let menu = |shell: &mut App, app: &mut App, window: &Window| {
        app.sync();
        let pressed = app.serial(&app.pointer);
        menu_for(shell, app, window, pressed, (10, 20))
    };
    crate::windows::click(&desk, 650., 150.);
    other.sync();
    let pressed = other.serial(&other.pointer);
    crate::windows::click(&desk, 150., 150.);
    assert_eq!(menu_for(&mut shell, &mut other, &behind, pressed, (10, 20)), None, "it is not in use");
    assert_eq!(menu_for(&mut shell, &mut app, &window, 0, (10, 20)), None, "nobody pressed on it for that");
    app.sync();
    let pressed = app.serial(&app.pointer);
    assert!(menu_for(&mut shell, &mut app, &window, pressed, (-900, 5000)).is_some());
    let popup = shell.part(Role::Popup, "window-menu", None, (80, 50));
    shell.fill(&popup, (80, 50), 0xff00_0000);
    popup.role.set_placement(Placement::Pointer);
    popup.role.open();
    popup.surface.commit();
    shell.sync();
    let at = desk.report().surfaces.iter().find(|surface| surface.name == "window-menu").unwrap().rect;
    assert!(at.is_some_and(|[x, y, ..]| (x, y) == (100., 300.)), "nowhere but on the window: {at:?}");
    popup.role.destroy();
    popup.surface.destroy();
    shell.sync();
    crate::windows::click(&desk, 150., 150.);
    let told = menu(&mut shell, &mut app, &window).unwrap();
    assert!(told.contains("Maximize | Move | Resize | WorkspaceNext | OutputRight)"), "{told}");
    window.toplevel.set_min_size(400, 200);
    window.toplevel.set_max_size(400, 200);
    window.surface.commit();
    crate::windows::click(&desk, 150., 150.);
    let told = menu(&mut shell, &mut app, &window).unwrap();
    assert!(told.contains("(Move | WorkspaceNext | OutputRight)"), "it has one size: {told}");

    model.act_on_window(1, WindowAction::OutputRight);
    shell.sync();
    let [left, top, ..] = place(&desk, 1);
    assert!(left >= 1280.);
    crate::windows::click(&desk, left + 50., top + 50.);
    let told = menu(&mut shell, &mut app, &window).unwrap();
    assert!(told.contains("OutputLeft"), "it went along with the focus: {told}");
    model.act_on_window(1, WindowAction::OutputLeft);
    model.act_on_window(1, WindowAction::Move);
    shell.sync();
    keys(&desk, &[RIGHT]);
    keys(&desk, &[ENTER]);
    assert_eq!(place(&desk, 1)[0], 110.);
    model.act_on_window(1, WindowAction::Move | WindowAction::Resize);
    assert!(shell.is_dead(), "that is not one thing");
}

/// The shell's model, and an app that has two windows, the second one in use.
struct Two {
    desk: Desk,
    app: App,
    windows: [Window; 2],
    shell: App,
    model: DwergDesktopV1,
}

fn two(outputs: &[&str]) -> Two {
    let desk = Desk::start(outputs);
    let (mut app, mut shell) = (app(&desk), shell(&desk));
    let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    shell.sync();
    let windows = [(100., BLUE), (600., GREEN)]
        .map(|(left, color)| window_at(&desk, &mut app, "app", (left, 100.), (400, 200), color));
    Two { desk, app, windows, shell, model }
}

impl Two {
    fn press_on(&mut self, window: usize) -> u32 {
        crate::windows::click(&self.desk, 150. + 500. * window as f64, 150.);
        self.app.sync();
        self.app.serial(&self.app.pointer)
    }

    /// How many menus the shell is to open when an app asks so for one.
    fn asks(&mut self, window: usize, serial: u32) -> usize {
        self.shell.sync();
        self.shell.forget();
        self.windows[window].toplevel.show_window_menu(&self.app.seat, serial, 10, 20);
        self.app.sync();
        self.menus()
    }

    fn menus(&mut self) -> usize {
        self.shell.sync();
        self.shell.told(&self.model).iter().filter(|event| event.starts_with("WindowMenu")).count()
    }

    /// Makes the menu, as the shell does when it is told to.
    fn makes(&mut self, name: &str) -> Part {
        let popup = self.shell.part(Role::Popup, name, None, (80, 50));
        popup.role.set_placement(Placement::Pointer);
        popup
    }

    fn paints(&mut self, popup: &Part) {
        self.shell.fill(popup, (80, 50), 0xff00_0000);
        popup.surface.commit();
        self.shell.sync();
    }

    fn open(&self) -> Vec<(String, u32)> {
        let surfaces = self.desk.report().surfaces;
        surfaces.into_iter().filter(|surface| surface.open).map(|surface| (surface.name, surface.output)).collect()
    }
}

#[test]
fn one_press_opens_one_menu_and_one_that_closes_a_popup_none() {
    let mut two = two(&["1280x800"]);
    let old = two.press_on(0);
    let pressed = two.press_on(0);
    assert_eq!(two.asks(1, pressed), 0, "the other window of the app is not in use");
    assert_eq!(two.asks(0, old), 0, "that was the press before");
    let asked: usize = (0..5).map(|_| two.asks(0, pressed)).sum();
    assert_eq!(asked, 1);
    let menu = two.makes("window-menu");
    two.paints(&menu);
    assert_eq!(two.open(), [("window-menu".into(), 1)]);
    assert_eq!(two.asks(0, pressed), 0);

    // This one closes the menu, and is no press for the app.
    crate::windows::click(&two.desk, 150., 150.);
    two.app.sync();
    assert_eq!(two.open(), []);
    let last = two.app.serial(&two.app.pointer);
    assert_eq!((two.asks(0, pressed), two.asks(0, last)), (0, 0));
    let pressed = two.press_on(0);
    assert_eq!(two.asks(0, pressed), 1);
}

#[test]
fn no_menu_that_an_app_asks_for_closes_a_popup_of_the_user() {
    let mut two = two(&["1280x800"]);
    let pressed = two.press_on(0);
    let calendar = two.makes("calendar");
    calendar.role.open();
    calendar.surface.commit();
    two.shell.sync();
    assert_eq!(two.asks(0, pressed), 0, "it is about to open");
    two.paints(&calendar);
    assert_eq!(two.asks(0, pressed), 0);
    assert_eq!(two.open(), [("calendar".into(), 1)]);
}

#[test]
fn of_two_requests_after_each_other_the_last_one_leaves_a_menu() {
    for seen in [true, false] {
        let mut two = two(&["1280x800"]);
        keys(&two.desk, &[ALT, SPACE]);
        keys(&two.desk, &[ALT, SPACE]);
        assert_eq!(two.menus(), 2);
        let first = two.makes("window-menu");
        if seen {
            two.paints(&first);
        }
        first.role.destroy();
        first.surface.destroy();
        let second = two.makes("window-menu");
        two.paints(&second);
        assert_eq!(two.open(), [("window-menu".into(), 1)], "the first one had a picture: {seen}");
        // Nothing of that is left for later.
        keys(&two.desk, &[ESCAPE]);
        second.role.close();
        second.role.destroy();
        second.surface.destroy();
        let third = two.makes("window-menu");
        two.paints(&third);
        assert_eq!(two.open(), []);
    }
}

#[test]
fn a_press_of_a_pen_opens_the_menu_of_an_app_that_knows_tablets_once() {
    let mut two = two(&["1280x800"]);
    let seat = tablets(&mut two.app);
    two.desk.control(&Command::Pen(Pen::Near { x: 150., y: 150. }));
    let tool = tool(&mut two.app, &seat);
    two.desk.control(&Command::Pen(Pen::Tip { down: true }));
    two.app.sync();
    let pressed = two.app.serial(&tool);
    assert_eq!(two.asks(0, pressed), 1);
    assert_eq!(two.asks(0, pressed), 0);
}

#[test]
fn a_menu_opens_on_the_display_of_its_point() {
    let desk = Desk::start(&["1280x800", "1280x800"]);
    let (mut app, mut shell) = (app(&desk), shell(&desk));
    let _model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    shell.sync();
    let window = window_at(&desk, &mut app, "app", (1600., 100.), (400, 200), BLUE);
    pointer(&desk, 50., 700.);
    desk.control(&Command::Touch(Touch::Down { finger: 1, x: 1650., y: 150. }));
    app.sync();
    window.toplevel.show_window_menu(&app.seat, app.serial(&app.touch), 50, 50);
    desk.control(&Command::Touch(Touch::Up { finger: 1 }));
    app.sync();
    let popup = shell.part(Role::Popup, "window-menu", None, (80, 50));
    popup.role.set_placement(Placement::Pointer);
    shell.fill(&popup, (80, 50), 0xff00_0000);
    popup.surface.commit();
    shell.sync();
    let menu = desk.report().surfaces.into_iter().find(|surface| surface.name == "window-menu").unwrap();
    let corner = menu.rect.map(|[x, y, ..]| (x, y));
    assert_eq!((menu.open, menu.output, corner), (true, 2, Some((370., 150.))));
}

#[test]
fn the_shell_hears_what_can_be_done_when_that_changes_and_nothing_toggles() {
    let mut two = two(&["1280x800"]);
    let pressed = two.press_on(0);
    assert_eq!(two.asks(0, pressed), 1);
    two.shell.forget();
    two.windows[0].toplevel.set_maximized();
    two.app.sync();
    two.shell.sync();
    let told = two.shell.last(&two.model, "WindowCan").unwrap().to_string();
    assert!(told.contains("Restore") && !told.contains("Maximize") && !told.contains("Move"), "{told}");
    // A row that says what is so already.
    two.model.act_on_window(1, WindowAction::Maximize);
    two.shell.sync();
    assert_eq!(place(&two.desk, 1), [0., 0., 1280., 800.]);
    two.model.act_on_window(1, WindowAction::Restore);
    two.shell.sync();
    assert_eq!(place(&two.desk, 1), [100., 100., 400., 200.]);
    two.model.act_on_window(1, WindowAction::Restore);
    two.shell.sync();
    assert_eq!(place(&two.desk, 1), [100., 100., 400., 200.]);
}

#[test]
fn a_window_goes_to_the_workspace_or_display_beside_and_that_is_in_use_then() {
    let mut two = two(&["1280x800", "1280x800"]);
    plain(&two.desk);
    let last = |desk: &Desk| desk.report().windows.last().map(|(number, ..)| *number);
    assert_eq!(last(&two.desk), Some(2));
    two.model.act_on_window(1, WindowAction::OutputRight);
    two.shell.sync();
    assert!(place(&two.desk, 1)[0] >= 1280.);
    assert_eq!(last(&two.desk), Some(1), "it was not in use before");
    two.press_on(1);
    two.model.act_on_window(2, WindowAction::WorkspaceNext);
    two.shell.sync();
    two.desk.advance(ms(1000));
    assert_eq!(seen(&two.desk, 0x7e), [0; 4]);
    two.model.act_on_window(2, WindowAction::WorkspacePrevious);
    two.shell.sync();
    two.desk.advance(ms(1000));
    assert_eq!(seen(&two.desk, 0x7e), [600, 100, 400, 200]);
}
