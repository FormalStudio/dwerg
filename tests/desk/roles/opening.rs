//! How surfaces come and go, where they are, and who has the input meanwhile.

use dwerg_comp::control::Command;
use dwerg_test::{Client, Desk, Role, budget};
use wayland_client::Proxy;

use super::{button, key, point, reduce_motion, rest, toggle};
use crate::windows::{
    app,
    client::{App, Part},
    ms, rgba, shell,
};

const BLUE: u32 = 0xff35_84e4;
const GREEN: u32 = 0xff2e_c27e;
const WHITE: u32 = 0xffff_ffff;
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
    assert_eq!(shell.last(&popup.role, "Position"), Some("Position { x: 170, y: 6 }"));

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
fn what_turns_round_keeps_its_place_and_speed_and_settles_once() {
    for role in [Role::Popup, Role::Banner, Role::Dialog] {
        let desk = Desk::start(&["640x480@1000"]);
        let mut shell = shell(&desk);
        let part = shell.part(role, "it", None, (300, 200));
        shell.fill(&part, (300, 200), WHITE);
        // How light it is, and where its lower edge is.
        let look = |_| {
            desk.advance(ms(1));
            let picture = desk.capture(1);
            let light = |y: u32| i32::from(picture.at(320, y)[0]);
            let edge = (0..479).max_by_key(|y| light(*y) - light(*y + 1)).unwrap();
            [light(edge / 2), edge as i32]
        };
        open(&mut shell, &part);
        if role == Role::Banner {
            // It begins above the output, and needs this long to have a lower edge.
            desk.advance(ms(1));
        }
        let mut seen: Vec<_> = (0..30).map(look).collect();
        part.role.close();
        shell.sync();
        seen.extend((0..30).map(look));
        for what in [0, 1] {
            let jump = seen.windows(2).map(|two| two[1][what].abs_diff(two[0][what])).max();
            assert!(jump <= Some(6), "{role:?}: {seen:?}");
        }
        assert!(seen[34][0] > seen[29][0], "it keeps its speed for a moment: {role:?}: {seen:?}");
        assert!(seen[59][0] < seen[34][0], "{role:?}: {seen:?}");
        desk.advance(ms(500));
        shell.sync();
        assert_eq!(events(&shell, &part), ["Opened", "Visibility", "Closed", "Settled", "Visibility"]);
    }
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
    desk.advance(ms(200));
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
fn an_output_that_comes_while_a_dialog_is_open_is_dark_as_well() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = shell(&desk);
    let dialog = shell.part(Role::Dialog, "password", None, (200, 100));
    shell.fill(&dialog, (200, 100), BLUE);
    open(&mut shell, &dialog);
    rest(&desk);
    desk.control(&Command::Connect { output: "640x480".into() });
    rest(&desk);
    let dark = desk.capture(1).at(20, 20);
    assert_eq!(desk.capture(2).at(20, 20), dark);
    dialog.role.close();
    shell.sync();
    rest(&desk);
    let light = desk.capture(1).at(20, 20);
    assert!(light[0] > dark[0]);
    assert_eq!(desk.capture(2).at(20, 20), light);
}

#[test]
fn a_popup_closes_with_its_output_and_is_seen_on_no_other() {
    let desk = Desk::start(&["640x480", "640x480"]);
    let mut shell = shell(&desk);
    let popup = popup(&mut shell, "calendar", BLUE);
    desk.frame();
    let empty = desk.capture(1);
    point(&desk, 900., 300.);
    open(&mut shell, &popup);
    desk.advance(ms(60));
    shell.sync();
    shell.forget();
    desk.control(&Command::Disconnect { output: 2 });
    shell.sync();
    assert_eq!(events(&shell, &popup), ["Visibility", "Closed", "Settled"]);
    for _ in 0..5 {
        desk.frame();
        assert!(desk.capture(1) == empty);
    }
    let surface = desk.report().surfaces[0].clone();
    assert_eq!((surface.open, surface.output), (false, 1));
    shell.forget();
    open(&mut shell, &popup);
    rest(&desk);
    shell.sync();
    assert_eq!(desk.capture(1).at(320, 100), rgba(BLUE), "it can open there");
    assert_eq!(events(&shell, &popup), ["Opened", "Visibility", "Settled", "Position"]);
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
    desk.advance(ms(200));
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
    rest(&desk);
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
fn the_picture_of_a_menu_that_fades_is_kept_until_it_is_gone() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = shell(&desk);
    let popup = popup(&mut shell, "quick-settings", BLUE);
    open(&mut shell, &popup);
    let menu = shell.bare_popup(None, &shell.below((60, 40), (10, 10, 20, 20)));
    popup.role.get_popup(&menu.popup);
    shell.show_popup(&menu, (60, 40), GREEN);
    rest(&desk);
    let kept = || desk.report().outputs[0].pictures;
    let with_menu = kept();
    menu.popup.destroy();
    menu.xdg.destroy();
    menu.surface.destroy();
    shell.sync();
    desk.frame();
    assert_eq!(kept(), with_menu, "it can still be seen, though its surface is gone");
    rest(&desk);
    assert_eq!(kept(), with_menu - 1);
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
    let made = shell.part(Role::Popup, "run-command", None, (200, 100));
    // GPUI has said more than its size before it has a picture.
    made.surface.commit();
    shell.fill(&made, (200, 100), BLUE);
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
    desk.control(&Command::Lock(true));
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

    desk.control(&Command::Lock(false));
    app.sync();
    assert!(app.last(&app.keyboard, "Enter").is_some(), "it goes back");
}

#[test]
fn a_banner_is_under_the_panel_and_has_the_keyboard_only_when_it_asks() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    app.window((300, 300), GREEN);
    let mut shell = shell(&desk);
    let panel = shell.part(Role::Panel, "", Some(0), (0, 32));
    shell.fill(&panel, (640, 32), BLUE);
    let banner = shell.part(Role::Banner, "", None, (200, 60));
    shell.fill(&banner, (200, 60), GREEN);
    open(&mut shell, &banner);
    assert_eq!(desk.report().surfaces[1].rect, Some([220., 36., 200., 60.]));
    for part in [&panel, &banner] {
        app.sync();
        app.forget();
        shell.forget();
        part.role.set_keyboard(1);
        shell.sync();
        app.sync();
        let entered = shell.last(&shell.keyboard, "Enter").unwrap().contains(&format!("{:?}", part.surface));
        assert!(entered && app.last(&app.keyboard, "Leave").is_some());
        part.role.set_keyboard(0);
        shell.sync();
        app.sync();
        assert!(app.last(&app.keyboard, "Enter").is_some(), "it goes back");
    }
}

#[test]
fn a_banner_comes_in_over_the_edge_that_it_belongs_to() {
    for (position, at, inner) in [("top", [220., 36.], 120), ("bottom-right", [428., 408.], 380)] {
        let desk = Desk::start(&["640x480@1000"]);
        desk.control(&Command::Settings { toml: format!("notifications.position = \"{position}\"") });
        let mut shell = shell(&desk);
        let panel = shell.part(Role::Panel, "", Some(0), (0, 32));
        shell.fill(&panel, (640, 32), BLUE);
        let banner = shell.part(Role::Banner, "", None, (200, 60));
        shell.fill(&banner, (200, 60), WHITE);
        rest(&desk);
        let x = at[0] as u32 + 100;
        let empty = desk.capture(1).at(x, inner);
        open(&mut shell, &banner);
        assert_eq!(desk.report().surfaces[1].rect, Some([at[0], at[1], 200., 60.]), "{position}");
        // Nothing of it is on the side that it does not come from, all the way in.
        for _ in 0..40 {
            desk.advance(ms(5));
            assert_eq!(desk.capture(1).at(x, inner), empty, "{position}");
        }
        assert_ne!(desk.capture(1).at(x, at[1] as u32 + 30), empty, "{position}");
        banner.role.close();
        shell.sync();
        for _ in 0..40 {
            desk.advance(ms(5));
            assert_eq!(desk.capture(1).at(x, inner), empty, "{position}");
        }
    }
}

#[test]
fn a_press_on_the_bar_leaves_the_popup_to_the_shell() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = shell(&desk);
    let panel = shell.part(Role::Panel, "", Some(0), (0, 32));
    shell.fill(&panel, (640, 32), GREEN);
    let popup = popup(&mut shell, "calendar", BLUE);
    open(&mut shell, &popup);
    rest(&desk);
    point(&desk, 20., 16.);
    button(&desk, true);
    button(&desk, false);
    shell.sync();
    assert!(shell.last(&popup.role, "Closed").is_none());
    assert!(shell.last(&shell.pointer, "Button").is_some(), "its button hears the press");
}

#[test]
fn the_shell_hears_when_a_lock_or_a_display_that_is_off_hides_a_surface() {
    let desk = Desk::start(&["640x480", "640x480"]);
    desk.control(&Command::LockProgram(vec!["true".into()]));
    desk.control(&Command::Settings { toml: "bar.displays = \"all\"".into() });
    let mut shell = shell(&desk);
    let panels = [0, 1].map(|output| {
        let panel = shell.part(Role::Panel, "", Some(output), (0, 32));
        shell.fill(&panel, (640, 32), GREEN);
        panel
    });
    let mut heard = |command: &Command| {
        shell.forget();
        desk.control(command);
        desk.frame();
        shell.sync();
        panels.each_ref().map(|panel| shell.last(&panel.role, "Visibility").map(|told| told.contains("Shown")))
    };
    assert_eq!(heard(&Command::Power { output: 2, on: false }), [None, Some(false)]);
    assert_eq!(heard(&Command::Lock(true)), [Some(false), None]);
    assert_eq!(heard(&Command::Power { output: 2, on: true }), [None; 2], "it is locked still");
    assert_eq!(heard(&Command::Lock(false)), [Some(true); 2]);
}

#[test]
fn with_reduced_motion_a_popup_fades_in_its_place() {
    let begins = |reduced| {
        let desk = Desk::start(&["640x480@1000"]);
        if reduced {
            reduce_motion(&desk);
        }
        let mut shell = shell(&desk);
        let popup = popup(&mut shell, "calendar", WHITE);
        desk.advance(ms(5));
        let before = desk.capture(1).at(320, 204);
        open(&mut shell, &popup);
        desk.advance(ms(20));
        // The second pixel from the lower edge that it has at rest.
        let edge = desk.capture(1).at(320, 204);
        (edge[0] > before[0], desk.capture(1).at(320, 100)[0] < 200)
    };
    assert_eq!(begins(true), (true, true));
    assert_eq!(begins(false), (false, true), "else it comes from further up and grows");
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

#[test]
fn the_open_menu_changes_place_and_size_as_one_picture() {
    let desk = Desk::start(&["960x640@1000"]);
    let mut shell = shell(&desk);
    let bar = shell.part(Role::Panel, "", Some(0), (0, 32));
    shell.fill(&bar, (960, 32), GREEN);
    let small = shell.part(Role::Popup, "small", None, (160, 120));
    small.role.set_anchor(&bar.role, 120., 0., 40., 32.);
    shell.fill(&small, (160, 120), WHITE);
    let large = shell.part(Role::Popup, "large", None, (320, 320));
    large.role.set_anchor(&bar.role, 740., 0., 40., 32.);
    shell.fill(&large, (320, 320), WHITE);
    open(&mut shell, &small);
    rest(&desk);
    let span = || {
        let image = desk.capture(1);
        let lit = |x, y| image.at(x, y)[0] > 120;
        let xs: Vec<_> = (0..960).filter(|x| lit(*x, 95)).collect();
        let center = xs[xs.len() / 2];
        let height = (32..640).filter(|y| lit(center, *y)).count();
        (xs[0], xs.len(), height)
    };
    let start = span();
    open(&mut shell, &large);
    desk.advance(ms(50));
    let middle = span();
    open(&mut shell, &small);
    desk.advance(ms(30));
    let back = span();
    rest(&desk);
    assert_eq!(span(), start);
    open(&mut shell, &large);
    rest(&desk);
    let end = span();
    assert!(start.0 < back.0 && back.0 < middle.0 && middle.0 < end.0, "{start:?} {back:?} {middle:?} {end:?}");
    assert!(start.1 < middle.1 && middle.1 < end.1);
    assert!(start.2 < middle.2 && middle.2 < end.2);

    let third = shell.part(Role::Popup, "third", None, (230, 160));
    third.role.set_anchor(&bar.role, 440., 0., 40., 32.);
    shell.fill(&third, (230, 160), WHITE);
    open(&mut shell, &small);
    desk.advance(ms(20));
    open(&mut shell, &third);
    desk.advance(ms(50));
    let frame = desk.capture(1);
    let columns: Vec<_> = (0..960).filter(|x| frame.at(*x, 95)[0] > 45).collect();
    assert!(columns.windows(2).all(|pair| pair[1] == pair[0] + 1), "the first popup split off");
    assert!(columns.len() < 280, "three menus should still share one outline");
    rest(&desk);
    open(&mut shell, &large);
    rest(&desk);

    reduce_motion(&desk);
    open(&mut shell, &small);
    desk.advance(ms(50));
    let picture = desk.capture(1);
    assert!(picture.at(480, 95)[0] < 120, "no travel across the display with reduced motion");
    rest(&desk);
    assert_eq!(span(), start);
}
