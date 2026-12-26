//! What the session adds to the environment of the user's systemd, from which every program of the session gets its own,
//! and how all of it is taken back. `dbus-broker` starts its services through systemd, so the bus has none of its own.

use std::{collections::BTreeMap, io, path::Path};

use serde::{Deserialize, Serialize};

/// The compositor's socket. No other compositor calls its own like this, so a program that has the name in its
/// environment was started for this session.
pub const DISPLAY: &str = "wayland-dwerg";

/// What only the login and the compositor may know: the seat, and what is of one process.
const KEPT: [&str; 13] = [
    "INVOCATION_ID",
    "JOURNAL_STREAM",
    "LISTEN_FDS",
    "LISTEN_FDNAMES",
    "LISTEN_PID",
    "NOTIFY_SOCKET",
    "OLDPWD",
    "PWD",
    "SHLVL",
    "XDG_SEAT",
    "XDG_SESSION_ID",
    "XDG_VTNR",
    "_",
];

/// What the compositor's unit gets beside the environment of everybody, from a file.
const LOGIN: [&str; 3] = ["XDG_SESSION_ID", "XDG_SEAT", "XDG_VTNR"];

const OURS: [(&str, &str); 7] = [
    ("WAYLAND_DISPLAY", DISPLAY),
    ("XDG_CURRENT_DESKTOP", "Dwerg"),
    ("XDG_SESSION_DESKTOP", "dwerg"),
    ("XDG_SESSION_TYPE", "wayland"),
    // Chromium and Electron keep passwords in the keyring only on a desktop they know. For this they look at the old name
    // of GNOME's session when they do not know the desktop.
    ("GNOME_DESKTOP_SESSION_ID", "this-is-deprecated"),
    // Read only by the libraries of the package dwerg-clearstem.
    ("CLEARSTEM_MODE", "oled"),
    ("CLEARSTEM_DARKEN", "1"),
];

pub type Variables = BTreeMap<String, String>;

/// A variable as this session set it.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    before: Option<String>,
    now: String,
}

pub type Changes = BTreeMap<String, Change>;

/// Whether systemd takes it. It refuses all of them for a single one that it does not, as a function exported by bash is.
fn is_valid((name, value): (&str, &str)) -> bool {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let named = name.chars().all(word) && name.starts_with(|c: char| !c.is_ascii_digit());
    named && !value.chars().any(|c| c.is_control() && !matches!(c, '\t' | '\n'))
}

/// What has to be changed for the programs of the session to have what the login has.
pub fn changes(login: Variables, manager: &Variables) -> Changes {
    let mut wanted = login;
    wanted.retain(|name, value| !KEPT.contains(&&**name) && is_valid((name, value)));
    wanted.extend(OURS.map(|(name, value)| (name.to_owned(), value.to_owned())));
    let differs = |(name, now): (String, String)| {
        let before = manager.get(&name).cloned();
        (before.as_ref() != Some(&now)).then_some((name, Change { before, now }))
    };
    wanted.into_iter().filter_map(differs).collect()
}

/// Adds the display for X11 apps, which is known once the compositor runs.
pub fn add_x11(changes: &mut Changes, display: &str, manager: &Variables) {
    let before = match changes.remove("DISPLAY") {
        Some(change) => change.before,
        None => manager.get("DISPLAY").cloned(),
    };
    changes.insert("DISPLAY".into(), Change { before, now: display.into() });
}

/// Those of the session itself, for when what it wrote down is lost.
pub fn ours() -> Changes {
    OURS.map(|(name, now)| (name.to_owned(), Change { before: None, now: now.to_owned() })).into()
}

/// The new values, as `NAME=value`.
pub fn assignments(changes: &Changes) -> Vec<String> {
    changes.iter().map(|(name, change)| format!("{name}={}", change.now)).collect()
}

/// What takes the changes back: the names to remove, and what to set again. A variable that somebody has changed since
/// then is not ours any more.
pub fn undo(changes: Changes, manager: &Variables) -> (Vec<String>, Vec<String>) {
    let (mut unset, mut set) = (Vec::new(), Vec::new());
    for (name, change) in changes {
        if manager.get(&name) != Some(&change.now) {
            continue;
        }
        match change.before {
            Some(before) => set.push(format!("{name}={before}")),
            None => unset.push(name),
        }
    }
    (unset, set)
}

pub fn parse(assignments: Vec<String>) -> Variables {
    let pairs = assignments.iter().filter_map(|one| one.split_once('='));
    pairs.map(|(name, value)| (name.to_owned(), value.to_owned())).collect()
}

/// The lines for the compositor's unit. The file has a syntax for quotes that none of these needs.
pub fn login_lines(login: &Variables) -> String {
    let plain = |value: &&String| value.chars().all(|c| c.is_ascii_alphanumeric() || "-_".contains(c));
    let line = |name| Some(format!("{name}={}\n", login.get(name).filter(plain)?));
    LOGIN.into_iter().filter_map(line).collect()
}

/// Writes a file whole or not at all.
pub fn write(path: &Path, text: impl AsRef<[u8]>) -> io::Result<()> {
    let new = path.with_extension("new");
    std::fs::write(&new, text)?;
    std::fs::rename(new, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn variables(all: &[(&str, &str)]) -> Variables {
        all.iter().map(|(name, value)| ((*name).to_owned(), (*value).to_owned())).collect()
    }

    /// The manager's environment after these assignments, as systemd does it.
    fn after(mut manager: Variables, unset: &[String], set: Vec<String>) -> Variables {
        manager.retain(|name, _| !unset.contains(name));
        manager.extend(parse(set));
        manager
    }

    #[test]
    fn what_was_there_before_is_there_again_and_nothing_else() {
        let before =
            variables(&[("PATH", "/usr/bin"), ("XDG_CURRENT_DESKTOP", "GNOME"), ("SSH_AUTH_SOCK", "/run/ssh")]);
        let login = variables(&[("PATH", "/home/a/bin:/usr/bin"), ("EDITOR", "vi=m"), ("DISPLAY", ":0")]);
        let mut changes = changes(login, &before);
        let during = after(before.clone(), &[], assignments(&changes));
        add_x11(&mut changes, ":1", &during);
        let during = after(during, &[], assignments(&changes));
        assert_eq!(during["DISPLAY"], ":1");
        assert_eq!(during["PATH"], "/home/a/bin:/usr/bin");
        assert_eq!((&*during["EDITOR"], &*during["WAYLAND_DISPLAY"]), ("vi=m", DISPLAY));
        assert_eq!(during["SSH_AUTH_SOCK"], "/run/ssh", "it is not the login's");
        let (unset, set) = undo(changes, &during);
        assert_eq!(after(during, &unset, set), before);
    }

    #[test]
    fn what_the_next_session_has_set_already_is_left_to_it() {
        let changes = changes(variables(&[("LANG", "nl")]), &Variables::new());
        let mut next = after(Variables::new(), &[], assignments(&changes));
        next.extend(variables(&[("XDG_CURRENT_DESKTOP", "GNOME"), ("WAYLAND_DISPLAY", "wayland-0")]));
        let (unset, set) = undo(changes, &next);
        let left = after(next, &unset, set);
        assert_eq!(left, variables(&[("XDG_CURRENT_DESKTOP", "GNOME"), ("WAYLAND_DISPLAY", "wayland-0")]));
    }

    #[test]
    fn one_that_systemd_refuses_does_not_keep_the_others_out() {
        let login = [
            ("BASH_FUNC_ll%%", "() { ls; }"),
            ("1A", ""),
            ("BELL", "\u{7}"),
            ("XDG_SESSION_ID", "3"),
            ("NOTIFY_SOCKET", "/run/a"),
            ("LINES", "a\nb"),
        ];
        let changes = changes(variables(&login), &Variables::new());
        let names: Vec<_> = changes.keys().filter(|name| !OURS.iter().any(|(ours, _)| ours == name)).collect();
        assert_eq!(names, ["LINES"]);
    }

    #[test]
    fn the_compositor_hears_of_its_login() {
        let login = variables(&[("XDG_SESSION_ID", "c3"), ("XDG_SEAT", "seat0"), ("XDG_VTNR", "2\nLD_PRELOAD=/x")]);
        assert_eq!(login_lines(&login), "XDG_SESSION_ID=c3\nXDG_SEAT=seat0\n");
    }
}
