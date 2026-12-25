//! `zwlr_foreign_toplevel_manager_v1`: the short list of windows for programs without the privilege.

use std::time::Duration;

use dwerg_comp::control::Command;
use dwerg_test::Desk;
use wayland_client::Proxy;
use wayland_protocols_wlr::{
    foreign_toplevel::v1::client::{
        zwlr_foreign_toplevel_handle_v1::ZwlrForeignToplevelHandleV1,
        zwlr_foreign_toplevel_manager_v1::ZwlrForeignToplevelManagerV1,
    },
    layer_shell::v1::client::zwlr_layer_shell_v1::Layer,
};

use super::{
    BLUE, GREEN, RED,
    layers::{bare, show},
};
use crate::windows::{
    app,
    client::{App, Window},
    rgba, shell,
};

/// The states of the protocol, as they come.
const MINIMIZED: u8 = 1;
const ACTIVATED: u8 = 2;
const FULLSCREEN: u8 = 3;

pub fn window(app: &mut App, id: &str, title: &str) -> Window {
    let window = app.bare_window();
    window.toplevel.set_app_id(id.into());
    window.toplevel.set_title(title.into());
    app.paint(&window.surface, (100, 100), BLUE);
    window.surface.commit();
    app.sync();
    window
}

/// Lists that were told much already hear the rest later.
fn hear(desk: &Desk, app: &mut App) {
    desk.advance(Duration::from_millis(100));
    app.sync();
}

/// What an event of a handle says, between its quotes.
fn text(app: &App, handle: &ZwlrForeignToplevelHandleV1, event: &str) -> String {
    let told = app.last(handle, event).unwrap_or_else(|| panic!("no {event}"));
    told.split('"').nth(1).unwrap_or_default().to_owned()
}

/// The app ids of the windows in the list that are open.
pub fn ids(app: &mut App) -> Vec<String> {
    app.sync();
    let open = app.heard.listed.iter().filter(|handle| app.last(*handle, "Closed").is_none());
    let mut ids: Vec<_> = open.map(|handle| text(app, handle, "AppId")).collect();
    ids.sort();
    ids
}

pub fn listed(app: &App, id: &str) -> ZwlrForeignToplevelHandleV1 {
    app.heard.listed.iter().rfind(|handle| text(app, handle, "AppId") == id).unwrap().clone()
}

/// The states a window was last said to have.
fn states(app: &App, handle: &ZwlrForeignToplevelHandleV1) -> Vec<u8> {
    let told = app.last(handle, "State").unwrap();
    let numbers = told.split(['[', ']']).nth(1).unwrap();
    let bytes: Vec<u8> =
        numbers.split(", ").filter(|byte| !byte.is_empty()).map(|byte| byte.parse().unwrap()).collect();
    bytes.chunks(4).map(|number| number[0]).collect()
}

/// Asks for everything there is to ask for.
fn ask_all(app: &mut App, handle: &ZwlrForeignToplevelHandleV1) {
    handle.set_minimized();
    handle.set_maximized();
    handle.unset_fullscreen();
    handle.activate(&app.seat);
    handle.close();
    app.sync();
}

#[test]
fn a_plain_client_hears_which_game_is_in_use_and_can_do_nothing_to_it() {
    let desk = Desk::start(&["640x480"]);
    let (mut notes, mut playing, mut discord) = (app(&desk), app(&desk), app(&desk));
    window(&mut notes, "org.example.Notes", "a secret");
    let game = window(&mut playing, "steam_app_620", "Portal 2");
    game.toplevel.set_fullscreen(None);
    playing.sync();
    let own = window(&mut discord, "com.discordapp.Discord", "Discord");
    let manager = discord.bind::<ZwlrForeignToplevelManagerV1>();
    assert_eq!(ids(&mut discord), ["steam_app_620"], "neither the notes nor its own");
    let handle = listed(&discord, "steam_app_620");
    assert_eq!(text(&discord, &handle, "Title"), "steam_app_620", "not what the game calls itself");
    assert_eq!(states(&discord, &handle), [ACTIVATED, FULLSCREEN]);
    assert!(discord.last(&handle, "OutputEnter").is_some());
    assert_eq!(*discord.told(&handle).last().unwrap(), "Done");

    playing.sync();
    playing.forget();
    let heard = discord.told(&handle).len();
    let before = desk.report().windows;
    ask_all(&mut discord, &handle);
    playing.sync();
    assert_eq!(desk.report().windows, before);
    assert!(playing.told(&game.toplevel).is_empty() && discord.told(&handle).len() == heard);

    // It hears whether it is in use, nothing of its title, and of a window that turns out to be a game.
    game.toplevel.set_title("Portal 2: paused".into());
    playing.sync();
    discord.sync();
    assert_eq!(discord.told(&handle).len(), heard);
    own.toplevel.set_minimized();
    discord.sync();
    assert_eq!(states(&discord, &handle), [ACTIVATED, FULLSCREEN]);
    game.toplevel.set_minimized();
    playing.sync();
    discord.sync();
    assert_eq!(states(&discord, &handle), [FULLSCREEN]);
    desk.control(&Command::Settings { toml: "[apps.\"org.example.Notes\"]\ngame = true".into() });
    discord.sync();
    assert_eq!(ids(&mut discord), ["org.example.Notes", "steam_app_620"]);
    desk.control(&Command::Settings { toml: String::new() });
    discord.sync();
    assert_eq!(ids(&mut discord), ["steam_app_620"]);

    // It wants no new ones, and keeps those it has.
    manager.stop();
    discord.sync();
    window(&mut notes, "steam_app_400", "another");
    game.toplevel.unset_fullscreen();
    playing.sync();
    discord.sync();
    assert_eq!((discord.told(&manager), discord.heard.listed.len()), (vec!["Finished"], 2));
    assert!(!states(&discord, &handle).contains(&FULLSCREEN));
    game.toplevel.destroy();
    playing.sync();
    discord.sync();
    assert_eq!(discord.last(&handle, "Closed"), Some("Closed"));
}

#[test]
fn a_handle_that_was_destroyed_does_not_come_back() {
    let desk = Desk::start(&["640x480"]);
    let (mut playing, mut discord) = (app(&desk), app(&desk));
    let game = window(&mut playing, "steam_app_620", "Portal 2");
    discord.bind::<ZwlrForeignToplevelManagerV1>();
    discord.sync();
    listed(&discord, "steam_app_620").destroy();
    discord.sync();
    game.toplevel.set_fullscreen(None);
    playing.sync();
    discord.sync();
    assert_eq!(discord.heard.listed.len(), 1);
}

#[test]
fn who_has_the_privilege_sees_all_windows_and_is_obeyed() {
    let desk = Desk::start(&["640x480"]);
    let (mut notes, mut shell) = (app(&desk), shell(&desk));
    let note = window(&mut notes, "org.example.Notes", "a note");
    let dialog = window(&mut notes, "org.example.Dialog", "save?");
    dialog.toplevel.set_parent(Some(&note.toplevel));
    notes.sync();
    let manager = shell.bind::<ZwlrForeignToplevelManagerV1>();
    assert_eq!(ids(&mut shell), ["org.example.Dialog", "org.example.Notes"]);
    let [parent, child] = ["org.example.Notes", "org.example.Dialog"].map(|id| listed(&shell, id));
    assert!(shell.last(&child, "Parent").unwrap().contains(&parent.id().to_string()));
    assert!(states(&shell, &child).contains(&ACTIVATED));
    parent.set_fullscreen(None);
    shell.sync();
    assert!(states(&shell, &parent).contains(&FULLSCREEN));
    parent.set_minimized();
    shell.sync();
    assert!(states(&shell, &parent).contains(&MINIMIZED));
    parent.set_maximized();
    shell.sync();
    let now = states(&shell, &parent);
    assert!(now.contains(&ACTIVATED) && !now.contains(&MINIMIZED), "it comes back to be large, and in use");
    manager.stop();
    parent.set_minimized();
    parent.activate(&shell.seat);
    parent.close();
    shell.sync();
    notes.sync();
    assert!(!states(&shell, &parent).contains(&MINIMIZED));
    assert_eq!(notes.last(&note.toplevel, "Close"), Some("Close"));
}

/// As Discord's does it, by the strings in its client: it finds the game, is on its output, and goes there after it.
#[test]
fn an_overlay_finds_the_game_and_follows_it_to_another_output() {
    let desk = Desk::start(&["640x480", "800x600"]);
    let (mut playing, mut discord) = (app(&desk), app(&desk));
    let game = window(&mut playing, "steam_app_620", "Portal 2");
    let place = |playing: &mut App, output: usize, size| {
        game.toplevel.set_fullscreen(Some(&playing.outputs[output]));
        playing.sync();
        playing.ack(&game.xdg);
        playing.paint(&game.surface, size, BLUE);
        game.surface.commit();
        playing.sync();
    };
    place(&mut playing, 0, (640, 480));
    discord.bind::<ZwlrForeignToplevelManagerV1>();
    discord.sync();
    let handle = listed(&discord, "steam_app_620");
    let on = |discord: &App| {
        let told = discord.last(&handle, "OutputEnter").unwrap().to_owned();
        discord.outputs.iter().position(|output| told.contains(&output.id().to_string())).unwrap()
    };
    assert_eq!(on(&discord), 0);
    let first = bare(&discord, Some(&discord.outputs[0]), Layer::Overlay);
    show(&mut discord, &first, (100, 100), GREEN);
    desk.advance(Duration::from_millis(200));
    assert_eq!(desk.capture(1).at(320, 240), rgba(GREEN));

    place(&mut playing, 1, (800, 600));
    discord.sync();
    assert!(discord.last(&handle, "OutputLeave").is_some());
    assert_eq!(on(&discord), 1);
    first.layer.destroy();
    let second = bare(&discord, Some(&discord.outputs[1]), Layer::Overlay);
    show(&mut discord, &second, (100, 100), RED);
    desk.advance(Duration::from_millis(200));
    assert_eq!([desk.capture(2).at(400, 300), desk.capture(2).at(100, 100)], [RED, BLUE].map(rgba));

    // An output that it learns of later has the game on it as well.
    discord.forget();
    let again = discord.output(1);
    discord.sync();
    assert!(discord.last(&handle, "OutputEnter").unwrap().contains(&again.id().to_string()));
}

#[test]
fn an_app_that_never_stops_changing_its_windows_does_not_flood_the_lists() {
    let desk = Desk::start(&["640x480"]);
    let (mut playing, mut discord) = (app(&desk), app(&desk));
    let game = window(&mut playing, "steam_app_620", "0");
    discord.bind::<ZwlrForeignToplevelManagerV1>();
    discord.sync();
    let handle = listed(&discord, "steam_app_620");
    game.toplevel.set_fullscreen(None);
    playing.sync();
    discord.sync();
    assert!(states(&discord, &handle).contains(&FULLSCREEN), "the first news do not wait");
    let rounds = |app: &App| app.told(&handle).iter().filter(|event| **event == "Done").count();
    for _ in 0..200 {
        game.toplevel.unset_fullscreen();
        playing.sync();
        game.toplevel.set_fullscreen(None);
        playing.sync();
    }
    game.toplevel.unset_fullscreen();
    playing.sync();
    discord.sync();
    let told = rounds(&discord);
    assert!((90..=102).contains(&told), "{told}");
    hear(&desk, &mut discord);
    assert_eq!(rounds(&discord), told + 1);
    assert!(!states(&discord, &handle).contains(&FULLSCREEN));
}

/// The names in full are more than fits the socket of a client.
#[test]
fn many_windows_with_long_names_do_not_end_who_lists_them() {
    let desk = Desk::start(&["640x480"]);
    let (mut playing, mut all) = (app(&desk), shell(&desk));
    let games: Vec<_> = (0..120).map(|number| window(&mut playing, "steam_app_620", &number.to_string())).collect();
    all.bind::<ZwlrForeignToplevelManagerV1>();
    all.sync();
    assert_eq!(all.heard.listed.len(), 100, "as many as are told at once");
    desk.advance(Duration::from_secs(5));
    all.sync();
    assert_eq!(all.heard.listed.len(), 120);
    // Two bytes a letter, so that the end is in the middle of one.
    let title = format!("a{}", "é".repeat(1950));
    for some in games.chunks(20) {
        some.iter().for_each(|game| game.toplevel.set_title(title.clone()));
        playing.sync();
    }
    desk.advance(Duration::from_secs(5));
    all.sync();
    let short = format!("a{}", "é".repeat(127));
    assert!(all.heard.listed.iter().all(|handle| text(&all, handle, "Title") == short));
}

#[test]
fn a_title_that_always_moves_does_not_hide_the_news_of_other_windows() {
    let desk = Desk::start(&["640x480"]);
    let (mut playing, mut other, mut all) = (app(&desk), app(&desk), shell(&desk));
    let busy = window(&mut playing, "steam_app_1", "0");
    let quiet = window(&mut other, "steam_app_2", "before");
    all.bind::<ZwlrForeignToplevelManagerV1>();
    all.sync();
    let handle = listed(&all, "steam_app_2");
    let mut number = 0;
    let mut change = |playing: &mut App, times| {
        for _ in 0..times {
            number += 1;
            busy.toplevel.set_title(number.to_string());
            playing.sync();
        }
    };
    change(&mut playing, 150);
    quiet.toplevel.set_title("after".into());
    other.sync();
    for _ in 0..30 {
        change(&mut playing, 5);
        desk.advance(Duration::from_millis(20));
    }
    all.sync();
    assert_eq!(text(&all, &handle, "Title"), "after");
}
