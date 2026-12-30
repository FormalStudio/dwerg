//! The installed apps: which there are, which of them a window belongs to, and how one is started.

mod entry;
mod launch;
mod watch;

use std::{
    collections::{BTreeMap, HashSet},
    fs::File,
    io::{self, Read},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

use rustix::fs::OFlags;

use crate::games;

pub(crate) use entry::groups;
pub use entry::{Action, App, NEW_WINDOW, Session};
pub(crate) use launch::X11_DISPLAY;
pub use launch::{Start, start};
pub use watch::Watch;

/// The folders with desktop files, the one that wins first.
pub fn folders(variable: impl Fn(&str) -> Option<String>) -> Vec<PathBuf> {
    data_folders("applications", variable)
}

/// The folders with data of this kind, by the XDG Base Directory Specification.
pub(crate) fn data_folders(kind: &str, variable: impl Fn(&str) -> Option<String>) -> Vec<PathBuf> {
    let set = |name| variable(name).filter(|value| !value.is_empty());
    let home = set("XDG_DATA_HOME").or_else(|| set("HOME").map(|home| format!("{home}/.local/share")));
    let shared = set("XDG_DATA_DIRS").unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    let all = home.into_iter().map(PathBuf::from).chain(std::env::split_paths(&shared));
    let mut seen = HashSet::new();
    all.filter(|folder| folder.is_absolute())
        .map(|folder| folder.join(kind))
        .filter(|f| seen.insert(f.clone()))
        .collect()
}

/// All of them by id.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Apps(BTreeMap<String, App>);

impl Apps {
    /// Reads the folders. Files are read one by one, so this belongs on a thread that may wait.
    pub fn read(folders: &[PathBuf], session: &Session) -> Self {
        let mut apps = BTreeMap::new();
        let mut seen = HashSet::new();
        for folder in folders {
            for (id, file) in files(folder, "") {
                // One that says that it is hidden also hides those behind it.
                if !seen.insert(id.clone()) {
                    continue;
                }
                match text(&file) {
                    Ok(text) => {
                        let app = App::read(&id, &file, &text, session);
                        apps.extend(app.map(|app| (id, app)));
                    }
                    Err(error) => tracing::warn!("{}: {error}", file.display()),
                }
            }
        }
        Self(apps)
    }

    /// The app of this id.
    pub fn get(&self, id: &str) -> Option<&App> {
        self.0.get(id)
    }

    /// All of them, by id.
    pub fn iter(&self) -> impl Iterator<Item = &App> {
        self.0.values()
    }

    /// Has these games among the apps, and no longer those that it had. A game that a desktop file starts is that app already.
    pub fn set_games(&mut self, games: &[App]) {
        self.0.retain(|_, app| !app.game);
        let there: HashSet<_> = self.iter().filter_map(|app| games::started_by(&app.exec)).collect();
        for game in games.iter().filter(|game| !there.contains(&game.id)) {
            self.0.entry(game.id.clone()).or_insert_with(|| game.clone());
        }
    }

    /// The app a window with this `app_id` belongs to.
    ///
    /// An app should use its id there. Many use the class they had on X11, the name of their program or only the end of
    /// their id, so those are tried after it, the surest first.
    pub fn of_window(&self, app_id: &str) -> Option<&App> {
        if app_id.is_empty() {
            return None;
        }
        if let Some(app) = self.get(app_id) {
            return Some(app);
        }
        let wanted = app_id.to_lowercase();
        let end = |id: &str| id.rsplit('.').next().unwrap_or_default().to_lowercase();
        let program = |app: &App| {
            let name = app.exec.first().and_then(|program| Path::new(program).file_name());
            name.map(|name| name.to_string_lossy().to_lowercase())
        };
        let game = app_id.strip_prefix("steam_app_").map(|game| format!("steam://rungameid/{game}"));
        let tiers: [&dyn Fn(&App) -> bool; 7] = [
            &|app| app.id.to_lowercase() == wanted,
            &|app| app.class == app_id,
            &|app| app.class.to_lowercase() == wanted,
            &|app| end(&app.id) == wanted,
            &|app| app.id.to_lowercase() == end(app_id),
            &|app| game.as_ref().is_some_and(|game| app.exec.contains(game)),
            &|app| program(app).is_some_and(|program| program == wanted && !RUNNERS.contains(&&*program)),
        ];
        // Of two that fit alike, the one that the user can start is meant.
        let find = |fits: &dyn Fn(&App) -> bool| self.iter().filter(|app| fits(app)).max_by_key(|app| app.shown);
        tiers.into_iter().find_map(find)
    }
}

/// Programs that run others, so their name says nothing about the app.
const RUNNERS: [&str; 9] = ["sh", "bash", "env", "python", "python3", "node", "java", "flatpak", "steam"];

/// More than any desktop file has.
const MOST: u64 = 1 << 20;

/// The text of a desktop file.
pub(crate) fn text(file: &Path) -> io::Result<String> {
    // To open a pipe would wait for somebody who writes into it.
    let file = File::options().read(true).custom_flags(OFlags::NONBLOCK.bits() as i32).open(file)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("it is no regular file"));
    }
    let mut text = Vec::new();
    if file.take(MOST + 1).read_to_end(&mut text)? as u64 > MOST {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    Ok(String::from_utf8_lossy(&text).into_owned())
}

/// The desktop files of a folder with their ids, in which a folder below is a part of the name.
fn files(folder: &Path, prefix: &str) -> Vec<(String, PathBuf)> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let (path, name) = (entry.path(), entry.file_name());
        let Some(name) = name.to_str() else { continue };
        if let Some(id) = name.strip_suffix(".desktop") {
            found.push((format!("{prefix}{id}"), path));
        } else if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            found.extend(files(&path, &format!("{prefix}{name}-")));
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use rustix::fs::{CWD, FileType, Mode, mknodat};

    use super::*;

    fn apps(all: &[(&str, &str, &str)]) -> Apps {
        let app = |(id, class, exec): &(&str, &str, &str)| App {
            id: (*id).into(),
            class: (*class).into(),
            exec: exec.split(' ').map(Into::into).collect(),
            shown: true,
            ..App::default()
        };
        Apps(all.iter().map(|one| (one.0.to_owned(), app(one))).collect())
    }

    #[test]
    fn a_window_finds_its_app_by_the_surest_sign() {
        let mut apps = apps(&[
            ("org.example.Files", "", "files"),
            ("org.example.Web", "web-browser", "/usr/bin/browser %U"),
            ("com.example.Chat", "", "flatpak run com.example.Chat"),
            ("painter", "Painter-2.0", "/opt/painter/bin/painter-bin"),
            ("Race", "", "steam steam://rungameid/77"),
            ("script", "", "python3 /opt/script.py"),
        ]);
        for (app_id, found) in [
            ("org.example.Files", Some("org.example.Files")),
            ("ORG.example.files", Some("org.example.Files")),
            ("Web-Browser", Some("org.example.Web")),
            ("chat", Some("com.example.Chat")),
            ("org.painter.Painter", Some("painter")),
            ("painter-bin", Some("painter")),
            ("steam_app_77", Some("Race")),
            ("steam_app_7", None),
            ("python3", None),
            ("flatpak", None),
            ("", None),
        ] {
            assert_eq!(apps.of_window(app_id).map(|app| app.id.as_str()), found, "{app_id}");
        }
        // A second file for the same program, as many have for a file type they open.
        let mut twin = apps.0["org.example.Web"].clone();
        (twin.id, twin.shown) = ("zz".into(), false);
        apps.0.insert("zz".into(), twin);
        assert_eq!(apps.of_window("web-browser").unwrap().id, "org.example.Web");
    }

    #[test]
    fn the_users_folder_wins_and_can_hide_an_app() {
        let dir = std::env::temp_dir().join(format!("dwerg-apps-{}", std::process::id()));
        let [own, shared] = ["own", "shared"].map(|name| dir.join(name).join("applications"));
        let write = |file: PathBuf, rest: &str| {
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, format!("[Desktop Entry]\nType=Application\nExec=x\n{rest}")).unwrap();
        };
        write(shared.join("a.desktop"), "Name=Shared");
        write(shared.join("b.desktop"), "Name=Shared");
        write(shared.join("kde/c.desktop"), "Name=Below");
        write(own.join("a.desktop"), "Name=Own");
        write(own.join("b.desktop"), "Name=Own\nHidden=true");
        write(own.join("d.desktop"), &format!("Name=Endless\n#{}", "x".repeat(MOST as usize)));
        mknodat(CWD, own.join("pipe.desktop"), FileType::Fifo, Mode::RUSR, 0).unwrap();
        let variable = |name: &str| match name {
            "XDG_DATA_HOME" => Some(dir.join("own").display().to_string()),
            "XDG_DATA_DIRS" => Some(format!("{0}:{0}:relative", dir.join("shared").display())),
            _ => None,
        };
        let folders = folders(variable);
        let apps = Apps::read(&folders, &Session::default());
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(folders, [own, shared]);
        let names: Vec<_> = apps.iter().map(|app| (app.id.as_str(), app.name.as_str())).collect();
        assert_eq!(names, [("a", "Own"), ("kde-c", "Below")]);
    }
}
