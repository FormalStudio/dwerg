//! An app that goes on without a window asks for that through the real `xdg-desktop-portal`, with our backend behind it.

use std::fs;

use dwerg_comp::ClockKind;
use dwerg_test::{Client, Desk, DeskOptions, root};

use crate::of;

#[test]
fn an_app_may_go_on_without_a_window() {
    let desk = Desk::with(DeskOptions { outputs: vec!["640x480".into()], clock: ClockKind::Real, shell: Vec::new() });
    let home = tempfile::tempdir().unwrap();
    let apps = root().join("tests/apps");
    // The frontend answers a program outside of a sandbox once that has said which of the installed apps it is.
    let installed = home.path().join("share/applications");
    fs::create_dir_all(&installed).unwrap();
    let entry = "[Desktop Entry]\nType=Application\nName=Alarm\nExec=python3\n";
    fs::write(installed.join("org.example.Alarm.desktop"), entry).unwrap();
    let mut app = of(&desk, "dbus-run-session");
    app.arg("--").args(["timeout", "60"]).arg(apps.join("portal")).arg("python3").arg(apps.join("background.py"));
    app.env("HOME", home.path()).env("XDG_DATA_HOME", home.path().join("share")).env("XDG_CURRENT_DESKTOP", "Dwerg");
    app.env("WAYLAND_DISPLAY", desk.listen(Client::Portal));
    assert!(app.status().unwrap().success());
}
