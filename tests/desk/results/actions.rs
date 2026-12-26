//! A scripted shell answers the requests from search until Quick Settings can do it here.

#[path = "../../../crates/dwerg-shell/src/results/system.rs"]
mod system;

use dwerg_protocol::client::dwerg_desktop_v1::{End, Event};
use dwerg_test::{Client, Desk, Role};
use wayland_client::{WEnum, protocol::wl_keyboard};

use super::*;
use system::System;

#[test]
fn an_app_keeps_the_first_place_for_a_prefix_of_an_action() {
    let stage = Scene { apps: &[("RestartStudio", "utilities-terminal")], ..Scene::default() }.open();
    stage.overview(1);
    query(&stage, "res");
    stage.key(ENTER);
    stage.starts("RestartStudio");
    assert!(!stage.desk.report().holding_session);
}

#[test]
fn ending_the_session_waits_for_the_answer_to_the_question() {
    for (query, expected) in [("log out", End::LogOut), ("restart", End::Restart), ("switch off", End::PowerOff)] {
        let desk = Desk::start(&["640x480"]);
        let mut shell = desk.connect_as(Client::Shell);
        let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
        let dialog = shell.surface(Role::Dialog, "end-session", None, (300, 160));
        shell.fill(&dialog, 0xff35_84e4);
        let open = || desk.report().surfaces.iter().any(|s| s.name == "end-session" && s.open);
        for answer in [&[ESCAPE][..], &[ENTER], &[RIGHT, ENTER]] {
            // Have the compositor deliver the same Wanted that search emits in the shell.
            let action = System::matching(query).next().unwrap();
            shell.heard.desktop.clear();
            model.toggle_surface(action.question().unwrap().into());
            shell.sync();
            let wanted = shell.heard.desktop.iter().find_map(|event| match event {
                Event::Wanted { name, .. } => Some(name.as_str()),
                _ => None,
            });
            let end = match wanted {
                Some("log-out") => End::LogOut,
                Some("restart") => End::Restart,
                Some("power-off") => End::PowerOff,
                other => panic!("no question for {other:?}"),
            };
            assert_eq!(end, expected);
            dialog.role.open();
            dialog.surface.commit();
            shell.sync();
            desk.advance(Duration::from_secs(1));
            assert!(open());
            assert!(!desk.report().locked.0 && !desk.report().holding_session);

            shell.heard.keyboard.clear();
            for &code in answer {
                for pressed in [true, false] {
                    desk.control(&Command::Key { code, pressed });
                }
            }
            shell.sync();
            let keys: Vec<_> = shell
                .heard
                .keyboard
                .iter()
                .filter_map(|event| match event {
                    wl_keyboard::Event::Key { key, state: WEnum::Value(wl_keyboard::KeyState::Pressed), .. } => {
                        Some(*key)
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(keys, answer);
            dialog.role.close();
            // Cancel has focus when the question opens. A second Enter takes it back.
            if keys == [RIGHT, ENTER] {
                model.end_session(end);
            }
            shell.sync();
            desk.advance(Duration::from_secs(1));
            assert!(!open());
            assert_eq!(desk.report().holding_session, answer == [RIGHT, ENTER]);
        }
    }
}
