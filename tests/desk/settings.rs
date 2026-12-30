//! The settings file, and what follows from it while the desktop runs.

#[path = "../../crates/dwerg-settings/tests/gnome/program.rs"]
mod program;

use std::{fs, path::Path};

use dwerg_test::{Desk, Image, golden};

use crate::{
    overview::wallpaper::becomes,
    stage::{ESCAPE, RIGHT_BUTTON, Scene, Stage, around, crop},
};

const AT: (u32, u32) = (160, 100);
const DAY: [u8; 4] = [200, 160, 80, 255];
const NIGHT: [u8; 4] = [20, 30, 90, 255];

fn picture(dir: &Path, name: &str, color: [u8; 4]) -> String {
    let path = dir.join(name);
    golden::write(&path, &Image { width: 320, height: 200, pixels: color.repeat(320 * 200) }).unwrap();
    path.display().to_string()
}

#[test]
fn the_installed_wallpaper_follows_the_style_until_one_is_chosen() {
    let desk = Desk::start(&["320x200"]);
    let file = desk.dir().join("settings.toml");
    let folder = desk.dir().join("backgrounds");
    fs::create_dir_all(&folder).unwrap();
    fs::write(&file, "appearance.background-colour = '#543210'").unwrap();
    becomes(&desk, 1, AT, [0x54, 0x32, 0x10, 255]);
    picture(&folder, "loom-light.webp", DAY);
    picture(&folder, "loom-dark.webp", NIGHT);
    fs::write(&file, "appearance.style = 'light'").unwrap();
    becomes(&desk, 1, AT, DAY);
    fs::write(&file, "appearance.style = 'dark'").unwrap();
    becomes(&desk, 1, AT, NIGHT);
    fs::write(&file, "appearance.style = 'dark'\nappearance.wallpaper = '#6f8396'").unwrap();
    becomes(&desk, 1, AT, [0x6f, 0x83, 0x96, 255]);
    fs::write(&file, "appearance.style = 'dark'").unwrap();
    becomes(&desk, 1, AT, NIGHT);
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

    // A colour is a wallpaper too, also on a display that comes later.
    fs::write(&file, "appearance.wallpaper = \"#6f8396\"\n").unwrap();
    becomes(&desk, 1, AT, [0x6f, 0x83, 0x96, 255]);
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
    let seen = |stage: &Stage| {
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

/// The shell of a scene has been up for a day. A clock of motion that begins again is a day behind what moves.
#[test]
fn a_shell_that_was_up_for_a_day_draws_for_a_new_look_once_and_for_no_other_setting() {
    let stage = Scene::default().open();
    // What is behind an item fades in under the pointer, and remembers when.
    stage.point(30., 15.);
    let before = stage.drawn();
    let same = "appearance.style = \"dark\"\nappearance.blur = 0.5\nfonts.document = \"Geist 12\"\nmotion.speed = 2\n";
    // The mistake is told when the file was read.
    fs::write(stage.folder().join("settings.toml"), format!("{same}clock.none = 1\n")).unwrap();
    stage.desk.until("the shell has the settings", |_| stage.desk.log().contains("clock.none"));
    stage.rest(|_| true);
    assert_eq!(stage.drawn(), before, "none of them is one of the shell's look");
    // The colours are the same ones, so nothing begins anew.
    stage.follow(&format!("{same}fonts.scale = 1.25\n"));
    let drawn = stage.drawn();
    stage.settle();
    assert_eq!(stage.drawn(), drawn, "it rests");
}

#[test]
fn an_open_menu_changes_with_the_rest() {
    let stage = Scene {
        outputs: &["1280x720"],
        settings: "appearance.style = \"dark\"\ndock.pinned = [\"org.example.Notes\"]\n",
        apps: &[("Notes", "text-editor")],
        ..Scene::default()
    };
    let stage = stage.open();
    stage.overview(1);
    let open = || {
        stage.point(600., 670.);
        stage.click(RIGHT_BUTTON);
        stage.point(20., 400.);
        stage.desk.capture(1)
    };
    let small = open();
    stage.follow("dock.pinned = [\"org.example.Notes\"]\n[fonts]\ninterface = \"Adwaita Mono 16.5\"\n");
    let changed = stage.desk.capture(1);
    stage.key(ESCAPE);
    assert!(stage.desk.capture(1) != changed, "it was still open");
    let fresh = open();
    for (name, picture) in [("small", &small), ("changed", &changed), ("fresh", &fresh)] {
        golden::write(&dwerg_test::root().join(format!("artifacts/settings-menu-{name}.png")), picture).unwrap();
    }
    assert!(changed == fresh, "see artifacts/settings-menu-*.png");
    assert!(small != changed);
}

#[test]
fn an_open_menu_closes_when_its_app_goes_elsewhere_or_is_unpinned() {
    let settings = "appearance.style = \"dark\"\ndock.pinned = [\"org.example.Notes\"]\n";
    for other in [
        format!("{settings}dock.icon-size = 32\n"),
        settings.replace("[\"", "[\"org.example.Files\", \""),
        settings.replace("[\"org.example.Notes\"]", "[]"),
    ] {
        let apps = [("Notes", "text-editor"), ("Files", "system-file-manager")];
        let stage = Scene { outputs: &["1280x720"], settings, apps: &apps, ..Scene::default() }.open();
        stage.overview(1);
        stage.point(600., 670.);
        stage.click(RIGHT_BUTTON);
        stage.point(20., 400.);
        stage.follow(&other);
        let after = stage.desk.capture(1);
        let fresh = Scene { outputs: &["1280x720"], settings: &other, apps: &apps, ..Scene::default() }.open();
        fresh.overview(1);
        fresh.point(20., 400.);
        let fresh = fresh.desk.capture(1);
        for (name, picture) in [("after", &after), ("fresh", &fresh)] {
            golden::write(&dwerg_test::root().join(format!("artifacts/settings-elsewhere-{name}.png")), picture)
                .unwrap();
        }
        assert!(after == fresh, "see artifacts/settings-elsewhere-*.png: {other}");
    }
}

#[test]
fn the_clock_follows_the_file() {
    let settings = "bar = { left = [], right = [] }\nclock = { date = true, weekday = true, seconds = true }\n";
    let stage = Scene { settings, clock: "", ..Scene::default() }.open();
    let width = || {
        let bar = crop(&stage.desk.capture(1), 0, 30);
        let places = (0..30).flat_map(|y| (0..1920).map(move |x| (x, y)));
        around(places.filter(|(x, y)| bar.at(*x, *y) != bar.at(0, 0)))[2]
    };
    let long = width();
    fs::write(stage.folder().join("settings.toml"), settings.replace("true", "false")).unwrap();
    stage.desk.until("the clock has the time alone", |_| width() < long / 2);
}

/// With a `dconf` that keeps its keys as files.
#[test]
fn the_shell_of_a_session_tells_gtk_and_qt_and_the_end_gives_back() {
    let folder = tempfile::tempdir().unwrap();
    let path = |name: &str| folder.path().join(name).display().to_string();
    let dconf = include_str!("../../crates/dwerg-settings/tests/gnome/dconf.sh");
    program::program(&folder.path().join("dconf"), dconf);
    let key = |name: &str| fs::read_to_string(folder.path().join("store/org/gnome/desktop/interface").join(name)).ok();
    let system = format!("{}:/usr/bin:/bin", folder.path().display());
    let environment = [
        format!("PATH={system}"),
        format!("XDG_STATE_HOME={}", path("state")),
        format!("XDG_CONFIG_HOME={}", path("config")),
        "XDG_CURRENT_DESKTOP=Dwerg".into(),
        "DBUS_SESSION_BUS_ADDRESS=there".into(),
    ];
    let environment = environment.each_ref().map(String::as_str);
    let is = |stage: &Stage, value: Option<&str>| {
        stage.desk.until("GTK has the style", |_| key("color-scheme").as_deref() == value);
    };
    let stage = Scene { settings: "appearance.style = \"dark\"", environment: &environment, ..Scene::default() }.open();
    is(&stage, Some("'prefer-dark'"));
    let of_qt = folder.path().join("config/kdeglobals");
    let qt_has = |name: &str| fs::read_to_string(&of_qt).is_ok_and(|text| text.contains(name));
    assert!(qt_has("ColorScheme=DwergDark"), "Qt is told first");
    stage.follow("appearance.style = \"light\"");
    is(&stage, Some("'default'"));
    assert!(qt_has("ColorScheme=DwergLight"));
    // What goes wrong with Qt's file is tried again, also when nothing else changes.
    let whole = fs::read_to_string(&of_qt).unwrap();
    fs::write(&of_qt, format!("{whole}[Broken\n")).unwrap();
    stage.follow("appearance.style = \"dark\"");
    is(&stage, Some("'prefer-dark'"));
    assert!(qt_has("ColorScheme=DwergLight") && qt_has("[Broken"), "it is not understood");
    fs::write(&of_qt, whole).unwrap();
    stage.desk.until("Qt has it as well", |_| qt_has("ColorScheme=DwergDark"));
    stage.follow("appearance.style = \"light\"");
    is(&stage, Some("'default'"));
    let plain = stage.bar(1, 32);
    let native = folder.path().join("state/dwerg/theme.json");
    let before = key("gtk-theme");
    stage.follow("appearance.style = 'light'\nappearance.matugen-style = 'vibrant'");
    stage.desk.until("GTK has the palette", |_| key("gtk-theme").as_deref() == Some("'.dwerg-material-a'"));
    assert!(native.is_file());
    assert!(stage.bar(1, 32) != plain);
    stage.follow("appearance.style = 'light'\nappearance.matugen-style = 'monochrome'");
    stage.desk.until("GTK reloads the palette", |_| key("gtk-theme").as_deref() == Some("'.dwerg-material-b'"));
    stage.follow("appearance.style = 'light'");
    stage.desk.until("GTK has its former theme", |_| key("gtk-theme") == before);
    assert!(!native.exists());
    assert!(stage.bar(1, 32) == plain);
    let end = |session: &Path| {
        let mut program = std::process::Command::new(dwerg_test::program("dwerg-give-back"));
        program.env("PATH", &system).env("XDG_STATE_HOME", path("state")).env("XDG_RUNTIME_DIR", session);
        program.env("XDG_CONFIG_HOME", path("config")).env("XDG_DATA_HOME", path("data"));
        assert!(program.status().unwrap().success());
    };
    end(stage.desk.dir());
    is(&stage, Some("'default'"));
    assert!(of_qt.exists());
    drop(stage);
    end(folder.path());
    assert!(!of_qt.exists());
    assert_eq!(key("color-scheme"), None);
}

#[test]
fn the_running_dock_changes_icon_themes_in_both_directions() {
    let settings = |theme: &str| format!("appearance.icons = \"{theme}\"\ndock.pinned = [\"org.example.Files\"]\n");
    let stage = Scene { apps: &[("Files", "dwerg-sample")], windows: &[], ..Scene::default() }.open();
    for (name, colour) in [("First", "#fa167a"), ("Second", "#10e69c")] {
        let dir = stage.folder().join("icons").join(name);
        fs::create_dir_all(dir.join("scalable/apps")).unwrap();
        fs::write(dir.join("index.theme"), format!("[Icon Theme]\nName={name}\nDirectories=scalable/apps\n\n[scalable/apps]\nSize=48\nType=Scalable\nMinSize=1\nMaxSize=512\nContext=Applications\n")).unwrap();
        fs::write(dir.join("scalable/apps/dwerg-sample.svg"), format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="48" height="48"><rect width="48" height="48" fill="{colour}"/></svg>"#)).unwrap();
    }
    stage.overview(1);
    for (name, colour) in
        [("First", [250, 22, 122, 255]), ("Second", [16, 230, 156, 255]), ("First", [250, 22, 122, 255])]
    {
        stage.follow(&settings(name));
        let image = stage.desk.capture(1);
        assert!(image.pixels.as_chunks::<4>().0.iter().filter(|pixel| **pixel == colour).count() > 200, "{name}");
    }
}
