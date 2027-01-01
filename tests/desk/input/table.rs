//! Every row of the table of keys, by what comes of it.

use dwerg_protocol::client::dwerg_desktop_v1::DwergDesktopV1;
use dwerg_settings::{
    Action,
    keys::{Cycle, Scope},
    records,
};

use super::{keys::keys, *};
use crate::windows::{
    GREEN, app,
    client::{App, Window},
    shell, window_at,
};

/// Whether nothing comes of a row in the compositor yet. What the shell has to do for one is told to it in any case.
fn waits(action: Action) -> bool {
    let key = format!("keys.{}", action.name());
    let record = records().iter().find(|record| record.key == key).unwrap_or_else(|| panic!("{key} has no record"));
    record.about.more.waits.is_some() && !matches!(action, Action::Surface(_) | Action::Tell(_))
}

/// Rows that neither the shell nor the app hears of here, some because there is one display and no tile. `wm::acts` and
/// `tiling` test what they do, and `portal` what stops a capture.
const UNHEARD: &[&str] = &[
    "game-panel", // No game in front. `game_panel` tests the shortcut over a game.
    "stop-input-capture",
    "move",
    "resize",
    "float",
    "move-left",
    "move-right",
    "move-up",
    "move-down",
    "to-display-left",
    "to-display-right",
    "to-display-up",
    "to-display-down",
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
    // Without a program that could unlock it the session is not locked.
    desk.control(&Command::LockProgram(vec!["true".into()]));
    let mut shell = shell(&desk);
    let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    let mut app = app(&desk);
    let open = |app: &mut App| window_at(&desk, app, "app", (100., 100.), (100, 100), GREEN);
    for number in 1..=9 {
        open(&mut app);
        if number == 5 {
            open(&mut app);
        }
        if number < 9 {
            press(&desk, &keys(&format!("Super+{}", number + 1).parse().unwrap()));
        }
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
        Action::Tell(name @ ("screenshot" | "screenshot-window" | "screenshot-screen" | "record")) => {
            of(&format!("Frozen {{ name: \"{name}\", output: 1, serial: "))
        }
        Action::Tell(name @ ("brightness-up-here" | "brightness-down-here")) => {
            of(&format!("ActionOn {{ name: \"{name}\", output: 1 }}"))
        }
        Action::Tell(name) => of(&format!("Action {{ name: \"{name}\"")),
        Action::Close => of("Close"),
        Action::Unmaximise | Action::Restore => ("Window {".into(), &["Alt+F10"]),
        Action::Minimise | Action::Maximise | Action::ToggleMaximised | Action::Fullscreen => of("Window {"),
        Action::Tile(_) | Action::TileCorner(_) => of("Configure {"),
        Action::WindowMenu => of("WindowMenu {"),
        Action::Workspace(5) => ("Workspace {".into(), &["Super+4"]),
        Action::ToWorkspace(5) => ("Window {".into(), &["Super+4"]),
        Action::Workspace(_) | Action::WorkspaceNext | Action::WorkspacePrevious => of("Workspace {"),
        Action::WorkspaceFirst | Action::WorkspaceLast => of("Workspace {"),
        Action::ToWorkspace(_) | Action::ToWorkspaceNext | Action::ToWorkspacePrevious => of("Window {"),
        Action::ToWorkspaceFirst | Action::ToWorkspaceLast => of("Window {"),
        Action::Switch { which: Cycle::AltTab | Cycle::SuperTab | Cycle::OfApp, .. } => of("Switcher {"),
        Action::Switch { .. } => of("Focus {"),
        Action::InputNext | Action::InputPrevious => of("ActiveLayout {"),
        Action::ChooseLayout => of("WorkspaceLayout {"),
        Action::Lock => of("Locked"),
        Action::Zoom | Action::ZoomIn => of("Zoom {"),
        Action::ZoomOut => ("Zoom {".into(), &["Super+Alt+8"]),
        other => panic!("what comes of {}?", other.name()),
    }
}

/// What it gave the shell and the app to hear that is not about time, sizes of pictures or keys, and whether the session
/// is locked, which neither is told.
fn heard(scene: &mut Scene) -> Vec<String> {
    let Scene { desk, shell, model, app, window } = scene;
    shell.sync();
    app.sync();
    let told = shell.told(model).into_iter().chain(app.told(&window.toplevel)).map(ToString::to_string);
    let told = told.chain(desk.report().locked.0.then(|| "Locked".to_owned())).collect();
    shell.forget();
    app.forget();
    told
}

#[test]
fn every_row_of_the_table_does_what_it_is_for_and_the_app_hears_no_key_of_it() {
    let modifiers = |keys: &[u32]| keys.iter().filter(|key| [CTRL, ALT, SHIFT].contains(key)).count();
    let unheard = |action: Action| UNHEARD.contains(&action.name());
    for name in UNHEARD {
        assert!(Action::named(name).is_some(), "{name}");
    }
    let (mut now, mut rows) = (scene(), 0);
    // `inhibit.rs` has an app to take the shortcuts back from.
    let here = |action: &Action| action.scope() != Scope::Tiled && *action != Action::RestoreShortcuts;
    for action in Action::all().filter(here) {
        let (comes, before) =
            if waits(action) || unheard(action) { (String::new(), &[][..]) } else { comes_of(action) };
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
            if unheard(action) {
                assert_eq!(heard, [""; 0], "{shortcut}");
                now = scene();
            } else if waits(action) {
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
