//! An app in a call that shares the screen, by the way that it goes everywhere: `xdg-desktop-portal`, our backend behind it, and
//! PipeWire with its session manager.

use std::{fs::File, process::Stdio};

use dwerg_comp::ClockKind;
use dwerg_protocol::client::dwerg_desktop_v1::{Answer, Event};
use dwerg_test::{Client, Desk, DeskOptions, root};

use crate::{Running, changed, keep, key, of, still, until};

const TAB: u32 = 15;
const ENTER: u32 = 28;
const SPACE: u32 = 57;

/// A call in Chromium with the microphone that is not the first one, of a display or of the browser's own window.
fn chromium_calls(window: bool) {
    let desk = Desk::with(DeskOptions { outputs: vec!["1280x800".into()], clock: ClockKind::Real, shell: Vec::new() });
    let mut shell = desk.connect_as(Client::Shell);
    let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    let home = tempfile::tempdir().unwrap();
    let (apps, output) = (root().join("tests/apps"), File::create(home.path().join("log")).unwrap());
    let profile = home.path().join("profile/Default");
    std::fs::create_dir_all(&profile).unwrap();
    let may_hear = r#"{"profile":{"default_content_setting_values":{"media_stream_mic":1}}}"#;
    std::fs::write(profile.join("Preferences"), may_hear).unwrap();
    let mut app = of(&desk, "dbus-run-session");
    app.arg("--").arg(apps.join("share.sh")).args([
        "chromium",
        "--ozone-platform=wayland",
        "--no-sandbox",
        "--test-type",
        "--no-first-run",
        "--password-store=basic",
        // The container has no other network.
        "--allow-loopback-in-peer-connection",
    ]);
    app.arg(format!("--user-data-dir={}/profile", home.path().display()));
    app.arg("http://127.0.0.1:8000/share.html#Tone");
    app.env("HOME", home.path()).env("XDG_CURRENT_DESKTOP", "Dwerg").env("PORTAL", desk.listen(Client::Portal));
    app.stdin(Stdio::null()).stdout(output.try_clone().unwrap()).stderr(output);
    let mut app = Running { child: app.spawn().unwrap(), home };
    let mut says = |what: &str| {
        until(what, || {
            assert!(app.ended().is_none(), "it ended");
            let titles: Vec<_> = desk.report().windows.into_iter().map(|(.., title)| title).collect();
            assert!(!titles.iter().any(|title| title.contains("failed")), "{titles:?}");
            titles.iter().any(|title| title.contains(what)).then_some(())
        });
    };
    says("ready");
    still(&desk);
    // The page has the keys: from the list of microphones to the button for a screen, and the next one is for a window.
    for _ in 0..if window { 3 } else { 2 } {
        key(&desk, &[TAB]);
    }
    key(&desk, &[SPACE]);

    // Chromium has a dialog of its own, which asks the portal as soon as it shows screens or windows.
    let serial = until("the user is asked", || {
        shell.sync();
        shell.heard.desktop.iter().find_map(|event| match event {
            Event::ShareQuestion { serial, .. } => Some(*serial),
            _ => None,
        })
    });
    let before = still(&desk);
    let (number, [_, _, width, height]) = desk.report().places[0];
    if window {
        model.choose_window(serial, number);
    } else {
        model.choose_display(serial, 1);
    }
    model.answer(serial, Answer::Allow);
    shell.sync();
    // It shows what was chosen, and has Share for Enter.
    changed(&desk, &before, "Chromium shows what was chosen");
    keep(&still(&desk), if window { "share-chromium-dialog-window" } else { "share-chromium-dialog" });
    key(&desk, &[ENTER]);
    let (width, height) = if window { (width, height) } else { (1280., 800.) };
    says(&format!("hears, sees green in {width}x{height}"));
    keep(&still(&desk), if window { "share-chromium-window" } else { "share-chromium" });

    shell.sync();
    // The first one was for the dialog. After that Chromium has shown its token, and nobody was asked again.
    let count = |is: fn(&Event) -> bool| shell.heard.desktop.iter().filter(|event| is(event)).count();
    assert_eq!(count(|event| matches!(event, Event::ShareQuestion { .. })), 1);
    let share = shell.heard.desktop.iter().rev().find_map(|event| match event {
        Event::Share { share, .. } => Some(*share),
        _ => None,
    });
    model.end_share(share.unwrap());
    shell.sync();
    says("it is over");
}

#[test]
fn chromium_shares_a_display_in_a_call() {
    chromium_calls(false);
}

#[test]
fn chromium_shares_a_window_in_a_call() {
    chromium_calls(true);
}
