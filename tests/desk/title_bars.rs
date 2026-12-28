//! The title bar over a window whose app asks for one.

use std::{cell::RefCell, os::unix::fs::PermissionsExt};

use dwerg_comp::{
    ClockKind,
    control::{Command, Report, Touch},
};
use dwerg_test::{Desk, DeskOptions, Image, golden, program};
use wayland_protocols::xdg::decoration::zv1::client::{
    zxdg_decoration_manager_v1::ZxdgDecorationManagerV1,
    zxdg_toplevel_decoration_v1::{Mode, ZxdgToplevelDecorationV1},
};
use wayland_protocols_misc::server_decoration::client::{
    org_kde_kwin_server_decoration::Mode as KdeMode,
    org_kde_kwin_server_decoration_manager::OrgKdeKwinServerDecorationManager,
};

use crate::{
    stage::{ALT, ESCAPE, Scene, TAB},
    windows::{
        BLUE, GREEN, LEFT, RED, app,
        client::{App, Window},
        ms, rgba, window_at, wish,
    },
};

/// The upper left corner of most windows here, their size without a bar, and the height of that.
const AT: (f64, f64) = (100., 80.);
const SIZE: (i32, i32) = (200, 104);
const BAR: i32 = 46;
/// A bar in dark.
const FILL: u32 = 0xff22_2226;

// Without the line inside its edge.
const OURS: [Option<[f64; 4]>; 3] = [None, Some([101., 81., 198., 45.]), Some([101., 126., 198., 103.])];
const THEIRS: [Option<[f64; 4]>; 3] = [Some([100., 80., 200., 46.]), None, Some([100., 126., 200., 104.])];
const NONE: [Option<[f64; 4]>; 3] = [None, None, Some([100., 80., 200., 150.])];

/// A window that asks for a title bar before it is there.
pub fn barred(
    desk: &Desk,
    app: &mut App,
    name: &str,
    at: (f64, f64),
    size: (i32, i32),
    color: u32,
) -> (Window, ZxdgToplevelDecorationV1) {
    wish(desk, name, at);
    let surface = app.surface();
    let xdg = app.wm.get_xdg_surface(&surface, &app.handle, ());
    let toplevel = xdg.get_toplevel(&app.handle, ());
    toplevel.set_app_id(name.into());
    toplevel.set_title(name.into());
    let decoration = app.bind::<ZxdgDecorationManagerV1>().get_toplevel_decoration(&toplevel, &app.handle, ());
    decoration.set_mode(Mode::ServerSide);
    surface.commit();
    app.sync();
    app.ack(&xdg);
    app.paint(&surface, size, color);
    surface.commit();
    app.sync();
    (Window { surface, xdg, toplevel }, decoration)
}

/// A desk with a window as large as itself, on which no shadow looks like a bar. The next one is the second.
fn ground(app: &mut App, desk: &Desk, more: &str) {
    settings(desk, more);
    window_at(desk, app, "ground", (-50., -50.), (740, 580), GREEN);
}

fn settings(desk: &Desk, more: &str) {
    desk.control(&Command::Settings {
        toml: format!("appearance.style = \"dark\"\nwindows.round-corners = false\n{more}"),
    });
}

fn place(desk: &Desk, number: u32) -> [f64; 4] {
    desk.report().places.iter().find(|(id, _)| *id == number).unwrap().1
}

fn point(desk: &Desk, x: f64, y: f64) {
    desk.control(&Command::Pointer { x, y });
}

fn button(desk: &Desk, pressed: bool) {
    desk.control(&Command::Button { code: LEFT, pressed });
}

fn click(desk: &Desk, x: f64, y: f64) {
    point(desk, x, y);
    button(desk, true);
    button(desk, false);
}

/// What the app was asked for last.
fn asked<'a>(app: &'a App, window: &Window) -> &'a str {
    app.last(&window.toplevel, "Configure").unwrap()
}

/// Where the bar of the app, that of the desktop and the rest of the window are.
fn seen(picture: &Image) -> [Option<[f64; 4]>; 3] {
    [RED, FILL, BLUE].map(|color| picture.bounds(rgba(color)))
}

#[test]
fn a_window_that_asks_for_a_title_bar_has_one_over_what_it_draws() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    ground(&mut app, &desk, "");
    let (_window, decoration) = barred(&desk, &mut app, "app", AT, SIZE, BLUE);
    assert_eq!(app.told(&decoration), ["Configure { mode: Value(ServerSide) }"]);
    assert_eq!(place(&desk, 2), [100., 80., 200., 150.]);
    desk.advance(ms(1000));
    assert_eq!(seen(&desk.capture(1)), OURS);

    // By KDE's protocol, for a window that is there already.
    let window = window_at(&desk, &mut app, "kde", (350., 80.), (200, 150), RED);
    let manager: OrgKdeKwinServerDecorationManager = app.bind();
    let decoration = manager.create(&window.surface, &app.handle, ());
    app.sync();
    assert_eq!(app.told(&manager), ["DefaultMode { mode: Value(Client) }"]);
    decoration.request_mode(KdeMode::Server);
    app.sync();
    app.ack(&window.xdg);
    app.paint(&window.surface, SIZE, RED);
    window.surface.commit();
    app.sync();
    desk.frame();
    let picture = desk.capture(1);
    assert_eq!(picture.bounds(rgba(RED)), Some([351., 126., 198., 103.]));
    assert_eq!(picture.at(360, 85), rgba(FILL));
}

const OWN: &str = r#"apps."org.example.Notes".own-title-bar = true"#;

#[test]
fn the_app_can_keep_its_own_bar_and_go_back_to_what_it_requested() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    ground(&mut app, &desk, OWN);
    let (window, decoration) = barred(&desk, &mut app, "org.example.Notes", AT, (200, 150), BLUE);
    let mode = |app: &App| app.last(&decoration, "Configure").unwrap().to_owned();
    assert_eq!(mode(&app), "Configure { mode: Value(ClientSide) }");
    let draw =
        |app: &mut App, own: bool| {
            app.ack(&window.xdg);
            app.paint_with(&window.surface, (200, if own { 150 } else { 104 }), |_, y| {
                if own && y < BAR { RED } else { BLUE }
            });
            window.surface.commit();
            app.sync();
            desk.advance(ms(500));
            assert_eq!(place(&desk, 2), [100., 80., 200., 150.]);
            assert_eq!(seen(&desk.capture(1)), if own { THEIRS } else { OURS });
        };
    desk.advance(ms(500));
    assert_eq!(seen(&desk.capture(1)), NONE);
    settings(&desk, "");
    app.sync();
    assert_eq!(mode(&app), "Configure { mode: Value(ServerSide) }");
    draw(&mut app, false);
    settings(&desk, OWN);
    app.sync();
    assert_eq!(mode(&app), "Configure { mode: Value(ClientSide) }");
    draw(&mut app, true);
    window.toplevel.set_app_id("org.example.Other".into());
    app.sync();
    assert_eq!(mode(&app), "Configure { mode: Value(ServerSide) }");
    draw(&mut app, false);
    window.toplevel.set_app_id("org.example.Notes".into());
    app.sync();
    draw(&mut app, true);

    // Once the app takes back its request, removing the override cannot bring back a second bar.
    decoration.unset_mode();
    app.sync();
    app.forget();
    settings(&desk, "");
    app.sync();
    assert!(app.told(&decoration).is_empty());
    assert_eq!(seen(&desk.capture(1)), THEIRS);
}

#[test]
fn a_request_made_before_the_id_uses_the_right_bar_on_the_first_frame() {
    for kde in [false, true] {
        let desk = Desk::start(&["640x480"]);
        let mut app = app(&desk);
        ground(&mut app, &desk, OWN);
        let name = "org.example.Notes";
        wish(&desk, name, AT);
        let surface = app.surface();
        let early = kde.then(|| {
            let manager = app.bind::<OrgKdeKwinServerDecorationManager>();
            let decoration = manager.create(&surface, &app.handle, ());
            decoration.request_mode(KdeMode::Server);
            decoration
        });
        let xdg = app.wm.get_xdg_surface(&surface, &app.handle, ());
        let toplevel = xdg.get_toplevel(&app.handle, ());
        let later = (!kde).then(|| {
            let decoration = app.bind::<ZxdgDecorationManagerV1>().get_toplevel_decoration(&toplevel, &app.handle, ());
            decoration.set_mode(Mode::ServerSide);
            decoration
        });
        toplevel.set_app_id(name.into());
        surface.commit();
        app.sync();
        if let Some(decoration) = &early {
            assert_eq!(app.last(decoration, "Mode"), Some("Mode { mode: Value(Client) }"));
        }
        if let Some(decoration) = later {
            assert_eq!(app.told(&decoration), ["Configure { mode: Value(ClientSide) }"]);
        }
        app.ack(&xdg);
        app.paint_with(&surface, (200, 150), |_, y| if y < BAR { RED } else { BLUE });
        surface.commit();
        app.sync();
        desk.advance(ms(500));
        assert_eq!(seen(&desk.capture(1)), THEIRS);
        if let Some(decoration) = early {
            let count = app.told(&decoration).len();
            decoration.request_mode(KdeMode::Server);
            app.sync();
            assert_eq!(app.told(&decoration).len(), count, "a rejected preference must not loop");
            settings(&desk, "");
            app.sync();
            assert_eq!(app.last(&decoration, "Mode"), Some("Mode { mode: Value(Server) }"));
            settings(&desk, OWN);
            app.sync();
            assert_eq!(app.last(&decoration, "Mode"), Some("Mode { mode: Value(Client) }"));
            decoration.release();
            app.sync();
            settings(&desk, "");
            app.sync();
            assert_eq!(app.last(&decoration, "Mode"), Some("Mode { mode: Value(Client) }"));
        }
    }
}

#[test]
fn the_points_of_a_window_under_a_bar_are_its_own() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    ground(&mut app, &desk, "");
    let (window, _) = barred(&desk, &mut app, "app", AT, SIZE, BLUE);
    point(&desk, 150., 136.);
    app.sync();
    let enter = app.last(&app.pointer, "Enter").unwrap();
    assert!(enter.contains("surface_x: 50.0, surface_y: 10.0"), "{enter}");
    let popup = app.bare_popup(Some(&window.xdg), &app.below((60, 40), (10, 20, 50, 10)));
    app.show_popup(&popup, (60, 40), RED);
    assert_eq!(app.last(&popup.popup, "Configure"), Some("Configure { x: 10, y: 30, width: 60, height: 40 }"));
    desk.advance(ms(500));
    assert_eq!(desk.capture(1).bounds(rgba(RED)), Some([110., 156., 60., 40.]));
}

/// The app draws a bar itself, takes Dwerg's, goes back, and does without. Like some real ones it draws for that as soon
/// as it has asked, which would be two bars or none.
#[test]
fn a_window_that_changes_its_bar_has_one_in_every_frame() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    ground(&mut app, &desk, "");
    let window = window_at(&desk, &mut app, "app", AT, (200, 150), BLUE);
    let decoration = app.bind::<ZxdgDecorationManagerV1>().get_toplevel_decoration(&window.toplevel, &app.handle, ());
    let paint = |app: &App, bar: bool, height: i32| {
        app.paint_with(&window.surface, (200, height), |_, y| if bar && y < BAR { RED } else { BLUE });
        window.surface.commit();
    };
    let frames = |app: &mut App, what: &str, is: [Option<[f64; 4]>; 3], count: u32| {
        for frame in 0..count {
            app.sync();
            desk.frame();
            assert_eq!(seen(&desk.capture(1)), is, "{what}, frame {frame}");
            assert_eq!(place(&desk, 2), [100., 80., 200., 150.], "{what}, frame {frame}");
        }
    };
    paint(&app, true, 150);
    app.sync();
    desk.advance(ms(1000));
    frames(&mut app, "its own", THEIRS, 3);

    decoration.set_mode(Mode::ServerSide);
    paint(&app, false, 150);
    frames(&mut app, "it has asked", THEIRS, 3);
    assert!(asked(&app, &window).contains("width: 200, height: 104"), "{}", asked(&app, &window));
    app.ack(&window.xdg);
    paint(&app, false, 104);
    frames(&mut app, "it has answered", OURS, 12);

    decoration.set_mode(Mode::ClientSide);
    paint(&app, true, 104);
    frames(&mut app, "it asked for its own", OURS, 3);
    assert!(asked(&app, &window).contains("width: 200, height: 150"), "{}", asked(&app, &window));
    app.ack(&window.xdg);
    paint(&app, true, 150);
    frames(&mut app, "its own again", THEIRS, 12);

    // It takes its time, which does not hold its pictures for ever.
    decoration.set_mode(Mode::ServerSide);
    paint(&app, false, 150);
    frames(&mut app, "it is waited for", THEIRS, 5);
    app.sync();
    desk.advance(ms(30));
    desk.frame();
    assert_eq!(seen(&desk.capture(1)), NONE);
    app.ack(&window.xdg);
    paint(&app, false, 104);
    frames(&mut app, "it is there", OURS, 12);

    decoration.set_mode(Mode::ClientSide);
    app.sync();
    app.ack(&window.xdg);
    paint(&app, false, 150);
    frames(&mut app, "without any", NONE, 12);
}

#[test]
fn the_buttons_do_what_they_are_for_when_they_are_let_go_there() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    ground(&mut app, &desk, "windows.buttons = \"all\"");
    let (window, _) = barred(&desk, &mut app, "app", AT, SIZE, BLUE);
    let (minimise, maximise, close, middle) = (203., 240., 277., 103.);
    desk.advance(ms(1000));
    let rest = desk.capture(1).at(269, 103);
    point(&desk, close, middle);
    desk.advance(ms(300));
    assert_ne!(desk.capture(1).at(269, 103), rest, "it shows that the pointer is there");
    button(&desk, true);
    point(&desk, 150., 200.);
    button(&desk, false);
    app.sync();
    assert_eq!(app.last(&window.toplevel, "Close"), None);
    assert_eq!(place(&desk, 2), [100., 80., 200., 150.]);

    click(&desk, close, middle);
    app.sync();
    assert_eq!(app.last(&window.toplevel, "Close"), Some("Close"));

    click(&desk, maximise, middle);
    app.sync();
    assert!(asked(&app, &window).contains("width: 640, height: 434"), "{}", asked(&app, &window));
    app.ack(&window.xdg);
    app.paint(&window.surface, (640, 434), BLUE);
    window.surface.commit();
    app.sync();
    desk.advance(ms(1000));
    assert_eq!(seen(&desk.capture(1)), [None, Some([0., 0., 640., 46.]), Some([0., 46., 640., 434.])]);
    // Twice on the bar and it is as before.
    for _ in 0..2 {
        click(&desk, 300., 20.);
    }
    app.sync();
    assert!(asked(&app, &window).contains("width: 200, height: 104"), "{}", asked(&app, &window));
    app.ack(&window.xdg);
    app.paint(&window.surface, SIZE, BLUE);
    window.surface.commit();
    app.sync();
    desk.advance(ms(1000));

    click(&desk, minimise, middle);
    desk.advance(ms(1000));
    assert_eq!(seen(&desk.capture(1)), [None; 3]);
}

/// By how much of the ink is over the bar, as in libadwaita's `_buttons.scss`.
#[test]
fn a_button_is_darker_while_it_is_held_and_the_hand_is_on_it() {
    const CLOSE: (f64, f64) = (AT.0 + 177., AT.1 + 23.);
    for (style, fill, ink, [rest, over, held]) in [
        ("dark", [0x22, 0x22, 0x26], [255, 255, 255], [0.1, 0.15, 0.3]),
        ("light", [0xfa, 0xfa, 0xfb], [0, 0, 6], [0.08, 0.12, 0.24]),
    ] {
        let desk = Desk::start(&["640x480"]);
        let toml = format!("appearance.style = {style:?}\nwindows.round-corners = false\nwindows.buttons = \"all\"");
        desk.control(&Command::Settings { toml });
        let mut app = app(&desk);
        let (window, _) = barred(&desk, &mut app, "app", AT, SIZE, BLUE);
        // Beside the icon, in the circle of a button that is so far to the left of the last one.
        let looks = |left: u32, share: f64, when: &str| {
            desk.advance(ms(300));
            let is = desk.capture(1).at(CLOSE.0 as u32 - 9 - left, CLOSE.1 as u32);
            for ((is, fill), ink) in is.into_iter().zip(fill).zip(ink) {
                let to = f64::from(fill) + (f64::from(ink) - f64::from(fill)) * share;
                assert!((f64::from(is) - to).abs() <= 1., "{style}, {when}: {is} for {to}");
            }
        };
        point(&desk, 20., 20.);
        looks(0, rest, "at rest");
        point(&desk, CLOSE.0, CLOSE.1);
        looks(0, over, "under the pointer");
        button(&desk, true);
        looks(0, held, "held");
        // The next one.
        point(&desk, CLOSE.0 - 37., CLOSE.1);
        looks(0, rest, "held from beside it");
        looks(37, rest, "with another one held");
        point(&desk, CLOSE.0, CLOSE.1);
        looks(0, held, "held again");
        point(&desk, CLOSE.0 - 37., CLOSE.1);
        button(&desk, false);
        looks(0, rest, "let go");
        looks(37, over, "under the pointer that let go of another one");

        desk.control(&Command::Touch(Touch::Down { finger: 1, x: CLOSE.0, y: CLOSE.1 }));
        looks(0, held, "under a finger");
        desk.control(&Command::Touch(Touch::Move { finger: 1, x: 20., y: 20. }));
        looks(0, rest, "under a finger that went on");
        desk.control(&Command::Touch(Touch::Up { finger: 1 }));
        looks(0, rest, "without the finger");
        app.sync();
        assert_eq!(app.last(&window.toplevel, "Close"), None);
    }
}

#[test]
fn a_window_of_one_size_is_not_maximised_by_its_bar() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    ground(&mut app, &desk, "windows.buttons = \"all\"");
    let (window, _) = barred(&desk, &mut app, "app", AT, SIZE, BLUE);
    window.toplevel.set_min_size(SIZE.0, SIZE.1);
    window.toplevel.set_max_size(SIZE.0, SIZE.1);
    window.surface.commit();
    app.sync();
    desk.advance(ms(1000));
    for _ in 0..2 {
        click(&desk, 130., 103.);
    }
    app.sync();
    assert_eq!(place(&desk, 2), [100., 80., 200., 150.]);
    // The one for it is not there, so that to minimise is in its place.
    click(&desk, 240., 103.);
    desk.advance(ms(1000));
    assert_eq!(seen(&desk.capture(1)), [None; 3]);
}

#[test]
fn a_window_is_moved_resized_and_closed_by_its_bar_after_the_shell_was_killed() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("shell");
    let (first, fixture) = (dir.path().join("started"), program("examples/fixture"));
    // It starts once, and the next one never gets there.
    let text = format!(
        "#!/bin/sh\n[ -e '{0}' ] && exec sleep 1000\ntouch '{0}'\nexec '{1}'\n",
        first.display(),
        fixture.display()
    );
    std::fs::write(&script, text).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let desk = Desk::with(DeskOptions {
        outputs: vec!["640x480".into()],
        clock: ClockKind::Virtual,
        shell: vec![script.into()],
    });
    settings(&desk, "");
    let mut app = app(&desk);
    let (window, _) = barred(&desk, &mut app, "app", AT, SIZE, BLUE);
    let old = desk
        .until("the shell has drawn", |report| {
            report.shell.is_some() && report.surfaces.iter().any(|surface| surface.picture == Some((640, 32)))
        })
        .shell
        .unwrap();
    assert!(std::process::Command::new("kill").args(["-9", &old.to_string()]).status().unwrap().success());
    desk.until("the shell is gone", |report| report.shell != Some(old));
    desk.advance(ms(1000));

    let drag = |from: (f64, f64)| {
        point(&desk, from.0, from.1);
        button(&desk, true);
        point(&desk, from.0 + 40., from.1 + 30.);
        button(&desk, false);
        desk.advance(ms(1000));
    };
    drag((150., 90.));
    assert_eq!(place(&desk, 1), [140., 110., 200., 150.]);
    drag((345., 265.));
    app.sync();
    assert!(asked(&app, &window).contains("width: 240, height: 134"), "{}", asked(&app, &window));
    app.ack(&window.xdg);
    app.paint(&window.surface, (240, 134), BLUE);
    window.surface.commit();
    app.sync();
    assert_eq!(place(&desk, 1), [140., 110., 240., 180.]);
    click(&desk, 140. + 240. - 23., 133.);
    app.sync();
    assert_eq!(app.last(&window.toplevel, "Close"), Some("Close"));
}

/// Whether anything is drawn in a part of the picture that has one colour otherwise.
fn written(picture: &Image, (left, top, width, height): (u32, u32, u32, u32)) -> bool {
    let ground = picture.at(left, top);
    (0..width * height).any(|i| picture.at(left + i % width, top + i / width) != ground)
}

/// The middle of its title is on the border.
#[test]
fn a_title_bar_over_a_border_is_the_same_on_two_gpus_as_on_one() {
    let [one, two] = ["640x480", "640x480+gpu=1"].map(|second| {
        let desk = Desk::start(&["640x480", second]);
        settings(&desk, "");
        let mut app = app(&desk);
        let (window, _decoration) = barred(&desk, &mut app, "A window on two", (540., 80.), SIZE, BLUE);
        desk.control(&Command::Pointer { x: 50., y: 400. });
        let titles = |before: Option<&Image>| {
            desk.until("its title is there", |_| {
                desk.advance(ms(16));
                let now = desk.capture(1);
                written(&now, (600, 92, 38, 22)) && before.is_none_or(|before| *before != now)
            });
            desk.advance(ms(500));
            [1, 2].map(|output| desk.capture(output))
        };
        let first = titles(None);
        window.toplevel.set_title("Another one, a longer one".into());
        app.sync();
        let second = titles(Some(&first[0]));
        // Its display goes, and the GPU of that with all that was on it.
        desk.advance(ms(20_000));
        desk.control(&Command::Lose { output: 2 });
        if desk.report().pictures.len() > 1 {
            desk.control(&Command::CloseGpu(1));
        }
        desk.advance(ms(3000));
        (first, second, desk.capture(1))
    });
    for (at, picture) in one.0.iter().chain(&one.1).enumerate() {
        assert!(written(picture, if at % 2 == 0 { (600, 92, 38, 22) } else { (2, 92, 38, 22) }), "{at}");
    }
    assert!(one.0 == two.0, "the first title");
    assert!(one.1 == two.1, "the second title");
    assert!(one.2 == two.2, "on the display that is left");
}

/// The same two windows as `window-frame-*` in `docs/research/gnome/geometry.json`, the second one in use.
#[test]
fn a_title_bar_looks_like_one_of_gnome() {
    for (style, ground, content) in [("dark", 0xff3d_3846_u32, 0xff1d_1d20), ("light", 0xffde_ddda, 0xffff_ffff)] {
        for scale in [1, 2] {
            let desk = Desk::start(&[&format!("{}x{}*{scale}", 1020 * scale, 180 * scale)]);
            let toml = format!("appearance.style = \"{style}\"\nwindows.buttons = \"all\"");
            desk.control(&Command::Settings { toml });
            let mut app = app(&desk);
            window_at(&desk, &mut app, "ground", (-50., -50.), (1120, 280), ground);
            let _other = barred(&desk, &mut app, "Unfocused", (30., 30.), (460, 70), content);
            let _used = barred(&desk, &mut app, "Focused", (530., 30.), (460, 70), content);
            desk.until("their titles are there", |_| {
                desk.advance(ms(16));
                let picture = desk.capture(1);
                [210, 710].iter().all(|x| written(&picture, (x * scale, 44 * scale, 100 * scale, 18 * scale)))
            });
            desk.advance(ms(1000));
            golden!("frames", &format!("bar-{style}-{scale}"), &desk.capture(1));
        }
    }
}

/// By the real shell, whose pieces of a window in the switcher are other nodes than those of the window.
#[test]
fn a_window_has_its_bar_where_its_picture_is_shown() {
    let settings = "appearance.style = \"dark\"";
    let stage = Scene { outputs: &["1280x720"], settings, windows: &["Notes"], ..Scene::default() }.open();
    stage.desk.control(&Command::Settings { toml: format!("{settings}\nswitcher.alt-tab = \"windows\"") });
    let mut app = app(&stage.desk);
    let _barred = barred(&stage.desk, &mut app, "A title", (440., 200.), (400, 254), BLUE);
    stage.desk.until("its title is there", |_| {
        stage.desk.advance(ms(16));
        written(&stage.desk.capture(1), (600, 214, 80, 18))
    });
    // On a slow machine many seconds of the desk pass until the shell rests, and the window of an app that does not answer
    // so long goes dark.
    let app = RefCell::new(app);
    let rest = |so: fn(&Report) -> bool| {
        stage.rest(|report| {
            app.borrow_mut().sync();
            so(report)
        });
    };
    let settle = || {
        (0..12).for_each(|_| {
            stage.desk.advance(ms(100));
            app.borrow_mut().sync();
        });
        rest(|_| true);
    };
    stage.desk.advance(ms(500));
    stage.desk.control(&Command::Key { code: ALT, pressed: true });
    stage.press(TAB);
    rest(|report| report.surfaces.iter().any(|surface| surface.name == "switcher" && surface.open));
    settle();
    golden!("frames", "bar-switcher", stage.desk.capture(1).part((440, 200, 400, 300)));
    stage.press(ESCAPE);
    stage.desk.control(&Command::Key { code: ALT, pressed: false });
    settle();
    stage.desk.control(&Command::Overview { view: 1 });
    rest(|_| true);
    let picture = stage.desk.capture(1);
    let [left, top, width, _] = stage.previews()[1].map(|side| side as u32);
    // That is the part of the app, and the bar is above it.
    assert_eq!(picture.at(left + 40, top - 20), rgba(FILL));
    assert_eq!(picture.at(left + width / 2, top + 100), rgba(BLUE));
}

#[test]
fn a_title_that_changes_is_drawn_again_and_one_too_long_ends_before_the_buttons() {
    let desk = Desk::start(&["640x480"]);
    settings(&desk, "");
    let mut app = app(&desk);
    let (window, _) = barred(&desk, &mut app, "app", AT, SIZE, BLUE);
    let title = (110, 94, 150, 18);
    desk.until("its title is there", |_| {
        desk.advance(ms(16));
        written(&desk.capture(1), title)
    });
    let short = desk.capture(1).part(title);
    window.toplevel.set_title("A title that is far too long for such a small window".into());
    app.sync();
    desk.until("the new title is there", |_| {
        desk.advance(ms(16));
        let now = desk.capture(1).part(title);
        now != short && written(&now, (0, 0, 20, 18))
    });
    // From 18 to 46 before the edge.
    let picture = desk.capture(1);
    assert!(!written(&picture, (101, 94, 16, 18)) && !written(&picture, (255, 94, 9, 18)));
}

#[test]
fn matching_a_bar_follows_commits_and_live_app_settings() {
    let desk = Desk::start(&["640x480"]);
    let mut app = app(&desk);
    ground(&mut app, &desk, "apps.notes.match-title-bar = true");
    let (window, _decoration) = barred(&desk, &mut app, "notes", AT, SIZE, BLUE);
    let _other = barred(&desk, &mut app, "other", (350., 80.), SIZE, GREEN);
    desk.advance(ms(1000));
    desk.frame();
    assert_eq!(desk.capture(1).at(130, 90), rgba(BLUE));
    assert_eq!(desk.capture(1).at(380, 90), rgba(FILL));
    app.paint(&window.surface, SIZE, RED);
    window.surface.commit();
    app.sync();
    desk.frame();
    desk.advance(ms(500));
    desk.frame();
    assert_eq!(desk.capture(1).at(130, 90), rgba(RED));
    settings(&desk, "");
    desk.frame();
    assert_eq!(desk.capture(1).at(130, 90), rgba(FILL));
}
