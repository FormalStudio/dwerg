//! Every row of the table of keys, by what comes of it.

use dwerg_protocol::client::dwerg_desktop_v1::DwergDesktopV1;
use dwerg_settings::{
    Action,
    keys::{Scope, Side},
};

use super::{keys::keys, *};
use crate::windows::{
    GREEN, app,
    client::{App, Window},
    shell, window_at,
};

/// Rows that nothing comes of in this scene, and the package that each of them waits for.
const WAITING: &[(&str, &[&str])] = &[
    (
        "2C",
        &[
            "alt-tab",
            "alt-tab-back",
            "super-tab",
            "super-tab-back",
            "switch-windows-of-app",
            "switch-windows-of-app-back",
            "cycle-windows",
            "cycle-windows-back",
            "cycle-windows-of-app",
            "cycle-windows-of-app-back",
            "switch-regions",
            "switch-regions-back",
            "cycle-regions",
            "cycle-regions-back",
            "move",
            "resize",
            "window-menu",
            "tile-top",
            "tile-bottom",
            "tile-top-left",
            "tile-top-right",
            "tile-bottom-left",
            "tile-bottom-right",
            "displays",
            "rotation-lock",
        ],
    ),
    (
        "nobody: a free window on the only display has nowhere to go",
        &[
            "float",
            "move-left",
            "move-right",
            "move-up",
            "move-down",
            "to-display-left",
            "to-display-right",
            "to-display-up",
            "to-display-down",
        ],
    ),
    ("2K", &["lock"]),
    ("2B, with the apps that inhibit shortcuts", &["restore-shortcuts"]),
    ("3B", &["stop-input-capture"]),
    ("4D", &["zoom", "zoom-in", "zoom-out"]),
];

/// Nine workspaces with a window on each, and two on the fifth, which is seen. A window of it has the focus.
struct Scene {
    desk: Desk,
    shell: App,
    model: DwergDesktopV1,
    app: App,
    window: Window,
}

fn scene() -> Scene {
    let desk = Desk::start(&["640x480"]);
    settings(&desk, "[keyboard]\nlayouts = [\"us\", \"es\"]");
    let mut shell = shell(&desk);
    let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    let mut app = app(&desk);
    let open = |app: &mut App| window_at(&desk, app, "app", (100., 100.), (100, 100), GREEN);
    for number in 1..=9 {
        open(&mut app);
        if number == 5 {
            open(&mut app);
        }
        press(&desk, &keys(&"Super+End".parse().unwrap()));
    }
    press(&desk, &keys(&"Super+5".parse().unwrap()));
    let window = open(&mut app);
    shell.sync();
    Scene { desk, shell, model, app, window }
}

/// What comes of a row in the scene, as one of the events that the shell or the app gets, and what is done before.
fn comes_of(action: Action) -> (String, &'static [&'static str]) {
    let of = |event: &str| (event.to_owned(), &[][..]);
    match action {
        Action::OverviewPrevious => ("Overview {".into(), &["Super+a"]),
        Action::Overview | Action::Apps | Action::OverviewNext => of("Overview {"),
        Action::Surface(name) => of(&format!("Wanted {{ name: \"{name}\"")),
        Action::Tell(name) => of(&format!("Action {{ name: \"{name}\"")),
        Action::Close => of("Close"),
        Action::Unmaximise | Action::Restore => ("Window {".into(), &["Alt+F10"]),
        Action::Minimise | Action::Maximise | Action::ToggleMaximised | Action::Fullscreen => of("Window {"),
        Action::Tile(Side::Left | Side::Right) => of("Configure {"),
        Action::Workspace(5) => ("Workspace {".into(), &["Super+4"]),
        Action::ToWorkspace(5) => ("Window {".into(), &["Super+4"]),
        Action::Workspace(_) | Action::WorkspaceNext | Action::WorkspacePrevious => of("Workspace {"),
        Action::WorkspaceFirst | Action::WorkspaceLast => of("Workspace {"),
        Action::ToWorkspace(_) | Action::ToWorkspaceNext | Action::ToWorkspacePrevious => of("Window {"),
        Action::ToWorkspaceFirst | Action::ToWorkspaceLast => of("Window {"),
        Action::InputNext | Action::InputPrevious => of("ActiveLayout {"),
        Action::ChooseLayout => of("WorkspaceLayout {"),
        other => panic!("what comes of {}?", other.name()),
    }
}

/// What it gave the shell and the app to hear that is not about time, sizes of pictures or keys.
fn heard(scene: &mut Scene) -> Vec<String> {
    let Scene { shell, model, app, window, .. } = scene;
    shell.sync();
    app.sync();
    let told = shell.told(model).into_iter().chain(app.told(&window.toplevel)).map(ToString::to_string).collect();
    shell.forget();
    app.forget();
    told
}

#[test]
fn every_row_of_the_table_does_what_it_is_for_and_the_app_hears_no_key_of_it() {
    let modifiers = |keys: &[u32]| keys.iter().filter(|key| [CTRL, ALT, SHIFT].contains(key)).count();
    let waits = |action: Action| WAITING.iter().any(|(_, names)| names.contains(&action.name()));
    for name in WAITING.iter().flat_map(|(_, names)| *names) {
        assert!(Action::named(name).is_some(), "{name}");
    }
    let (mut now, mut rows) = (scene(), 0);
    for action in Action::all().filter(|action| action.scope() != Scope::Tiled) {
        let (comes, before) = if waits(action) { (String::new(), &[][..]) } else { comes_of(action) };
        for shortcut in action.default_shortcuts() {
            for first in before {
                press(&now.desk, &keys(&first.parse().unwrap()));
            }
            heard(&mut now);
            done(&now.desk);
            let keys = keys(&shortcut);
            press(&now.desk, &keys);
            assert_eq!(done(&now.desk), [action.name()], "{shortcut}");
            now.app.sync();
            let typed = now.app.told(&now.app.keyboard).into_iter().filter(|event| event.starts_with("Key ")).count();
            assert!(typed <= 2 * modifiers(&keys), "{shortcut}: {typed}");
            let heard = heard(&mut now);
            if waits(action) {
                assert_eq!(heard, [""; 0], "{shortcut}: does something now, so it waits for nobody");
            } else {
                assert!(heard.iter().any(|event| event.starts_with(&comes)), "{shortcut}: {heard:?}, no {comes}");
                now = scene();
            }
            rows += 1;
        }
    }
    assert!(rows > 100, "{rows}");
}
