//! What the overview shows, with which places, and who may draw.

use dwerg_test::{Role, golden};
use wayland_client::protocol::wl_surface::WlSurface;

use super::*;
use crate::{
    stage::Scene,
    windows::{app, plain, rgba, window_at},
};

fn reduce_motion(desk: &Desk) {
    desk.control(&Command::Settings { toml: "[motion]\nreduced = true".into() });
}

/// How many callbacks a surface gets while time passes, when it asks for the next one at once.
fn callbacks(desk: &Desk, app: &mut App, surface: &WlSurface, during: u64) -> usize {
    let mut asked = surface.frame(&app.handle, ());
    surface.commit();
    app.sync();
    let mut got = 0;
    for _ in 0..during / 8 {
        desk.advance(ms(8));
        app.sync();
        if app.told(&asked).iter().any(|event| event.contains("Done")) {
            got += 1;
            asked = surface.frame(&app.handle, ());
            surface.commit();
            app.sync();
        }
    }
    got
}

/// One under another that covers it all, and one on another workspace.
#[test]
fn only_windows_in_the_picture_may_draw_also_on_the_way() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let below = app.window((300, 200), RED);
    let above = app.window((1000, 700), GREEN);
    let region = app.compositor.create_region(&app.handle, ());
    region.add(0, 0, 1000, 700);
    above.surface.set_opaque_region(Some(&region));
    app.paint(&above.surface, (1000, 700), GREEN);
    above.surface.commit();
    app.sync();
    rest(&desk);
    let covered = callbacks(&desk, &mut app, &below.surface, 1000);
    assert!(covered <= 2, "{covered} while it is covered");
    view(&desk, 1);
    desk.advance(ms(30));
    let opening = callbacks(&desk, &mut app, &below.surface, 500);
    assert!(opening > 25, "{opening} from the moment it is seen");
    view(&desk, 0);
    rest(&desk);
    let covered = callbacks(&desk, &mut app, &below.surface, 1000);
    assert!(covered <= 2, "{covered} when it is covered again");
}

#[test]
fn a_window_that_a_switch_takes_out_of_the_picture_stops_and_one_that_comes_back_goes_on() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    let window = app.window((300, 200), RED);
    rest(&desk);
    let switch = |code: u32| {
        key(&desk, SUPER, true);
        key(&desk, code, true);
        key(&desk, code, false);
        key(&desk, SUPER, false);
    };
    switch(TWO);
    // It has left the picture long before the switch is over.
    desk.advance(ms(200));
    let away = callbacks(&desk, &mut app, &window.surface, 1000);
    assert!(away <= 2, "{away} while it is away");
    switch(TWO);
    desk.advance(ms(60));
    switch(TWO - 1);
    desk.advance(ms(60));
    let back = callbacks(&desk, &mut app, &window.surface, 500);
    assert!(back > 25, "{back} on its way back");
}

/// Two outputs of different scale.
#[test]
fn each_output_has_its_own_places_and_both_move_as_one() {
    let desk = Desk::start(&["1280x800", "1920x1200*1.5"]);
    let mut app = app(&desk);
    app.window((1200, 700), RED);
    point(&desk, 1900., 300.);
    app.window((1200, 700), GREEN);
    rest(&desk);
    let cost = desk.cost(|| {
        view(&desk, 1);
        rest(&desk);
    });
    // Both have 1280 by 800, and one window of the same size.
    let of = |output: u32| {
        let frames = cost.frames.iter().filter(|frame| frame.output == output);
        frames.map(|frame| (frame.shown_at, frame.places[0].1)).collect::<Vec<_>>()
    };
    let (first, second) = (of(1), of(2));
    assert!(first.len() > 14, "{}", first.len());
    // The search entry is on the first one only, so the places there are others. The share of the way is the same, but
    // for what comes of a window that gets smaller in a workspace that does.
    let share = |path: &[(u64, [f64; 4])], i: usize| {
        let (from, to) = (1200., path.last().unwrap().1[2]);
        (from - path[i].1[2]) / (from - to)
    };
    assert_ne!(first.last().unwrap().1, second.last().unwrap().1);
    for i in 0..first.len() {
        let shares = (share(&first, i), share(&second, i));
        assert!((shares.0 - shares.1).abs() < 0.02, "{i}: {shares:?}");
    }
}

#[test]
fn with_reduced_motion_nothing_travels_and_the_end_is_told() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    app.window((600, 400), RED);
    reduce_motion(&desk);
    rest(&desk);
    let (mut shell, model) = follower(&desk);
    let cost = desk.cost(|| {
        view(&desk, 1);
        rest(&desk);
        view(&desk, 0);
        desk.advance(ms(50));
        view(&desk, 1);
        rest(&desk);
        view(&desk, 0);
        rest(&desk);
    });
    let mut places: Vec<_> =
        cost.frames.iter().flat_map(|frame| frame.places.iter().map(|(_, place)| *place)).collect();
    places.dedup();
    assert_eq!(places.len(), 3, "the desktop, the overview and the desktop: {places:?}");
    let events = told(&mut shell, &model);
    let settled = events.iter().filter(|event| event.contains("Settled")).count();
    assert_eq!((settled, events.len()), (3, 7), "{events:?}");
    // It fades: there are pictures between the two.
    let faded = cost.frames.iter().filter(|frame| frame.changed).count();
    assert!(faded > 20, "{faded}");
}

#[test]
fn with_reduced_motion_a_switch_fades_as_well() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    app.window((600, 400), RED);
    reduce_motion(&desk);
    rest(&desk);
    let cost = desk.cost(|| {
        key(&desk, SUPER, true);
        key(&desk, TWO, true);
        key(&desk, TWO, false);
        key(&desk, SUPER, false);
        rest(&desk);
    });
    let mut places: Vec<_> = cost.frames.iter().map(|frame| frame.places.clone()).collect();
    places.dedup();
    assert_eq!(places.len(), 2, "there, and then not: {places:?}");
    assert!(places[1].is_empty());
    assert_ne!(desk.capture(1).at(640, 400), rgba(RED));
}

/// A dash, a search and a page of the grid as the shell has them.
fn parts(desk: &Desk) -> App {
    let mut shell = shell(desk);
    let panel = shell.part(Role::Panel, "", Some(0), (0, 32));
    shell.fill(&panel, (1280, 32), 0xff00_0000);
    let dash = shell.part(Role::Dash, "", Some(0), (500, 84));
    shell.fill(&dash, (500, 84), 0xff38_383b);
    let search = shell.part(Role::Search, "", Some(0), (320, 40));
    shell.fill(&search, (320, 40), 0xff44_4448);
    let grid = shell.part(Role::GridPage, "0", Some(0), (900, 400));
    shell.fill(&grid, (900, 400), 0xff9a_9996);
    shell
}

#[test]
fn the_dash_the_search_and_the_grid_come_with_the_windows() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    for (size, color) in [((600, 400), RED), ((500, 440), GREEN), ((320, 480), BLUE)] {
        app.window(size, color);
    }
    let mut shell = parts(&desk);
    rest(&desk);
    let cost = desk.cost(|| {
        view(&desk, 1);
        desk.advance(ms(80));
        golden!("desktop", "overview-opens", desk.capture(1));
        rest(&desk);
        golden!("desktop", "overview", desk.capture(1));
        view(&desk, 2);
        desk.advance(ms(80));
        golden!("desktop", "apps-open", desk.capture(1));
        rest(&desk);
        golden!("desktop", "apps", desk.capture(1));
    });
    shell.sync();
    assert_eq!(cost.commits(), 0, "the compositor moves them by itself");
    view(&desk, 0);
    rest(&desk);
    assert_eq!(desk.capture(1).bounds(rgba(0xff38_383b)), None);
}

/// Red with a blue menu at its upper left corner, which sticks out to the left.
#[test]
fn a_menu_of_a_window_goes_with_it() {
    let desk = Desk::start(&["1280x800"]);
    plain(&desk);
    let mut app = app(&desk);
    let window = window_at(&desk, &mut app, "app", (400., 300.), (600, 400), RED);
    let menu = app.bare_popup(Some(&window.xdg), &app.below((100, 80), (100, 40, 100, 10)));
    app.show_popup(&menu, (100, 80), BLUE);
    rest(&desk);
    let within = || {
        let picture = desk.capture(1);
        let (window, menu) = (picture.bounds(rgba(RED)).unwrap(), picture.bounds(rgba(BLUE)).unwrap());
        let scale = window[2] / 600.;
        [(menu[0] - window[0]) / scale, (menu[1] - window[1]) / scale, menu[2] / scale, menu[3] / scale]
    };
    let there = within();
    assert_eq!(there, [100., 50., 100., 80.]);
    view(&desk, 1);
    for _ in 0..30 {
        desk.advance(ms(16));
        let now = within();
        assert!(now.iter().zip(there).all(|(now, there)| (now - there).abs() < 4.), "{now:?}");
    }
}

#[test]
fn a_fullscreen_window_becomes_a_preview_and_fills_the_output_again() {
    let desk = Desk::start(&["640x400"]);
    let mut shell = shell(&desk);
    let panel = shell.part(Role::Panel, "", Some(0), (0, 32));
    shell.fill(&panel, (640, 32), GREEN);
    let mut app = app(&desk);
    let window = app.window((300, 200), RED);
    window.toplevel.set_fullscreen(None);
    app.sync();
    app.ack(&window.xdg);
    app.paint(&window.surface, (640, 400), RED);
    window.surface.commit();
    app.sync();
    rest(&desk);
    let covers = |picture: &dwerg_test::Image| picture.bounds(rgba(RED)) == Some([0., 0., 640., 400.]);
    let full = desk.capture(1);
    assert!(covers(&full) && full.bounds(rgba(GREEN)).is_none());
    // The panel is there and the window beneath it, in every picture from the first one that moves.
    view(&desk, 1);
    let mut widths = Vec::new();
    for _ in 0..40 {
        desk.advance(ms(16));
        widths.push(desk.capture(1).bounds(rgba(RED)).unwrap()[2]);
    }
    assert!(widths.is_sorted_by(|a, b| a >= b) && widths[39] < 560., "{widths:?}");
    assert_eq!(desk.capture(1).bounds(rgba(GREEN)), Some([0., 0., 640., 32.]));
    view(&desk, 0);
    rest(&desk);
    assert!(desk.capture(1) == full);
}

/// How far an icon is below its preview.
const HANGS: f64 = 45.;

/// Each preview, and the icon of 64 pixels that the shell hangs 45 out of it, in the picture of the workspace.
#[test]
fn previews_and_their_icons_stay_in_the_workspace() {
    const PAPER: [u8; 4] = [250, 250, 250, 255];
    let desk = Desk::start(&["1920x1080"]);
    let mut shell = shell(&desk);
    let panel = shell.part(Role::Panel, "", Some(0), (0, 32));
    shell.fill(&panel, (1920, 32), 0xff00_0000);
    super::wallpaper::hang(&desk, "white.png", (1920, 1080), |_, _| PAPER);
    super::wallpaper::becomes(&desk, 1, (960, 540), PAPER);
    let mut app = app(&desk);
    view(&desk, 1);
    let mut windows = Vec::new();
    for count in 1..=20_u32 {
        let size = match count {
            1 => (1900, 1000),
            2 => (1800, 160),
            3 => (240, 1000),
            _ => (200 + count as i32 * 97 % 700, 120 + count as i32 * 61 % 500),
        };
        windows.push(app.window(size, RED));
        rest(&desk);
        let picture = desk.capture(1);
        // The workspace beside it is of the same colour. This one has the middle.
        let white = |x: u32, y: u32| picture.at(x, y) == PAPER;
        let left = (0..960).rev().find(|x| !white(*x, 1080 / 2) && !white(*x, 200) && picture.at(*x, 540)[0] < 90);
        let (left, y) = (left.unwrap() as f64 + 1., 540);
        assert!(left > 100. && y > 0, "{count}: {left}");
        let top = (0..540).find(|y| white(960, *y)).unwrap() as f64;
        let bottom = (540..1080).rev().find(|y| white(960, *y)).unwrap() as f64 + 1.;
        let report = desk.report();
        let places = &report.frames.iter().rfind(|frame| !frame.places.is_empty()).unwrap().places;
        assert_eq!(places.len(), count as usize);
        for (_, [x, y, width, height]) in places {
            let within = *x >= left + 23. && x + width <= 1920. - left - 23. && *y >= top + 23.;
            assert!(
                within && y + height + HANGS <= bottom - 23.,
                "{count}: {x} {y} {width} {height} in {left} {top} {bottom}"
            );
        }
        desk.control(&Command::Reset);
    }
}

/// The shell hangs the icons, and the compositor leaves room for them.
#[test]
fn the_icons_of_the_shell_hang_as_far_out_as_there_is_room_for() {
    let folder = tempfile::tempdir().unwrap();
    let icon = folder.path().join("green.png");
    let pixels = [0, 255, 0, 255].repeat(64 * 64);
    golden::write(&icon, &dwerg_test::Image { width: 64, height: 64, pixels }).unwrap();
    let apps = [("Green", icon.to_str().unwrap())];
    let settings = "appearance.style = \"dark\"\ndock.pinned = []";
    let stage = Scene { apps: &apps, windows: &["Green"; 5], settings, ..Scene::default() }.open();
    stage.overview(1);
    let edges: Vec<_> = stage.previews().iter().map(|[_, y, _, height]| (y + height) as f64).collect();
    // The dash below has one of them too.
    let workspace = stage.desk.capture(1).part((0, 0, 1920, 950));
    let [_, top, _, height] = workspace.bounds([0, 255, 0, 255]).unwrap();
    assert_eq!(edges.len(), 5);
    let (first, last) = edges.iter().fold((f64::MAX, 0_f64), |(a, b), edge| (a.min(*edge), b.max(*edge)));
    assert!((top - (first + HANGS - 64.)).abs() <= 1.5, "{top} {first}");
    assert!((top + height - (last + HANGS)).abs() <= 1.5, "{top} {height} {last}");
}

#[test]
fn the_dismissed_grid_does_not_take_a_click_on_a_preview() {
    let desk = Desk::start(&["1280x800"]);
    let mut app = app(&desk);
    app.window((800, 600), RED);
    let mut shell = parts(&desk);
    view(&desk, 2);
    rest(&desk);
    point(&desk, 640., 320.);
    let click = |shell: &mut App| {
        shell.sync();
        shell.forget();
        button(&desk, true);
        button(&desk, false);
        shell.sync();
        shell.told(&shell.pointer).iter().any(|event| event.starts_with("Button"))
    };
    assert!(click(&mut shell));
    view(&desk, 1);
    desk.advance(ms(150));
    point(&desk, 640., 330.);
    assert!(!click(&mut shell), "the fading grid took the press");
}

#[test]
fn the_next_workspace_moves_along_the_axis_of_the_layout_we_leave() {
    for (layout, direction, vertical) in [
        ("scrolling", "", true),
        ("scrolling", "horizontal", false),
        ("free", "", false),
        ("free", "vertical", true),
        ("dwindle", "", false),
        ("dwindle", "vertical", true),
    ] {
        let desk = Desk::start(&["1280x800"]);
        let mut toml = format!("tiling.layout = '{layout}'\nworkspaces.count = 2\n");
        if !direction.is_empty() {
            toml.push_str(&format!("workspaces.{layout}-direction = '{direction}'\n"));
        }
        // Switching to a different layout must not change direction midway.
        let other = if vertical { "free" } else { "scrolling" };
        if direction.is_empty() && layout != "dwindle" {
            toml.push_str(&format!("[[workspaces.layout]]\nworkspace = 2\nlayout = '{other}'"));
        }
        desk.control(&Command::Settings { toml });
        let mut app = app(&desk);
        app.window((600, 400), RED);
        rest(&desk);
        let at = || desk.capture(1).bounds(rgba(RED)).unwrap();
        let [x, y, w, h] = at();
        key(&desk, SUPER, true);
        key(&desk, TWO, true);
        key(&desk, TWO, false);
        key(&desk, SUPER, false);
        desk.advance(ms(40));
        let [left, top, width, height] = at();
        let dx = x + w - left - width;
        let dy = y + h - top - height;
        assert!(
            if vertical { dy > 10. && dx.abs() < 1. } else { dx > 10. && dy.abs() < 1. },
            "{layout} {direction}: {dx}, {dy}"
        );
    }
}
