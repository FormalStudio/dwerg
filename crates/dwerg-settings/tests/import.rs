//! The importer's binary, with a `dconf` that is a script.

#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

#[path = "gnome/program.rs"]
mod program;

use std::{fs, path::Path, process::Command};

use program::program;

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
    let dump = "[org/gnome/desktop/interface]\\nclock-show-seconds=true\\nlocate-pointer=true\\n";
    let text = format!("#!/bin/sh\n[ \"$*\" = 'dump /' ] || exit 1\nprintf \"{dump}\"\n");
    program(&dir.path().join("dconf"), &text);
    let file = dir.path().join("config/dwerg/settings.toml");

    let (printed, left) = import(dir.path(), &[]);
    assert_eq!((&*printed, file.exists()), ("[clock]\nseconds = true\n", false));
    assert_eq!(left, "not taken over: org.gnome.desktop.interface locate-pointer\n");

    assert_eq!(import(dir.path(), &["--write"]).0, "clock.seconds = true\n");
    assert_eq!(fs::read_to_string(&file).unwrap(), printed);
    assert_eq!(import(dir.path(), &["--write"]).0, "");
}

#[test]
fn the_first_login_writes_once_and_never_over_a_file() {
    let dir = tempfile::tempdir().unwrap();
    let dconf = |text: &str| program(&dir.path().join("dconf"), &format!("#!/bin/sh\n{text}\n"));
    let first = || {
        let ran = Command::new(env!("CARGO_BIN_EXE_dwerg-import"))
            .arg("--first")
            .env("PATH", format!("{}:/usr/bin:/bin", dir.path().display()))
            .env("XDG_CONFIG_HOME", dir.path().join("config"))
            .env("XDG_STATE_HOME", dir.path().join("state"))
            .output()
            .unwrap();
        (ran.status.success(), String::from_utf8(ran.stdout).unwrap())
    };
    let another_user = || fs::remove_dir_all(dir.path().join("state")).unwrap();
    let file = dir.path().join("config/dwerg/settings.toml");
    let works = "printf '[org/gnome/desktop/interface]\\nclock-show-seconds=true\\n'";

    dconf(works);
    assert_eq!(first(), (true, "settings taken over from GNOME: 1\n".into()));
    assert_eq!(fs::read_to_string(&file).unwrap(), "[clock]\nseconds = true\n");
    fs::remove_file(&file).unwrap();
    assert_eq!((first(), file.exists()), ((true, String::new()), false), "the second login");

    another_user();
    fs::write(&file, "").unwrap();
    assert_eq!(first(), (true, String::new()));
    assert_eq!(fs::read_to_string(&file).unwrap(), "", "an empty file is the user's as well");
    fs::remove_file(&file).unwrap();
    assert_eq!((first(), file.exists()), ((true, String::new()), false), "the login after the user removed it");

    another_user();
    std::os::unix::fs::symlink("nowhere", &file).unwrap();
    assert_eq!((first(), file.is_symlink(), file.exists()), ((true, String::new()), true, false));
    fs::remove_file(&file).unwrap();

    another_user();
    dconf(&format!("echo '# mine' >'{}'\n{works}", file.display()));
    assert_eq!(first(), (true, String::new()));
    assert_eq!(fs::read_to_string(&file).unwrap(), "# mine\n", "somebody made it while dconf was asked");
    fs::remove_file(&file).unwrap();

    another_user();
    dconf("exit 1");
    assert_eq!((first(), file.exists()), ((false, String::new()), false));
    dconf(works);
    assert_eq!((first(), file.exists()), ((true, String::new()), false), "it has had its try");
}

/// As another test's process has, between its fork and its start.
#[test]
fn a_program_starts_while_somebody_has_its_text_open_to_write() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("says");
    program(&path, "echo \"$1\"");
    let _open = fs::File::options().write(true).open(path.with_extension("text")).unwrap();
    assert_eq!(Command::new(&path).arg("it runs").output().unwrap().stdout, b"it runs\n");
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
