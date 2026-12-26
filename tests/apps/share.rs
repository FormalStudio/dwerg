//! An app in a call that shares the screen, by the way that it goes everywhere: `xdg-desktop-portal`, our backend behind it, and
//! PipeWire with its session manager.

use std::{fs::File, process::Stdio};

use dwerg_comp::ClockKind;
use dwerg_protocol::client::dwerg_desktop_v1::{Answer, Event};
use dwerg_test::{Client, Desk, DeskOptions, root};

use crate::{LEFT, Running, button, keep, of, point, still, until};

#[test]
fn chromium_shares_a_display() {
    let desk = Desk::with(DeskOptions { outputs: vec!["1280x800".into()], clock: ClockKind::Real, shell: Vec::new() });
    let mut shell = desk.connect_as(Client::Shell);
    let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
    let home = tempfile::tempdir().unwrap();
    let (apps, output) = (root().join("tests/apps"), File::create(home.path().join("log")).unwrap());
    let mut app = of(&desk, "dbus-run-session");
    app.arg("--").arg(apps.join("share.sh")).args([
        "chromium",
        "--ozone-platform=wayland",
        "--no-sandbox",
        "--test-type",
        "--no-first-run",
        "--password-store=basic",
    ]);
    app.arg(format!("--user-data-dir={}/profile", home.path().display()));
    app.arg(format!("file://{}/share.html", apps.display()));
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
    let [left, top, width, height] = desk.report().places[0].1;
    point(&desk, (left + width / 2., top + height / 2.));
    button(&desk, LEFT, true);
    button(&desk, LEFT, false);

    let serial = until("the user is asked", || {
        shell.sync();
        shell.heard.desktop.iter().find_map(|event| match event {
            Event::ShareQuestion { serial, .. } => Some(*serial),
            _ => None,
        })
    });
    model.choose_display(serial, 1);
    model.answer(serial, Answer::Allow);
    shell.sync();
    says("sees green in 1280x800");
    keep(&still(&desk), "share-chromium");

    model.end_shares();
    shell.sync();
    says("it is over");
}
