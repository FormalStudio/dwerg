//! The overview held against the rectangles GNOME Shell 51.2 reported (`docs/research/gnome/geometry.json`).

#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

mod common;

use common::{desktop, o, output, row, rules, w, window};
use dwerg_layout::{
    Command, Count, Desktop, Displays, NewWindow, Placement, Point, Rect, Rules, Size, View, WorkspaceId,
};
use serde_json::Value;

fn scene(name: &str) -> Vec<(String, Rect, Value)> {
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/research/gnome/geometry.json");
    let all: Value = serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
    let node = |node: &Value| {
        let part = |key: &str| node[key].as_f64().unwrap();
        (node["id"].as_str().unwrap().to_owned(), Rect::new(part("x"), part("y"), part("w"), part("h")), node.clone())
    };
    all[name].as_array().unwrap().iter().map(node).collect()
}

fn all_of(scene: &[(String, Rect, Value)], id: &str) -> Vec<Rect> {
    scene.iter().filter(|(other, ..)| other == id).map(|(_, rect, _)| *rect).collect()
}

fn near(ours: Rect, theirs: Rect, what: &str) {
    let off = [ours.x - theirs.x, ours.y - theirs.y, ours.width - theirs.width, ours.height - theirs.height];
    assert!(off.iter().all(|off| off.abs() <= 2.), "{what}: {ours:?}, GNOME has {theirs:?}");
}

/// The desktop of a scene, with the windows where they were.
fn open(name: &str, rules: Rules) -> Desktop {
    let mut desktop = desktop(1, rules);
    let ids = row(&desktop, 1);
    for (id, rect, node) in scene(&format!("{name}-desktop")) {
        let raw = id.strip_prefix("#window-").unwrap().parse().unwrap();
        let place = Some(Point::new(rect.x, rect.y));
        desktop.apply(Command::AddWindow(NewWindow { place, size: rect.size(), ..window(raw) }));
        let workspace = node["workspace"].as_u64().unwrap() as usize;
        if workspace > 0 {
            desktop.apply(Command::MoveToWorkspace { window: w(raw), workspace: ids[workspace] });
        }
    }
    desktop
}

fn workspace_of(placement: &Placement, id: WorkspaceId) -> Rect {
    placement.workspaces.iter().find(|(other, _)| *other == id).unwrap().1
}

fn compare(name: &str, desktop: &Desktop, count: usize) {
    let theirs = scene(name);
    let placement = desktop.placement(o(1), View::Windows);
    let mut compared = 0;
    for (id, rect, _) in &theirs {
        let Some(raw) = id.strip_prefix("#window-") else { continue };
        let window = w(raw.parse().unwrap());
        let ours = placement.windows.iter().find(|(id, _)| *id == window).unwrap().1;
        near(ours, *rect, &format!("{name} {id}"));
        compared += 1;
    }
    assert_eq!(compared, count);
    let screen = desktop.output(o(1)).unwrap().rect;
    let seen = |r: &Rect| r.x < screen.width && r.x + r.width > 0. && r.y < screen.height && r.y + r.height > 0.;
    let ours = placement.windows.iter().filter(|(_, rect)| seen(rect)).count();
    assert_eq!(ours, count, "{name}: a preview that GNOME does not have");

    // GNOME reports the active workspace after those beside it.
    let mut backgrounds = all_of(&theirs, ".workspace-background");
    backgrounds.sort_by(|a, b| a.x.total_cmp(&b.x));
    let ids = row(desktop, 1);
    let active = ids.iter().position(|id| Some(*id) == desktop.active_workspace(o(1))).unwrap();
    let first = active.saturating_sub(1);
    for (background, id) in backgrounds.iter().zip(&ids[first..]) {
        near(workspace_of(&placement, *id), *background, &format!("{name} workspace"));
    }
    assert!(backgrounds.len() >= 2);
    near(placement.search, all_of(&theirs, ".search-entry")[0], "search");
    let dash = all_of(&theirs, ".dash-background");
    dash.iter().for_each(|dash| near(placement.dash.centered(dash.size()), *dash, "dash"));
}

#[test]
fn every_preview_is_where_gnome_has_it() {
    for count in [1, 3, 8, 20] {
        let name = format!("overview-{count}");
        compare(&name, &open(&name, Rules::default()), count);
        // The same logical size at scale 2 is the same layout.
        compare(&format!("{name}-scale-2"), &open(&name, Rules::default()), count);
    }
}

#[test]
fn nine_workspaces_and_their_strip_are_where_gnome_has_them() {
    let name = "overview-workspaces";
    let mut desktop = open(name, rules(Count::Fixed(9), Displays::Primary));
    let ids = row(&desktop, 1);
    desktop.apply(Command::ActivateWorkspace(ids[4]));
    compare(name, &desktop, 3);

    let theirs = scene(name);
    let strip = desktop.placement(o(1), View::Windows).strip.unwrap();
    near(strip.rect, all_of(&theirs, ".workspace-thumbnails")[0], "strip");
    near(strip.frame, all_of(&theirs, ".workspace-thumbnail-indicator")[0], "frame");
    let thumbnails = all_of(&theirs, ".workspace-thumbnail");
    assert_eq!((thumbnails.len(), strip.thumbnails.len()), (9, 9));
    for ((id, ours), (theirs, expected)) in strip.thumbnails.iter().zip(thumbnails.iter().zip(&ids)) {
        assert_eq!(id, expected);
        near(*ours, *theirs, "thumbnail");
    }
}

#[test]
fn the_app_grid_has_the_desktop_in_small_over_it() {
    let desktop = open("overview-3", Rules::default());
    let theirs = scene("app-grid");
    let placement = desktop.placement(o(1), View::Apps);
    let mut backgrounds = all_of(&theirs, ".workspace-background");
    backgrounds.sort_by(|a, b| a.x.total_cmp(&b.x));
    for ((_, ours), theirs) in placement.workspaces.iter().zip(backgrounds) {
        near(*ours, theirs, "workspace");
    }
    near(placement.grid, all_of(&theirs, ".apps-scroll-view")[0], "grid");
    // Windows are as on the desktop there, and not as in the picker.
    let area = desktop.work_area(o(1)).unwrap();
    let on_desktop = desktop.window(w(1)).unwrap().rect;
    let small = placement.windows.iter().find(|(id, _)| *id == w(1)).unwrap().1;
    near(small, on_desktop.mapped(area, placement.workspaces[0].1), "window");
}

#[test]
fn using_a_window_does_not_move_the_previews() {
    let mut desktop = open("overview-20", Rules::default());
    let sorted = |desktop: &Desktop| {
        let mut windows = desktop.placement(o(1), View::Windows).windows;
        windows.sort_by_key(|(id, _)| *id);
        windows
    };
    let before = sorted(&desktop);
    desktop.apply(Command::ActivateWindow(w(3)));
    assert_eq!(sorted(&desktop), before);
    let last = |view| desktop.placement(o(1), view).windows.last().unwrap().0;
    assert_eq!((last(View::Desktop), last(View::Windows)), (w(3), w(3)));
}

#[test]
fn previews_are_apart_and_inside_on_any_output() {
    for (width, height) in [(1920., 1080.), (1512., 982.), (3440., 1440.), (1080., 1920.), (640., 480.), (3840., 1080.)]
    {
        for outputs in [1, 2] {
            let mut desktop = desktop(outputs, rules(Count::Dynamic, Displays::Separate));
            let on = o(outputs);
            let rect = Rect { width, height, ..output(outputs).rect };
            desktop.apply(Command::SetOutput(dwerg_layout::Output { rect, ..output(outputs) }));
            for raw in 1..=17 {
                let size = Size::new(120. + f64::from(raw * 97 % 700), 80. + f64::from(raw * 61 % 500));
                let at = Point::new(rect.x + f64::from(raw * 131 % 600), f64::from(raw * 71 % 400));
                let new = NewWindow { output: Some(on), place: Some(at), size, ..window(raw) };
                desktop.apply(Command::AddWindow(new));
                let windows = desktop.placement(on, View::Windows).windows;
                assert_eq!(windows.len(), raw as usize);
                for (i, (_, a)) in windows.iter().enumerate() {
                    assert!(
                        a.x >= -0.01
                            && a.y >= -0.01
                            && a.x + a.width <= width + 0.01
                            && a.y + a.height <= height + 0.01
                    );
                    assert!(a.width > 0. && a.height > 0.);
                    for (_, b) in &windows[i + 1..] {
                        let apart = a.x + a.width <= b.x
                            || b.x + b.width <= a.x
                            || a.y + a.height <= b.y
                            || b.y + b.height <= a.y;
                        assert!(apart, "{raw} windows on {width} x {height}: {a:?} {b:?}");
                    }
                }
            }
        }
    }
}
