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

    assert_eq!(import(dir.path(), &["--write"]).0, "clock.seconds = true\n");
    assert_eq!(fs::read_to_string(&file).unwrap(), printed);
    assert_eq!(import(dir.path(), &["--write"]).0, "");
}

/// `just gnome` has the schemas for this.
#[test]
fn gnome_has_the_names_and_defaults_that_the_importer_counts_on() {
    if std::env::var_os("DWERG_DCONF").is_none() {
        return;
    }
    let home = tempfile::tempdir().unwrap();
    let ran = Command::new("gsettings")
        .args(["list-recursively"])
        .env("HOME", home.path())
        .env("GSETTINGS_BACKEND", "memory")
        .output()
        .unwrap();
    let all = String::from_utf8(ran.stdout).unwrap();
    for line in include_str!("gnome/defaults.txt").lines() {
        assert!(all.lines().any(|one| one == line), "{line}");
    }
}

/// A distribution has files beside GNOME's schemas that `dconf` does not know of.
#[test]
fn what_the_distribution_has_set_is_taken_over() {
    if std::env::var_os("DWERG_DCONF").is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let schemas = dir.path().join("share/glib-2.0/schemas");
    fs::create_dir_all(&schemas).unwrap();
    for file in fs::read_dir("/usr/share/glib-2.0/schemas").unwrap().map(|file| file.unwrap().path()) {
        fs::copy(&file, schemas.join(file.file_name().unwrap())).unwrap();
    }
    let set = "[org.gnome.desktop.interface:GNOME]\nclock-show-seconds=true\n\
               [org.gnome.desktop.interface:Other]\nclock-show-date=false\n\
               [org.gnome.desktop.wm.preferences]\nbutton-layout='close:'\n";
    fs::write(schemas.join("90_site.gschema.override"), set).unwrap();
    assert!(Command::new("glib-compile-schemas").arg(&schemas).status().unwrap().success());
    let ran = Command::new("dbus-run-session")
        .args(["--", env!("CARGO_BIN_EXE_dwerg-import")])
        .env("HOME", dir.path())
        .env("XDG_CONFIG_HOME", dir.path().join("config"))
        .env("XDG_RUNTIME_DIR", dir.path())
        .env("XDG_DATA_DIRS", dir.path().join("share"))
        .output()
        .unwrap();
    let printed = String::from_utf8(ran.stdout).unwrap();
    assert_eq!(printed, "[clock]\nseconds = true\n\n[windows]\nbuttons-side = \"left\"\n", "{:?}", ran.stderr);
}
