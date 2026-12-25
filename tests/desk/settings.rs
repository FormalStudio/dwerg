//! The settings file, and what follows from it while the desktop runs.

use std::{fs, path::Path};

use dwerg_test::{Desk, Image, golden};

use crate::{overview::wallpaper::becomes, stage::Scene};

const AT: (u32, u32) = (160, 100);
const DAY: [u8; 4] = [200, 160, 80, 255];
const NIGHT: [u8; 4] = [20, 30, 90, 255];

fn picture(dir: &Path, name: &str, color: [u8; 4]) -> String {
    let path = dir.join(name);
    golden::write(&path, &Image { width: 320, height: 200, pixels: color.repeat(320 * 200) }).unwrap();
    path.display().to_string()
}

#[test]
fn the_wallpaper_changes_with_the_style_when_the_file_does() {
    let desk = Desk::start(&["320x200"]);
    let [day, night] = [("day.png", DAY), ("night.png", NIGHT)].map(|(name, color)| picture(desk.dir(), name, color));
    let file = desk.dir().join("settings.toml");
    let write = |style: &str| {
        let text = format!("[appearance]\nstyle = {style}\nwallpaper = {day:?}\nwallpaper-dark = {night:?}\n");
        fs::write(&file, text).unwrap();
    };
    write("\"light\"");
    becomes(&desk, 1, AT, DAY);
    write("\"dark\"");
    becomes(&desk, 1, AT, NIGHT);

    // A mistake in the style leaves it dark, and the rest of the file counts.
    let other = picture(desk.dir(), "other.png", [90, 20, 30, 255]);
    fs::write(&file, format!("[appearance]\nstyle = 3\nwallpaper = {day:?}\nwallpaper-dark = {other:?}\n")).unwrap();
    becomes(&desk, 1, AT, [90, 20, 30, 255]);

    // An editor puts a new file in place of the old one.
    let new = desk.dir().join("new.toml");
    fs::write(&new, format!("[appearance]\nwallpaper = {day:?}\n")).unwrap();
    fs::rename(&new, &file).unwrap();
    becomes(&desk, 1, AT, DAY);
}

/// What a shell looks like that has changed its settings, and one that has begun with them.
#[test]
fn a_shell_that_runs_becomes_one_that_was_started_with_the_new_settings() {
    let scene = |settings| Scene {
        outputs: &["1280x720"],
        settings,
        // Where a window opened depends on the bar of that time.
        windows: &[],
        apps: &[("Notes", "text-editor"), ("Files", "folder")],
        ..Scene::default()
    };
    let seen = |stage: &crate::stage::Stage| {
        [0, 1].map(|view| {
            stage.overview(view);
            stage.desk.capture(1)
        })
    };
    let last = "[appearance]\nstyle = \"light\"\ncolours = { bar = \"#100f0f\", on-bar = \"#fffcf0\" }\n[fonts]\nscale = 1.5\n\
                [bar]\nleft = [\"status\"]\ncenter = []\nright = [\"workspaces\", \"clock\"]\n\
                [dock]\nicon-size = 32\npinned = [\"org.example.Files\"]\nrunning = false\n";
    let stage = scene("appearance.style = \"dark\"").open();
    let first = seen(&stage);
    stage.overview(0);
    stage.follow(last);
    let changed = seen(&stage);
    let fresh = seen(&scene(last).open());
    for (view, ((first, changed), fresh)) in first.iter().zip(&changed).zip(&fresh).enumerate() {
        assert!(first != changed, "nothing changed in view {view}");
        golden::write(&dwerg_test::root().join(format!("artifacts/settings-{view}-changed.png")), changed).unwrap();
        golden::write(&dwerg_test::root().join(format!("artifacts/settings-{view}-fresh.png")), fresh).unwrap();
        assert!(changed == fresh, "view {view} is another one, see artifacts/settings-{view}-*.png");
    }
}
