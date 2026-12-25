//! The importer's binary, with a `dconf` that is a script.

#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

use std::{fs, os::unix::fs::PermissionsExt, path::Path, process::Command};

fn import(dir: &Path, arguments: &[&str]) -> (String, String) {
    let ran = Command::new(env!("CARGO_BIN_EXE_dwerg-import"))
        .args(arguments)
        .env("PATH", format!("{}:/usr/bin:/bin", dir.display()))
        .env("XDG_CONFIG_HOME", dir.join("config"))
        .output()
        .unwrap();
    assert!(ran.status.success(), "{ran:?}");
    (String::from_utf8(ran.stdout).unwrap(), String::from_utf8(ran.stderr).unwrap())
}

#[test]
fn it_prints_and_writes_only_when_told_to() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("dconf");
    let dump = "[org/gnome/desktop/interface]\\nclock-show-seconds=true\\nlocate-pointer=true\\n";
    fs::write(&program, format!("#!/bin/sh\n[ \"$*\" = 'dump /' ] || exit 1\nprintf \"{dump}\"\n")).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let file = dir.path().join("config/dwerg/settings.toml");

    let (printed, left) = import(dir.path(), &[]);
    assert_eq!((&*printed, file.exists()), ("[clock]\nseconds = true\n", false));
    assert_eq!(left, "not taken over: org.gnome.desktop.interface locate-pointer\n");

    assert_eq!(import(dir.path(), &["--write"]).0, "clock.seconds\n");
    assert_eq!(fs::read_to_string(&file).unwrap(), printed);
    assert_eq!(import(dir.path(), &["--write"]).0, "");
}
