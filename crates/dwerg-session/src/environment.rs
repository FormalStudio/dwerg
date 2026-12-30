//! What the session adds to the environment of the user's systemd, from which every program of the session gets its own,
//! and how all of it is taken back. `dbus-broker` starts its services through systemd, so the bus has none of its own.

use std::{collections::BTreeMap, ffi::OsStr, io, path::Path};

use dwerg_theme::qt::Installed;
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

/// The theme that Qt's apps take their colours and fonts from.
const QT_THEME: &str = "QT_QPA_PLATFORMTHEME";
/// Without a version Qt does not make its own theme `kde`. From 5 on that reads its file where the others look for theirs.
const KDE_VERSION: (&str, &str) = ("KDE_SESSION_VERSION", "6");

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

fn installed(plugin_path: Option<&String>) -> Installed {
    Installed::find(Path::new("/"), plugin_path.map(OsStr::new))
}

/// What Qt needs beside what the user has set, whose own choice stays.
fn for_qt(login: &Variables, manager: &Variables, installed: Installed) -> Vec<(&'static str, &'static str)> {
    let set = |name| login.get(name).or_else(|| manager.get(name)).filter(|value| !value.is_empty());
    let theirs = set(QT_THEME);
    let ours = installed.platform_theme();
    let mut all = Vec::new();
    if theirs.is_none() {
        all.push((QT_THEME, ours));
    }
    if theirs.map_or(ours, String::as_str) == "kde" && set(KDE_VERSION.0).is_none() {
        all.push(KDE_VERSION);
    }
    all
}

/// What has to be changed for the programs of the session to have what the login has.
pub fn changes(login: Variables, manager: &Variables) -> Changes {
    let installed = installed(login.get("QT_PLUGIN_PATH").or_else(|| manager.get("QT_PLUGIN_PATH")));
    let qt = for_qt(&login, manager, installed);
    let mut wanted = login;
    wanted.retain(|name, value| !KEPT.contains(&&**name) && is_valid((name, value)));
    wanted.extend(OURS.into_iter().chain(qt).map(|(name, value)| (name.to_owned(), value.to_owned())));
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
    let qt = [(QT_THEME, installed(None).platform_theme()), KDE_VERSION];
    let all = OURS.into_iter().chain(qt);
    all.map(|(name, now)| (name.to_owned(), Change { before: None, now: now.to_owned() })).collect()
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
        let of_qt = [QT_THEME, KDE_VERSION.0];
        let is_ours = |name: &str| of_qt.contains(&name) || OURS.iter().any(|(ours, _)| *ours == name);
        let names: Vec<_> = changes.keys().filter(|name| !is_ours(name)).collect();
        assert_eq!(names, ["LINES"]);
    }

    #[test]
    fn the_compositor_hears_of_its_login() {
        let login = variables(&[("XDG_SESSION_ID", "c3"), ("XDG_SEAT", "seat0"), ("XDG_VTNR", "2\nLD_PRELOAD=/x")]);
        assert_eq!(login_lines(&login), "XDG_SESSION_ID=c3\nXDG_SEAT=seat0\n");
    }

    #[test]
    fn qt_gets_the_one_theme_that_every_version_of_it_has() {
        use dwerg_theme::qt::Themes;
        let none = Themes::default();
        let ct = Themes { ct: true, plasma: false };
        let plasma = Themes { ct: false, plasma: true };
        let both = Themes { ct: true, plasma: true };
        let all = [None, Some(none), Some(ct), Some(plasma), Some(both)];
        for qt5 in all {
            for qt6 in all {
                let expected = match (qt5, qt6) {
                    (Some(five), Some(six)) if five == ct && six == ct => "qt5ct",
                    (Some(five), None) if five == ct => "qt5ct",
                    (None, Some(six)) if six == ct => "qt6ct",
                    _ => "kde",
                };
                let set = for_qt(&Variables::new(), &Variables::new(), Installed { qt5, qt6 });
                let version = (expected == "kde").then_some(KDE_VERSION);
                let wanted: Vec<_> = [(QT_THEME, expected)].into_iter().chain(version).collect();
                assert_eq!(set, wanted, "{qt5:?} {qt6:?}");
            }
        }
    }

    #[test]
    fn a_theme_for_qt_that_the_user_has_named_stays() {
        let none = Variables::new();
        let kde = Installed::default();
        let gtk = variables(&[(QT_THEME, "gtk3")]);
        assert_eq!(for_qt(&gtk, &none, kde), []);
        assert_eq!(for_qt(&none, &gtk, kde), [], "it can be from environment.d too");
        assert_eq!(for_qt(&variables(&[(QT_THEME, "kde")]), &none, kde), [KDE_VERSION]);
        assert_eq!(for_qt(&variables(&[(KDE_VERSION.0, "5")]), &none, kde), [(QT_THEME, "kde")]);
        let changes = changes(gtk.clone(), &none);
        assert_eq!(changes[QT_THEME].now, "gtk3");
    }
}
