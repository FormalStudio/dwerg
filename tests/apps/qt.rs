//! That Qt itself reads what Dwerg writes for its apps, and that both can write in one file.

use std::{ffi::OsString, fs, path::Path, process::Stdio};

use dwerg_comp::ClockKind;
use dwerg_test::{Desk, DeskOptions, root};
use dwerg_theme::qt::{Colours, Font, Installed, Look, Themes, Writer, give_back, gnome};

use crate::{Running, of, pause, until};

fn variable(home: &Path, desktop: &'static str) -> impl Fn(&str) -> Option<OsString> {
    let home = home.to_owned();
    move |name| match name {
        "HOME" | "XDG_RUNTIME_DIR" => Some(home.clone().into()),
        "XDG_CURRENT_DESKTOP" => Some(desktop.into()),
        _ => None,
    }
}

fn look(dark: bool) -> Look {
    let colours = |dark| Colours::new(gnome([0x35, 0x84, 0xe4], dark), dark);
    let font = |family: &str| Font { family: family.into(), style: String::new(), points: 11. };
    Look {
        dark,
        light_colours: colours(false),
        dark_colours: colours(true),
        interface: font("DejaVu Serif"),
        monospace: font("DejaVu Sans Mono"),
        icons: None,
    }
}

fn value<'a>(text: &'a str, group: &str, key: &str) -> Option<&'a str> {
    let start = format!("[{group}]");
    let lines = text.lines().skip_while(|line| *line != start).skip(1).take_while(|line| !line.starts_with('['));
    lines.filter_map(|line| line.split_once('=')).find(|(name, _)| *name == key).map(|(_, value)| value)
}

#[test]
fn qt6_has_the_colours_and_the_font_of_kdeglobals() {
    let desk = Desk::with(DeskOptions { outputs: vec!["1280x800".into()], clock: ClockKind::Real, shell: Vec::new() });
    for dark in [true, false] {
        let home = tempfile::tempdir().unwrap();
        let session = Writer::start(variable(home.path(), "Dwerg")).unwrap().unwrap();
        session.tell(&look(dark), Installed::default()).unwrap();
        let text = fs::read_to_string(home.path().join(".config/kdeglobals")).unwrap();
        let of_group = |group: &str, key: &str| value(&text, &format!("Colors:{group}"), key).unwrap();
        let expected = [
            of_group("Window", "BackgroundNormal"),
            of_group("Window", "ForegroundNormal"),
            of_group("View", "BackgroundNormal"),
            of_group("Selection", "BackgroundNormal"),
            "DejaVu-Serif",
        ];
        let output = fs::File::create(home.path().join("log")).unwrap();
        let mut app = of(&desk, "python3");
        app.arg(root().join("tests/apps/qt-look.py")).args(["-platform", "wayland"]);
        app.env("HOME", home.path()).env("QT_QPA_PLATFORMTHEME", "kde").env("KDE_SESSION_VERSION", "6");
        app.stdin(Stdio::null()).stdout(output.try_clone().unwrap()).stderr(output);
        let mut app = Running { child: app.spawn().unwrap(), home };
        let title = until("it says what it has", || {
            assert!(app.ended().is_none(), "it ended");
            desk.report().windows.into_iter().map(|(.., title)| title).find(|title| title.starts_with("look: "))
        });
        assert_eq!(title, format!("look: {}", expected.join(" ")));
        drop(app);
        until("its window is gone", || desk.report().windows.is_empty().then_some(()));
    }
}

#[test]
fn qt6ct_updates_an_open_window_for_both_style_and_accent() {
    let desk = Desk::with(DeskOptions { outputs: vec!["1280x800".into()], clock: ClockKind::Real, shell: Vec::new() });
    let home = tempfile::tempdir().unwrap();
    let session = Writer::start(variable(home.path(), "Dwerg")).unwrap().unwrap();
    let ct = Some(Themes { ct: true, plasma: false });
    let installed = Installed { qt5: ct, qt6: ct };
    session.tell(&look(false), installed).unwrap();
    let mut app = of(&desk, "python3");
    app.arg(root().join("tests/apps/qt-look.py")).args(["-platform", "wayland"]);
    app.env("HOME", home.path()).env("QT_QPA_PLATFORMTHEME", installed.platform_theme());
    app.env("QT_LOGGING_RULES", "qt6ct.debug=true");
    let mut app = Running { child: app.spawn().unwrap(), home };
    let mut green = look(true);
    green.dark_colours = Colours::new(gnome([0x26, 0xa2, 0x69], true), true);
    for next in [look(false), look(true), green] {
        session.tell(&next, installed).unwrap();
        let text = fs::read_to_string(app.home.path().join(".config/kdeglobals")).unwrap();
        let window = value(&text, "Colors:Window", "BackgroundNormal").unwrap();
        let accent = value(&text, "Colors:Selection", "BackgroundNormal").unwrap();
        until("the open window uses the new colours", || {
            assert!(app.ended().is_none());
            let windows = desk.report().windows;
            let (.., title) = windows.first()?;
            let parts: Vec<_> = title.split_whitespace().collect();
            (parts.get(1) == Some(&window) && parts.get(4) == Some(&accent)).then_some(())
        });
    }
}

#[test]
fn no_setting_is_lost_that_qt6_saves_while_dwerg_writes_in_the_same_file() {
    let home = tempfile::tempdir().unwrap();
    let file = home.path().join(".config/qt6ct/qt6ct.conf");
    let session = Writer::start(variable(home.path(), "Dwerg")).unwrap().unwrap();
    let installed = Installed { qt5: None, qt6: Some(Themes { ct: true, plasma: false }) };
    session.tell(&look(true), installed).unwrap();
    let end = home.path().join("end");
    let mut app = std::process::Command::new("python3");
    app.arg(root().join("tests/apps/qt-saves.py")).args([&file, &end]).stdout(Stdio::piped());
    let app = app.spawn().unwrap();
    until("the app saves", || fs::read_to_string(&file).unwrap().contains("[Saved]").then_some(()));
    for turn in 0..40 {
        // Another font each time, so that there is something to write.
        let mut look = look(turn % 2 == 0);
        look.interface.points = 8. + f64::from(turn % 7);
        session.tell(&look, installed).unwrap();
        pause(20);
    }
    fs::write(&end, "").unwrap();
    let app = app.wait_with_output().unwrap();
    assert!(app.status.success());
    let saved: u32 = String::from_utf8(app.stdout).unwrap().trim().parse().unwrap();
    assert!(saved > 10, "both write at the same time, and it saved only {saved}");
    let has_all = |text: &str| (0..saved).all(|n| value(text, "Saved", &format!("key{n}")) == Some(&n.to_string()));
    let text = fs::read_to_string(&file).unwrap();
    assert!(has_all(&text), "{text}");
    assert_eq!(value(&text, "Appearance", "custom_palette"), Some("true"));
    drop(session);
    give_back(variable(home.path(), "GNOME")).unwrap();
    let text = fs::read_to_string(&file).unwrap();
    assert!(has_all(&text) && !text.contains("custom_palette"), "{text}");
}
