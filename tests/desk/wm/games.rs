//! What a game is given, as `docs/ARCHITECTURE.md` has it, and a window that acts as Wine's do.

use dwerg_comp::control::Command;
use dwerg_test::Desk;

use super::{answer, app, asked, place, pointer};
use crate::windows::{
    BLUE, GREEN, LEFT, click,
    client::{App, Window},
    window_at,
};

const SCREEN: [f64; 4] = [0., 0., 1280., 800.];
const BESIDE: [f64; 4] = [1280., 0., 1024., 768.];

fn game(desk: &Desk, app: &mut App, size: (i32, i32)) -> Window {
    window_at(desk, app, "steam_app_620", (0., 0.), size, BLUE)
}

/// Whether the last configure of a window has a state.
fn is(app: &App, window: &Window, state: u32) -> bool {
    let told = app.last(&window.toplevel, "Configure {").unwrap();
    let states = told.split_once("states: [").unwrap().1.trim_end_matches("] }");
    let bytes: Vec<u8> = states.split(", ").filter_map(|byte| byte.parse().ok()).collect();
    bytes.chunks(4).any(|bytes| u32::from_ne_bytes(bytes.try_into().unwrap()) == state)
}

const MAXIMIZED: u32 = 1;
const FULLSCREEN: u32 = 2;

#[test]
fn a_game_is_fullscreen_where_it_asks_and_against_its_own_limits() {
    let desk = Desk::start(&["1280x800", "1024x768"]);
    let mut app = app(&desk);
    let window = game(&desk, &mut app, (640, 480));
    window.toplevel.set_min_size(640, 480);
    window.toplevel.set_max_size(640, 480);
    window.surface.commit();
    let beside = app.output(1);
    window.toplevel.set_fullscreen(Some(&beside));
    app.sync();
    assert_eq!((place(&desk, 1), asked(&app, &window)), (BESIDE, (1024, 768)));
    answer(&mut app, &window, BLUE);
    // Another window is used, on the same display and on the other one, and the game again.
    let other = window_at(&desk, &mut app, "other", (1400., 100.), (200, 200), GREEN);
    app.forget();
    click(&desk, 1300., 700.);
    click(&desk, 1450., 150.);
    pointer(&desk, 100., 100.);
    click(&desk, 1300., 700.);
    app.sync();
    assert_eq!(place(&desk, 1), BESIDE);
    assert!(
        app.told(&window.toplevel).iter().all(|told| told.contains("1024, height: 768")),
        "nor does it hear a size"
    );
    assert!(is(&app, &window, FULLSCREEN));
    drop(other);
}

#[test]
fn a_borderless_game_counts_as_fullscreen_as_long_as_it_fills_its_display() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let window = game(&desk, &mut app, (1280, 800));
    let covers = |desk: &Desk| desk.report().fullscreen.contains(&1);
    assert!(covers(&desk) && !is(&app, &window, FULLSCREEN) && !is(&app, &window, MAXIMIZED));
    let resize = |app: &mut App, size: (i32, i32)| {
        app.paint(&window.surface, size, BLUE);
        window.surface.commit();
        app.sync();
    };
    resize(&mut app, (800, 600));
    assert!(!covers(&desk) && place(&desk, 1)[2..] == [800., 600.], "{:?}", place(&desk, 1));
    resize(&mut app, (1280, 800));
    assert!(covers(&desk) && place(&desk, 1) == SCREEN);
    window.toplevel.set_fullscreen(None);
    app.sync();
    assert!(covers(&desk) && is(&app, &window, FULLSCREEN));
    window.toplevel.unset_fullscreen();
    app.sync();
    assert!(!covers(&desk) && !is(&app, &window, FULLSCREEN));

    // No game, and so a window that is as good as maximized.
    let other = window_at(&desk, &mut app, "other", (0., 0.), (1280, 800), GREEN);
    assert!(!desk.report().fullscreen.contains(&2));
    drop(other);
}

#[test]
fn a_window_that_opens_beside_a_game_in_use_opens_behind_it() {
    let desk = Desk::start(&["1280x800"]);
    let (mut playing, mut other) = (app(&desk), app(&desk));
    let window = game(&desk, &mut playing, (1280, 800));
    click(&desk, 600., 400.);
    window_at(&desk, &mut other, "other", (100., 100.), (200, 200), GREEN);
    desk.frame();
    assert_eq!(desk.capture(1).at(150, 150)[..3], [0x35, 0x84, 0xe4]);
    playing.forget();
    desk.control(&Command::Button { code: LEFT, pressed: true });
    desk.control(&Command::Button { code: LEFT, pressed: false });
    playing.sync();
    assert!(playing.last(&playing.pointer, "Button").is_some() && place(&desk, 1) == SCREEN);
    drop(window);
}

#[test]
fn the_shell_hears_which_windows_are_games_and_when_the_user_says_otherwise() {
    let desk = Desk::start(&["1280x800"]);
    let (mut shell, model) = super::rules::model(&desk);
    let mut app = app(&desk);
    let _game = game(&desk, &mut app, (640, 480));
    let _other = window_at(&desk, &mut app, "org.example.Notes", (700., 100.), (200, 200), GREEN);
    let mut is_game = |number: u32| {
        shell.sync();
        let told = shell.told(&model);
        let of = format!("Window {{ window: {number},");
        let last = told.iter().rfind(|told| told.starts_with(&of)).unwrap();
        last.contains("Game")
    };
    assert_eq!([1, 2].map(&mut is_game), [true, false]);
    let toml = "apps.steam_app_620.game = false\napps.\"org.example.Notes\".game = true";
    desk.control(&Command::Settings { toml: toml.into() });
    desk.advance(std::time::Duration::from_millis(200));
    assert_eq!([1, 2].map(&mut is_game), [false, true]);
}
