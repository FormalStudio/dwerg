//! An app that goes on without a window asks for that through the real `xdg-desktop-portal`, with our backend behind it.

use dwerg_comp::ClockKind;
use dwerg_test::{Client, Desk, DeskOptions, root};

use crate::of;

#[test]
fn an_app_may_go_on_without_a_window() {
    let desk = Desk::with(DeskOptions { outputs: vec!["640x480".into()], clock: ClockKind::Real, shell: Vec::new() });
    let home = tempfile::tempdir().unwrap();
    let apps = root().join("tests/apps");
    let mut app = of(&desk, "dbus-run-session");
    app.arg("--").arg(apps.join("share.sh")).arg("python3").arg(apps.join("background.py"));
    app.env("HOME", home.path()).env("XDG_CURRENT_DESKTOP", "Dwerg").env("PORTAL", desk.listen(Client::Portal));
    assert!(app.status().unwrap().success());
}
