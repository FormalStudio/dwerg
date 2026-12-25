//! What an app makes of the user's look, which it has from `xdg-desktop-portal` and that from Dwerg's backend. Nothing here
//! has a setting of GNOME's.

use std::{path::Path, process::Stdio};

use dwerg_comp::ClockKind;
use dwerg_test::{Desk, DeskOptions, Image, root};

use crate::{Running, keep, of, still, until};

fn write(home: &Path, text: &str) {
    let folder = home.join(".config/dwerg");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("new"), text).unwrap();
    std::fs::rename(folder.join("new"), folder.join("settings.toml")).unwrap();
}

/// How bright a place in the window's middle is, of 255.
fn brightness(desk: &Desk, picture: &Image) -> u32 {
    let [left, top, width, height] = desk.report().places[0].1;
    let [red, green, blue, _] = picture.at((left + width / 2.) as u32, (top + height / 2.) as u32);
    (u32::from(red) + u32::from(green) + u32::from(blue)) / 3
}

/// The app is dark in its first picture and light once the user is. `titles` are its own then, if it says so there.
fn check(name: &str, command: &[&str], titles: Option<[&str; 2]>) {
    let desk = Desk::with(DeskOptions { outputs: vec!["1280x800".into()], clock: ClockKind::Real, shell: Vec::new() });
    let home = tempfile::tempdir().unwrap();
    write(home.path(), "[appearance]\nstyle = \"dark\"\naccent = \"red\"\n[motion]\nreduced = true\n");
    let (apps, log) = (root().join("tests/apps"), home.path().join("log"));
    let word =
        |word: &&str| word.replace("HOME", home.path().to_str().unwrap()).replace("APPS", apps.to_str().unwrap());
    let output = std::fs::File::create(&log).unwrap();
    let mut app = of(&desk, "dbus-run-session");
    // The session has started the portal before the first app.
    let first = "gdbus call --session --dest org.freedesktop.portal.Desktop --object-path /org/freedesktop/portal/desktop \
        --method org.freedesktop.portal.Settings.ReadOne org.freedesktop.appearance color-scheme && exec \"$@\"";
    app.args(["--", "sh", "-c", first, "sh"])
        .args(command.iter().map(word))
        .env("HOME", home.path())
        .env("XDG_CURRENT_DESKTOP", "Dwerg");
    app.stdin(Stdio::null()).stdout(output.try_clone().unwrap()).stderr(output);
    let mut app = Running { child: app.spawn().unwrap(), home };

    let title = |app: &mut Running| {
        assert!(app.ended().is_none(), "it ended");
        let windows = desk.report().windows;
        windows.into_iter().next().map(|(.., title)| title)
    };
    let is_there = |title: &String| titles.is_none() || title.contains("look: ");
    let first = until("it has a window", || title(&mut app).filter(is_there));
    if let Some([dark, _]) = titles {
        assert!(first.contains(dark), "{first}");
    }
    let picture = still(&desk);
    keep(&picture, &format!("{name}-dark"));
    assert!(brightness(&desk, &picture) < 80, "it is not dark");

    write(app.home.path(), "[appearance]\nstyle = \"light\"\naccent = \"green\"\n");
    if let Some([_, light]) = titles {
        until("it says that it is light", || title(&mut app).filter(|title| title.contains(light)));
    }
    until("it is light", || (brightness(&desk, &still(&desk)) > 200).then_some(()));
    keep(&still(&desk), &format!("{name}-light"));
}

#[test]
fn libadwaita_has_the_users_look() {
    check("look-libadwaita", &["python3", "APPS/look.py"], Some(["look: dark red", "look: light green"]));
}

/// That the user wants less motion reaches neither it nor Firefox from the portal.
#[test]
fn chromium_has_the_users_look() {
    let command = &[
        "chromium",
        "--ozone-platform=wayland",
        "--no-sandbox",
        "--test-type",
        "--no-first-run",
        "--password-store=basic",
        "--user-data-dir=HOME/profile",
        "file://APPS/look.html",
    ];
    check("look-chromium", command, Some(["look: dark", "look: light"]));
}

#[test]
fn firefox_has_the_users_look() {
    let command = &[
        "sh",
        "-c",
        "mkdir HOME/profile && cp APPS/firefox.js HOME/profile/user.js && \
        exec firefox --no-remote --profile HOME/profile file://APPS/look.html",
    ];
    check("look-firefox", command, Some(["look: dark", "look: light"]));
}

#[test]
fn nativedesktop_has_the_users_look() {
    check("look-nativedesktop", &["APPS/../../target/apps/debug/nativedesktop-app"], None);
}
