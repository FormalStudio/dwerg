//! The question whether a sandboxed app may draw over others, which its first hotkey brings.

use dwerg_comp::control::Level;
use dwerg_protocol::{
    client::dwerg_desktop_v1::Answer, hotkey::client::xx_hotkey_manager_v1::XxHotkeyManagerV1 as Manager,
};
use dwerg_test::Client;
use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1::Layer;

use super::{
    hotkeys::{NONE, SYM_F9, wants},
    inhibit::{ask, follower},
    *,
};
use crate::{
    guests::layers::overlay,
    windows::{RED, app, client::App, rgba},
};

const APP: &str = "org.example.Sandboxed";

fn boxed(desk: &Desk) -> App {
    App::new(desk.connect_as(Client::Sandboxed).connection.clone())
}

fn talks(app: &mut App) {
    let manager = app.bind::<Manager>();
    assert_eq!(wants(app, &manager, SYM_F9, NONE).1, "Bound", "whatever was said of its overlay");
}

/// How often each of the two globals is announced to it.
fn offered(app: &mut App) -> [usize; 2] {
    app.sync();
    ["zwlr_layer_shell_v1", "zwlr_foreign_toplevel_manager_v1"]
        .map(|name| app.heard.globals.iter().filter(|global| global.1 == name).count())
}

#[test]
fn an_app_that_the_user_allows_hears_of_the_globals_while_it_runs() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = follower(&desk);
    let mut plain = app(&desk);
    talks(&mut plain);
    let (mut talk, mut other) = (boxed(&desk), boxed(&desk));
    assert_eq!(shell.asked(), [], "one that is in no sandbox has them");
    talks(&mut talk);
    assert_eq!(shell.asked(), ask(1, APP));
    assert_eq!(offered(&mut talk), [0, 0]);
    shell.answer(1, Answer::Allow);
    assert_eq!([offered(&mut talk), offered(&mut other), offered(&mut boxed(&desk))], [[1, 1]; 3]);
    assert_eq!(offered(&mut plain), [1, 1]);
    overlay(&mut talk, Layer::Overlay, (100, 100), RED);
    desk.frame();
    assert_eq!(desk.capture(1).at(320, 240), rgba(RED), "it is there");
    talks(&mut boxed(&desk));
    assert_eq!(shell.asked(), []);
    settings(&desk, &format!("apps.{APP:?}.overlays = false"));
    assert_eq!(offered(&mut boxed(&desk)), [0, 0], "the settings can change it");
}

#[test]
fn a_no_and_what_the_settings_say_are_never_asked_again() {
    for says in [None, Some(false), Some(true)] {
        let desk = Desk::start(&["640x480"]);
        let mut shell = follower(&desk);
        if let Some(says) = says {
            settings(&desk, &format!("apps.{APP:?}.overlays = {says}"));
        }
        let mut talk = boxed(&desk);
        talks(&mut talk);
        if says.is_none() {
            assert_eq!(shell.asked(), ask(1, APP));
            shell.answer(1, Answer::Deny);
        }
        talks(&mut talk);
        drop(talk);
        desk.settle();
        talks(&mut boxed(&desk));
        assert_eq!(shell.asked(), []);
        assert_eq!(offered(&mut boxed(&desk)), [usize::from(says == Some(true)); 2]);
    }
}

#[test]
fn one_that_was_closed_is_asked_once_more_when_the_app_starts_again() {
    let desk = Desk::start(&["640x480"]);
    let mut shell = follower(&desk);
    let (mut talk, helper) = (boxed(&desk), boxed(&desk));
    talks(&mut talk);
    assert_eq!(shell.asked(), ask(1, APP));
    shell.answer(1, Answer::Closed);
    assert_eq!(offered(&mut talk), [0, 0]);
    drop(talk);
    let mut same = boxed(&desk);
    talks(&mut same);
    assert_eq!(shell.asked(), [], "a part of it still runs");
    drop((same, helper));
    desk.settle();
    let mut again = boxed(&desk);
    talks(&mut again);
    assert_eq!(shell.asked(), ask(2, APP));
    shell.answer(2, Answer::Closed);
    drop(again);
    desk.settle();
    talks(&mut boxed(&desk));
    assert_eq!(shell.asked(), []);
}

#[test]
fn nobody_is_asked_over_a_game() {
    // One of X11 can keep itself out of the lists.
    for listed in [true, false] {
        let desk = Desk::start(&["640x480"]);
        let mut shell = follower(&desk);
        let mut playing = desk.connect();
        let app = "steam_app_620".to_string();
        desk.control(&Command::Wish { app: app.clone(), place: None, level: Level::Normal, listed, focus: true });
        let game = playing.window(&app, (100, 100), 0xff00_ff00);
        assert_eq!(desk.report().windows.len(), usize::from(listed));
        game.toplevel.set_fullscreen(None);
        playing.sync();
        let mut talk = boxed(&desk);
        talks(&mut talk);
        assert_eq!(shell.asked(), []);
        game.toplevel.unset_fullscreen();
        playing.sync();
        assert_eq!(shell.asked(), ask(1, APP));
    }
}
