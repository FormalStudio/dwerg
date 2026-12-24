//! How surfaces come and go, where they are, and who has the input meanwhile.

use dwerg_comp::control::Command;
use dwerg_test::{Client, Desk, Role, budget};
use wayland_client::Proxy;

use super::{button, key, point, rest, toggle};
use crate::windows::{
    app,
    client::{App, Part},
    ms, rgba, shell,
};

const BLUE: u32 = 0xff35_84e4;
const GREEN: u32 = 0xff2e_c27e;
/// `KEY_A`.
const A: u32 = 30;

fn popup(shell: &mut App, name: &str, color: u32) -> Part {
    let popup = shell.part(Role::Popup, name, None, (300, 200));
    shell.fill(&popup, (300, 200), color);
    popup
}

fn open(shell: &mut App, part: &Part) {
    part.role.open();
    part.surface.commit();
    shell.sync();
}

fn events(shell: &App, part: &Part) -> Vec<String> {
    let name = |event: &str| event.split([' ', '{']).next().unwrap_or_default().to_owned();
    let quiet = ["Bounds", "Configure", "Notch"];
    shell.told(&part.role).into_iter().map(name).filter(|name| !quiet.contains(&name.as_str())).collect()
}

#[test]
fn a_popup_moves_in_and_out_and_the_shell_hears_when_it_rests() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = shell(&desk);
    let popup = popup(&mut shell, "calendar", BLUE);
    let at = |x, y| desk.capture(1).at(x, y);
    desk.frame();
    let empty = at(320, 100);
    desk.control(&Command::Reset);
    toggle(&desk, "calendar");
    desk.frame();
    assert_ne!(at(320, 100), empty, "it is there on the next frame");
    budget!("protocols", "key-to-frame", desk.report().frames.len() as u32);
    desk.advance(ms(50));
    assert_ne!(at(320, 100), rgba(BLUE), "it is on its way");
    shell.sync();
    assert_eq!(events(&shell, &popup), ["Opened", "Visibility"]);
    rest(&desk);
    shell.sync();
    assert_eq!(at(320, 100), rgba(BLUE));
    assert_eq!(events(&shell, &popup), ["Opened", "Visibility", "Settled", "Position"]);
    assert_eq!(shell.last(&popup.role, "Position"), Some("Position { x: 170, y: 8 }"));

    shell.forget();
    popup.role.close();
    shell.sync();
    desk.advance(ms(50));
    assert_ne!(at(320, 100), empty);
    shell.sync();
    assert_eq!(events(&shell, &popup), ["Closed"], "it can still be seen");
    rest(&desk);
    shell.sync();
    assert_eq!(at(320, 100), empty);
    assert_eq!(events(&shell, &popup), ["Closed", "Settled", "Visibility"]);
}

#[test]
fn a_popup_that_turns_round_settles_once() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = shell(&desk);
    let popup = popup(&mut shell, "calendar", BLUE);
    toggle(&desk, "calendar");
    desk.advance(ms(60));
    let before = desk.capture(1).at(320, 100);
    toggle(&desk, "calendar");
    desk.advance(ms(1));
    let after = desk.capture(1).at(320, 100);
    assert!(before[2].abs_diff(after[2]) < 40, "no jump: {before:?}, {after:?}");
    rest(&desk);
    shell.sync();
    assert_eq!(events(&shell, &popup), ["Opened", "Visibility", "Closed", "Settled", "Visibility"]);
}

#[test]
fn one_popup_is_open_at_a_time_and_none_under_a_dialog_or_in_the_overview() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = shell(&desk);
    let calendar = popup(&mut shell, "calendar", BLUE);
    let settings = popup(&mut shell, "quick-settings", GREEN);
    let dialog = shell.part(Role::Dialog, "password", None, (200, 100));
    shell.fill(&dialog, (200, 100), BLUE);
    let reason = |shell: &App, part: &Part| shell.last(&part.role, "Closed").map(str::to_owned);
    open(&mut shell, &calendar);
    open(&mut shell, &settings);
    assert_eq!(reason(&shell, &calendar).unwrap(), "Closed { reason: Value(Replaced) }");
    open(&mut shell, &dialog);
    assert_eq!(reason(&shell, &settings).unwrap(), "Closed { reason: Value(Desktop) }");
    dialog.role.close();
    shell.forget();
    open(&mut shell, &settings);
    desk.control(&Command::Overview { view: 1 });
    shell.sync();
    assert_eq!(reason(&shell, &settings).unwrap(), "Closed { reason: Value(Desktop) }");
}

#[test]
fn a_dialog_takes_every_key_and_press_and_darkens_what_is_behind_it() {
    let desk = Desk::start(&["640x480", "640x480"]);
    let mut app = app(&desk);
    let window = app.window((640, 480), GREEN);
    let mut shell = shell(&desk);
    let dialog = shell.part(Role::Dialog, "password", None, (200, 100));
    shell.fill(&dialog, (200, 100), BLUE);
    point(&desk, 20., 20.);
    desk.frame();
    let light = [desk.capture(1).at(20, 20), desk.capture(2).at(20, 20)];
    app.sync();
    app.forget();
    open(&mut shell, &dialog);
    rest(&desk);
    app.sync();
    assert_eq!(app.last(&app.keyboard, "Leave").map(|_| ()), Some(()));
    let half = |color: [u8; 4]| [color[0] / 2, color[1] / 2, color[2] / 2];
    for (output, light) in light.into_iter().enumerate() {
        let dark = desk.capture(output as u32 + 1).at(20, 20);
        let near = half(light).iter().zip(dark).all(|(a, b)| a.abs_diff(b) <= 1);
        assert!(near, "output {output} went from {light:?} to {dark:?}");
    }
    assert_eq!(desk.capture(1).at(320, 240), rgba(BLUE));
    app.forget();
    button(&desk, true);
    button(&desk, false);
    key(&desk, A, true);
    key(&desk, A, false);
    app.sync();
    shell.sync();
    assert!(desk.report().surfaces[0].open);
    assert_eq!(app.told(&app.pointer), [""; 0]);
    assert_eq!(app.told(&app.keyboard), [""; 0]);
    assert!(shell.last(&shell.keyboard, "Key {").is_some());
    dialog.role.close();
    shell.sync();
    app.sync();
    assert!(app.last(&app.keyboard, "Enter").is_some(), "it goes back to {:?}", window.surface.id());
    rest(&desk);
    assert_eq!(desk.capture(1).at(20, 20), light[0]);
}

#[test]
fn a_popup_that_closes_takes_no_input_any_more() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    app.window((640, 480), GREEN);
    let mut shell = shell(&desk);
    let popup = popup(&mut shell, "calendar", BLUE);
    point(&desk, 320., 100.);
    open(&mut shell, &popup);
    desk.frame();
    shell.sync();
    assert!(shell.last(&shell.pointer, "Enter").is_some(), "it is under a pointer that rests");
    app.sync();
    app.forget();
    popup.role.close();
    shell.sync();
    app.sync();
    assert!(shell.last(&shell.pointer, "Leave").is_some());
    assert!(app.last(&app.pointer, "Enter").is_some(), "though the popup can still be seen");
    assert!(app.last(&app.keyboard, "Enter").is_some());
}

#[test]
fn a_press_beside_a_menu_of_the_shell_closes_the_menu_and_not_what_it_hangs_from() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = shell(&desk);
    let popup = popup(&mut shell, "quick-settings", BLUE);
    open(&mut shell, &popup);
    rest(&desk);
    let menu = shell.bare_popup(None, &shell.below((60, 40), (10, 10, 20, 20)));
    popup.role.get_popup(&menu.popup);
    menu.popup.grab(&shell.seat, 0);
    shell.show_popup(&menu, (60, 40), GREEN);
    desk.frame();
    assert_eq!(desk.capture(1).at(170 + 20, 8 + 40), rgba(GREEN));
    point(&desk, 400., 180.);
    shell.sync();
    shell.forget();
    button(&desk, true);
    button(&desk, false);
    shell.sync();
    assert_eq!(shell.told(&menu.popup), ["PopupDone"]);
    assert!(shell.last(&shell.pointer, "Button").is_none(), "the press goes no further");
    assert!(desk.report().surfaces[0].open);
    point(&desk, 20., 400.);
    button(&desk, true);
    assert!(!desk.report().surfaces[0].open);
}

#[test]
fn a_popup_on_an_output_that_just_came_into_use_is_there_scaled_and_then_sharp() {
    let desk = Desk::start(&["640x480", "1280x960*2"]);
    let mut shell = shell(&desk);
    let popup = popup(&mut shell, "calendar", BLUE);
    point(&desk, 900., 300.);
    let empty = desk.capture(2).at(640, 200);
    toggle(&desk, "calendar");
    desk.frame();
    assert_ne!(desk.capture(2).at(640, 200), empty, "there on the next frame");
    rest(&desk);
    let shown = desk.capture(2);
    let edges = |image: &dwerg_test::Image| [(340, 16), (939, 415)].map(|(x, y)| image.at(x, y + 40));
    assert_eq!(shown.at(640, 200), rgba(BLUE));
    assert_eq!(desk.report().surfaces[0].picture, Some((300, 200)));
    shell.sync();
    assert_eq!(shell.last(&popup.surface, "PreferredBufferScale"), Some("PreferredBufferScale { factor: 2 }"));
    // Rows of one device pixel each, which only a picture of that scale can have.
    popup.surface.set_buffer_scale(2);
    shell.paint_with(&popup.surface, (600, 400), |_, y| if y % 2 == 0 { BLUE } else { GREEN });
    popup.surface.commit();
    shell.sync();
    desk.frame();
    let sharp = desk.capture(2);
    assert_eq!([sharp.at(640, 200), sharp.at(640, 201)], [rgba(BLUE), rgba(GREEN)]);
    assert_eq!(edges(&sharp).map(|c| c == empty), edges(&shown).map(|c| c == empty), "at the same size");
}

#[test]
fn a_surface_a_key_asked_for_opens_with_its_first_picture() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = shell(&desk);
    let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    shell.sync();
    toggle(&desk, "run-command");
    shell.sync();
    assert_eq!(shell.last(&model, "Wanted"), Some("Wanted { name: \"run-command\", output: 1 }"));
    popup(&mut shell, "run-command", BLUE);
    assert!(desk.report().surfaces[0].open);
    popup(&mut shell, "calendar", BLUE);
    assert!(!desk.report().surfaces[1].open, "nobody asked for that one");
}

#[test]
fn a_pointer_that_moves_over_a_still_desktop_costs_nobody_a_frame() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = shell(&desk);
    let panel = shell.part(Role::Panel, "", Some(0), (0, 32));
    shell.fill(&panel, (640, 32), BLUE);
    let mut app = app(&desk);
    app.window((300, 300), GREEN);
    rest(&desk);
    desk.control(&Command::Reset);
    let moves = 40;
    for i in 0..moves {
        point(&desk, f64::from(i) * 16., f64::from(i) * 10.);
        desk.frame();
    }
    budget!("protocols", "pointer-frames", desk.report().frames.len() as f64 / f64::from(moves));
}

#[test]
fn a_lock_has_the_keyboard_from_its_first_picture_on() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    app.window((640, 480), GREEN);
    let mut shell = shell(&desk);
    let popup = popup(&mut shell, "calendar", BLUE);
    let mut lock = App::new(desk.connect_as(Client::Lock).connection.clone());
    let screen = lock.part(Role::Lock, "", Some(0), (640, 480));
    lock.fill(&screen, (640, 480), BLUE);
    app.sync();
    app.forget();
    popup.role.open();
    popup.surface.commit();
    shell.sync();
    toggle(&desk, "calendar");
    key(&desk, A, true);
    key(&desk, A, false);
    for client in [&mut app, &mut shell, &mut lock] {
        client.sync();
    }
    assert!(lock.last(&lock.keyboard, "Key {").is_some());
    assert_eq!(app.told(&app.keyboard), [""; 0]);
    assert!(shell.last(&shell.keyboard, "Key {").is_none());
    assert!(shell.last(&popup.role, "Opened").is_none(), "nothing opens under it");

    screen.surface.attach(None, 0, 0);
    screen.surface.commit();
    lock.sync();
    app.sync();
    assert!(app.last(&app.keyboard, "Enter").is_some(), "it goes back");
}

#[test]
fn a_dash_that_asks_has_the_keyboard_before_search_until_it_lets_go_or_is_hidden() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = shell(&desk);
    let search = shell.part(Role::Search, "", Some(0), (300, 40));
    shell.fill(&search, (300, 40), BLUE);
    let dash = shell.part(Role::Dash, "", Some(0), (300, 60));
    shell.fill(&dash, (300, 60), GREEN);
    // Who hears a key that is pressed now: the search or the dash.
    let typed = |shell: &mut App| {
        key(&desk, A, true);
        key(&desk, A, false);
        shell.sync();
        assert!(shell.last(&shell.keyboard, "Key {").is_some());
        let entered = shell.last(&shell.keyboard, "Enter").unwrap();
        [&search, &dash].map(|part| entered.contains(&format!("{:?}", part.surface)))
    };
    let (to_search, to_dash) = ([true, false], [false, true]);
    desk.control(&Command::Overview { view: 1 });
    assert_eq!(typed(&mut shell), to_search);
    dash.role.set_keyboard(1);
    shell.sync();
    assert_eq!(typed(&mut shell), to_dash);
    dash.role.set_keyboard(0);
    shell.sync();
    assert_eq!(typed(&mut shell), to_search);

    dash.role.set_keyboard(1);
    shell.sync();
    desk.control(&Command::Overview { view: 0 });
    desk.control(&Command::Overview { view: 1 });
    assert_eq!(typed(&mut shell), to_search, "the overview was closed in between");
}

#[test]
fn a_dash_has_a_material_of_its_own() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = shell(&desk);
    let dash = shell.part(Role::Dash, "", Some(0), (300, 60));
    shell.fill(&dash, (300, 60), 0);
    desk.control(&Command::Overview { view: 1 });
    rest(&desk);
    assert_eq!(desk.capture(1).at(320, 480 - 12 - 30), rgba(0xff38_383b));
}
