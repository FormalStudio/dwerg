//! Default apps, in a tree of the test's own with the lists of a user, of the machine and of the distribution.
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

use std::{fs, io, path::Path};

use dwerg_services::{
    apps::Session,
    default_apps::{DefaultApps, Places, Role, of_scheme},
};
use tempfile::TempDir;

struct Tree(TempDir);

impl Tree {
    fn new() -> Self {
        let tree = Self(tempfile::tempdir().unwrap());
        for (id, rest) in [
            ("firefox", "MimeType=text/html;x-scheme-handler/http;x-scheme-handler/https;x-scheme-handler/about;"),
            ("chromium", "MimeType=text/html;application/xhtml+xml;x-scheme-handler/http;x-scheme-handler/https;"),
            ("mpv", "MimeType=audio/mpeg;audio/flac;video/mp4;video/webm;"),
            ("amberol", "MimeType=audio/mpeg;audio/flac;audio/ogg;"),
            ("editor", "MimeType=text/plain;"),
            ("files", "MimeType=inode/directory;"),
            ("foot", "Categories=System;TerminalEmulator;"),
            ("ghostty", "Categories=System;TerminalEmulator;"),
            ("agenda", "MimeType=text/calendar;x-scheme-handler/webcal;"),
        ] {
            let text = format!("[Desktop Entry]\nType=Application\nName={id}\nExec={id} %U\n{rest}\n");
            tree.put(&format!("share/applications/{id}.desktop"), &text);
        }
        tree.put("share/mime/subclasses", "application/x-shellscript text/plain\nimage/svg+xml application/xml\n");
        tree
    }

    fn path(&self, name: &str) -> std::path::PathBuf {
        self.0.path().join(name)
    }

    fn put(&self, name: &str, text: &str) {
        fs::create_dir_all(self.path(name).parent().unwrap()).unwrap();
        fs::write(self.path(name), text).unwrap();
    }

    fn text(&self, name: &str) -> String {
        fs::read_to_string(self.path(name)).unwrap()
    }

    fn read(&self) -> DefaultApps {
        let variable = |name: &str| {
            let at = |name: &str| self.path(name).display().to_string();
            Some(match name {
                "XDG_CONFIG_HOME" => at("config"),
                "XDG_CONFIG_DIRS" => at("etc"),
                "XDG_DATA_HOME" => at("home"),
                "XDG_DATA_DIRS" => at("share"),
                "XDG_CURRENT_DESKTOP" => "Dwerg:GNOME".into(),
                _ => return None,
            })
        };
        DefaultApps::read(Places::new(variable), &Session::new(variable))
    }

    fn app(&self, role: Role) -> Option<String> {
        self.read().app(role).map(|app| app.id.clone())
    }

    fn of_type(&self, kind: &str) -> Option<String> {
        self.read().app_of_type(kind).map(|app| app.id.clone())
    }
}

fn ids<'a>(apps: impl IntoIterator<Item = &'a dwerg_services::apps::App>) -> Vec<&'a str> {
    apps.into_iter().map(|app| &*app.id).collect()
}

const OWN: &str = "config/mimeapps.list";

#[test]
fn a_change_keeps_every_line_that_nobody_here_knows() {
    let tree = Tree::new();
    let text = "# my own\n[Default Applications]\nx-scheme-handler/https=firefox.desktop\nx-scheme-handler/tg=telegram.desktop\n\
                \n[Removed Associations]\ntext/html=chromium.desktop;editor.desktop;\n\n[X-Other]\nkey=value\nno pair\n";
    tree.put(OWN, text);
    assert_eq!(tree.app(Role::Web).as_deref(), Some("firefox"));
    let mut apps = tree.read();
    assert_eq!(ids(apps.candidates(Role::Web)), ["chromium", "firefox"]);
    apps.set(Role::Web, "chromium").unwrap();
    assert_eq!(apps.app(Role::Web).unwrap().id, "chromium", "without reading again");
    let wanted = "# my own\n[Default Applications]\nx-scheme-handler/https=chromium.desktop;\n\
                  x-scheme-handler/tg=telegram.desktop\napplication/xhtml+xml=chromium.desktop;\n\
                  text/html=chromium.desktop;\nx-scheme-handler/http=chromium.desktop;\n\
                  \n[Removed Associations]\ntext/html=editor.desktop;\n\n[X-Other]\nkey=value\nno pair\n";
    assert_eq!(tree.text(OWN), wanted);
    apps.reset(Role::Web).unwrap();
    let left = "# my own\n[Default Applications]\nx-scheme-handler/tg=telegram.desktop\n\
                \n[Removed Associations]\ntext/html=editor.desktop;\n\n[X-Other]\nkey=value\nno pair\n";
    assert_eq!(tree.text(OWN), left);
}

#[test]
fn the_nearest_list_with_an_app_that_is_there_wins() {
    let tree = Tree::new();
    let default = |app: &str| format!("[Default Applications]\naudio/mpeg={app}.desktop\n");
    assert_eq!(tree.app(Role::Music).as_deref(), Some("amberol"), "nobody says, and it is the first by name");
    tree.put("share/applications/mimeapps.list", &default("mpv"));
    assert_eq!(tree.app(Role::Music).as_deref(), Some("mpv"));
    tree.put("etc/gnome-mimeapps.list", &default("amberol"));
    assert_eq!(tree.app(Role::Music).as_deref(), Some("amberol"));
    tree.put(OWN, &default("gone.desktop;mpv"));
    assert_eq!(tree.app(Role::Music).as_deref(), Some("mpv"), "the first one was uninstalled");
    // A list for this desktop only wins over the general one, and so it is the one to change.
    tree.put("config/dwerg-mimeapps.list", &default("amberol"));
    let mut apps = tree.read();
    apps.set(Role::Music, "mpv").unwrap();
    assert_eq!(tree.app(Role::Music).as_deref(), Some("mpv"));
    assert_eq!(tree.text("config/dwerg-mimeapps.list"), "[Default Applications]\naudio/mpeg=mpv.desktop;\n");
    assert_eq!(tree.text(OWN), "[Default Applications]\naudio/mpeg=mpv.desktop;\naudio/flac=mpv.desktop;\n");
    assert_eq!(tree.app(Role::Video).as_deref(), Some("mpv"));
}

#[test]
fn a_default_that_does_not_open_the_type_any_more_has_the_next_one_do_it() {
    let tree = Tree::new();
    let default = "[Default Applications]\naudio/mpeg=amberol.desktop;mpv.desktop\n";
    tree.put("etc/mimeapps.list", default);
    assert_eq!(tree.app(Role::Music).as_deref(), Some("amberol"));
    tree.put(OWN, "[Removed Associations]\naudio/mpeg=amberol.desktop\n");
    assert_eq!(tree.app(Role::Music).as_deref(), Some("mpv"), "it was taken away from the type");
    // An app that never said that it opens the type, with one behind it that does.
    tree.put(OWN, "[Default Applications]\naudio/mpeg=editor.desktop;mpv.desktop\n");
    assert_eq!(tree.app(Role::Music).as_deref(), Some("mpv"));
    tree.put(
        OWN,
        "[Default Applications]\naudio/mpeg=editor.desktop\n\n[Added Associations]\naudio/mpeg=editor.desktop\n",
    );
    assert_eq!(tree.app(Role::Music).as_deref(), Some("editor"), "it was added to the type");
}

#[test]
fn a_list_says_nothing_of_an_app_that_the_user_has_in_a_folder_before_it() {
    let tree = Tree::new();
    tree.put(OWN, "[Default Applications]\naudio/mpeg=mpv.desktop\n");
    tree.put("share/applications/mimeapps.list", "[Removed Associations]\naudio/mpeg=mpv.desktop\n");
    assert_eq!(tree.app(Role::Music).as_deref(), Some("amberol"));
    let own = tree.text("share/applications/mpv.desktop");
    tree.put("home/applications/mpv.desktop", &own);
    assert_eq!(tree.app(Role::Music).as_deref(), Some("mpv"));
}

#[test]
fn every_role_has_its_apps() {
    let tree = Tree::new();
    let apps = tree.read();
    let all: Vec<_> = Role::ALL.map(|role| ids(apps.candidates(role))).into();
    let wanted: [&[&str]; 9] = [
        &["chromium", "firefox"],
        &[],
        &["agenda"],
        &["amberol", "mpv"],
        &["mpv"],
        &[],
        &["editor"],
        &["files"],
        &["foot", "ghostty"],
    ];
    assert_eq!(all, wanted);
    assert!(apps.app(Role::Mail).is_none());
}

#[test]
fn any_type_and_any_scheme_can_have_an_app() {
    let tree = Tree::new();
    let mut apps = tree.read();
    assert_eq!(tree.of_type("application/x-shellscript").as_deref(), Some("editor"), "a script is text");
    assert_eq!(tree.of_type("text/x-rust").as_deref(), Some("editor"));
    assert_eq!(ids(apps.candidates_of_type("text/html")), ["chromium", "firefox", "editor"]);
    assert!(apps.types().contains("video/webm"));
    apps.set_type(&of_scheme("Magnet"), "files").unwrap();
    assert_eq!(tree.of_type("x-scheme-handler/magnet").as_deref(), Some("files"));
    let added = "[Default Applications]\nx-scheme-handler/magnet=files.desktop;\n\n\
                 [Added Associations]\nx-scheme-handler/magnet=files.desktop;\n";
    assert_eq!(tree.text(OWN), added, "it does not say itself that it opens those");
    apps.reset_type("x-scheme-handler/magnet").unwrap();
    assert!(!tree.text(OWN).contains("[Default Applications]\nx-scheme"));
    for wrong in ["", "text", "text/", "a/b=c", "a/b\n[x]", "a/b;c/d"] {
        assert_eq!(apps.set_type(wrong, "files").unwrap_err().kind(), io::ErrorKind::InvalidInput, "{wrong:?}");
    }
    assert_eq!(apps.set_type("a/b", "nobody").unwrap_err().kind(), io::ErrorKind::NotFound);
}

#[test]
fn the_terminal_is_the_first_of_its_own_list() {
    let tree = Tree::new();
    assert_eq!(tree.app(Role::Terminal).as_deref(), Some("foot"));
    let list = "config/xdg-terminals.list";
    tree.read().set(Role::Terminal, "ghostty").unwrap();
    assert_eq!(tree.text(list), "ghostty.desktop\n");
    assert_eq!(tree.app(Role::Terminal).as_deref(), Some("ghostty"));
    tree.put(list, "# mine\n/execarg_default:xterm.desktop:-e\nkitty.desktop\nfoot.desktop:new\n");
    assert_eq!(tree.app(Role::Terminal).as_deref(), Some("foot"), "kitty is not installed");
    tree.read().set(Role::Terminal, "ghostty").unwrap();
    let wanted = "# mine\n/execarg_default:xterm.desktop:-e\nghostty.desktop\nkitty.desktop\nfoot.desktop:new\n";
    assert_eq!(tree.text(list), wanted);
    tree.read().reset(Role::Terminal).unwrap();
    assert_eq!(tree.text(list), wanted.replace("ghostty.desktop\n", ""));
}

#[test]
fn a_list_that_is_a_link_stays_one_and_one_that_can_not_be_read_is_left_alone() {
    let tree = Tree::new();
    tree.put("dotfiles/list", "[Default Applications]\n");
    fs::create_dir_all(tree.path("config")).unwrap();
    std::os::unix::fs::symlink(tree.path("dotfiles/list"), tree.path(OWN)).unwrap();
    tree.read().set(Role::Files, "files").unwrap();
    assert!(tree.path(OWN).is_symlink());
    assert_eq!(tree.text("dotfiles/list"), "[Default Applications]\ninode/directory=files.desktop;\n");
    let count = |folder: &Path| fs::read_dir(folder).unwrap().count();
    assert_eq!((count(&tree.path("dotfiles")), count(&tree.path("config"))), (1, 1), "nothing is left behind");
    fs::write(tree.path("dotfiles/list"), b"[Default Applications]\nx=\xff\n").unwrap();
    tree.read().set(Role::Files, "files").unwrap_err();
    assert_eq!(fs::read(tree.path("dotfiles/list")).unwrap(), b"[Default Applications]\nx=\xff\n");
}
