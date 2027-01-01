//! Workspaces that belong to a display.

use std::collections::BTreeMap;

use dwerg_comp::control::Command;
use dwerg_protocol::client::dwerg_desktop_v1::DwergDesktopV1;
use dwerg_test::Desk;

use super::{
    BLUE, app, button, ms, place, pointer,
    rules::{model, settings},
    switch::{SUPER, key, tap},
};
use crate::windows::{
    click,
    client::{App, Window},
    window_at,
};

const SHIFT: u32 = 42;
const A: u32 = 30;
/// Four workspaces, of which the second and the third are on the other display, each named in another way.
const PINS: &str = r#"
    workspaces.count = 4
    workspaces.displays = "separate"
    workspaces.pin = [
        { workspace = 2, output = "DP-9" },
        { workspace = 2, output = "HEADLESS-2" },
        { workspace = 3, output = "Headless 2" },
    ]
"#;

/// The numbers of the workspaces on each display, and which one it shows.
fn rows(shell: &mut App, model: &DwergDesktopV1) -> Vec<(u32, Vec<u32>, u32)> {
    shell.sync();
    let mut on = BTreeMap::<u32, Vec<_>>::new();
    let mut last = BTreeMap::new();
    for told in shell.told(model) {
        let numbers = || told.split(|c: char| !c.is_ascii_digit()).filter_map(|part| part.parse::<u32>().ok());
        if told.starts_with("Workspace {") {
            let [id, output, index, number, active] = numbers().collect::<Vec<_>>().try_into().unwrap();
            last.insert(id, (output, [index, number, active]));
        } else if told.starts_with("WorkspaceRemoved") {
            last.remove(&numbers().next().unwrap());
        }
    }
    for (output, workspace) in last.into_values() {
        on.entry(output).or_default().push(workspace);
    }
    let row = |(output, mut row): (u32, Vec<[u32; 3]>)| {
        row.sort_unstable();
        let shown = row.iter().find(|[_, _, active]| *active == 1).unwrap()[1];
        (output, row.iter().map(|[_, number, _]| *number).collect(), shown)
    };
    on.into_iter().map(row).collect()
}

/// Super and a number, with Shift to take the window along.
fn go(desk: &Desk, number: u32, with_window: bool) {
    key(desk, SUPER, true);
    if with_window {
        key(desk, SHIFT, true);
    }
    tap(desk, 1 + number);
    if with_window {
        key(desk, SHIFT, false);
    }
    key(desk, SUPER, false);
    desk.advance(ms(500));
}

fn opens(desk: &Desk, app: &mut App, name: &str) -> Window {
    let surface = app.surface();
    let xdg = app.wm.get_xdg_surface(&surface, &app.handle, ());
    let toplevel = xdg.get_toplevel(&app.handle, ());
    toplevel.set_app_id(name.into());
    surface.commit();
    app.sync();
    app.ack(&xdg);
    app.paint(&surface, (300, 200), BLUE);
    surface.commit();
    app.sync();
    desk.advance(ms(500));
    Window { surface, xdg, toplevel }
}

#[test]
fn a_number_leads_to_its_display_and_takes_the_pointer_along() {
    let desk = Desk::start(&["1280x800", "1000x600"]);
    settings(&desk, PINS);
    let (mut shell, model) = model(&desk);
    let start = [(1, vec![1, 4], 1), (2, vec![2, 3], 3)];
    assert_eq!(rows(&mut shell, &model), start, "a display goes on with the workspace that it had");
    pointer(&desk, 320., 400.);
    go(&desk, 2, false);
    assert_eq!(desk.report().pointer, (1530., 300.), "a quarter from the left and in the middle, as before");
    assert_eq!(rows(&mut shell, &model), [(1, vec![1, 4], 1), (2, vec![2, 3], 2)]);
    let mut app = app(&desk);
    let _window = opens(&desk, &mut app, "notes");
    assert!(place(&desk, 1)[0] >= 1280., "a new window is where the user went");
    // Another one of the same display leaves the pointer where it is.
    pointer(&desk, 1300., 10.);
    go(&desk, 3, false);
    assert_eq!(desk.report().pointer, (1300., 10.));
    go(&desk, 2, false);
    // With the window in use, which stays in use.
    go(&desk, 4, true);
    assert!(place(&desk, 1)[0] < 1280.);
    assert_eq!(rows(&mut shell, &model), [(1, vec![1, 4], 4), (2, vec![2, 3], 2)]);
    assert!(desk.report().pointer.0 < 1280.);

    // Where only one display has numbers the pointer stays. The workspace that it shows is the second of its own ones.
    settings(&desk, "workspaces.count = 4");
    assert_eq!(rows(&mut shell, &model), [(1, vec![1, 2, 3, 4], 2), (2, vec![1], 1)]);
    pointer(&desk, 1500., 300.);
    go(&desk, 3, false);
    assert_eq!((desk.report().pointer, rows(&mut shell, &model)[0].2), ((1500., 300.), 3));
}

#[test]
fn the_pointer_stays_with_what_a_hand_holds() {
    let desk = Desk::start(&["1280x800", "1000x600"]);
    settings(&desk, PINS);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "notes", (100., 100.), (300, 200), BLUE);
    super::grab(&desk, &mut app, &window, 150., 150.);
    pointer(&desk, 200., 200.);
    go(&desk, 2, false);
    assert_eq!(desk.report().pointer, (200., 200.));
    button(&desk, false);
}

#[test]
fn pinned_workspaces_go_with_their_display() {
    let desk = Desk::start(&["1280x800"]);
    settings(&desk, PINS);
    let (mut shell, model) = model(&desk);
    assert_eq!(rows(&mut shell, &model), [(1, vec![1, 2, 3, 4], 1)]);
    let mut app = app(&desk);
    go(&desk, 3, false);
    let _window = opens(&desk, &mut app, "notes");
    go(&desk, 1, false);
    let with_two = [(1, vec![1, 4], 1), (2, vec![2, 3], 3)];
    desk.control(&Command::Connect { output: "1000x600".into() });
    desk.advance(ms(500));
    assert_eq!(rows(&mut shell, &model), with_two);
    assert!(place(&desk, 1)[0] >= 1280., "its window goes along");
    desk.control(&Command::Lose { output: 2 });
    desk.advance(ms(2000));
    assert_eq!(rows(&mut shell, &model), [(1, vec![1, 2, 3, 4], 1)]);
    desk.control(&Command::Return { output: 2 });
    desk.advance(ms(500));
    assert_eq!(rows(&mut shell, &model), with_two);
}

#[test]
fn a_rule_with_a_number_that_is_there_once_goes_by_the_number() {
    let desk = Desk::start(&["1280x800", "1000x600"]);
    let rule = "[[windows.rule]]\napp = \"chat\"\noutput = \"HEADLESS-1\"\nworkspace = 2";
    let mut app = app(&desk);
    settings(&desk, &format!("{PINS}\n{rule}"));
    let _chat = opens(&desk, &mut app, "chat");
    assert!(place(&desk, 1)[0] >= 1280., "the second one has another display since the rule was written");
    settings(&desk, &format!("workspaces.count = 4\n{rule}"));
    let _other = opens(&desk, &mut app, "chat");
    assert!(place(&desk, 2)[0] < 1280.);
}

/// The display of a window that waits shows what it did, but the user is no longer where they were.
#[test]
fn a_game_that_waits_on_another_display_takes_nobody_back_from_an_empty_workspace() {
    for goes in [true, false] {
        let desk = Desk::start(&["1280x800", "1000x600"]);
        settings(&desk, &format!("{PINS}\n[[windows.rule]]\napp = \"steam_app_*\"\nworkspace = 2"));
        let (mut shell, model) = model(&desk);
        let (mut editor, mut game) = (app(&desk), app(&desk));
        let _editor = window_at(&desk, &mut editor, "editor", (100., 100.), (300, 200), BLUE);
        click(&desk, 150., 150.);
        (0..3).for_each(|_| tap(&desk, A));
        let _game = opens(&desk, &mut game, "steam_app_284160");
        assert_eq!(rows(&mut shell, &model), [(1, vec![1, 4], 1), (2, vec![2, 3], 3)]);
        if goes {
            go(&desk, 4, false);
        }
        desk.advance(ms(3000));
        let shown = if goes { [4, 3] } else { [1, 2] };
        assert_eq!(rows(&mut shell, &model), [(1, vec![1, 4], shown[0]), (2, vec![2, 3], shown[1])]);
    }
}
