//! Which app opens what: a link, a letter, a song, a folder, and any other type of file or address. That is in the lists
//! of the MIME Applications Associations Specification, which every desktop and toolkit reads, and for the terminal in the
//! list of `xdg-terminal-exec`. Only the user's own files are written, and there only the lines that change.

use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
};

use crate::apps::{App, Apps, Session, folders};

mod list;

use self::list::{ADDED, DEFAULT, List, REMOVED, put};

/// What an app can be the default for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Role {
    /// Links and pages.
    Web,
    /// Letters.
    Mail,
    /// Appointments.
    Calendar,
    /// Sound files.
    Music,
    /// Films.
    Video,
    /// Pictures.
    Photos,
    /// Plain text.
    Text,
    /// Folders.
    Files,
    /// Programs without a window.
    Terminal,
}

impl Role {
    /// All of them.
    pub const ALL: [Self; 9] = [
        Self::Web,
        Self::Mail,
        Self::Calendar,
        Self::Music,
        Self::Video,
        Self::Photos,
        Self::Text,
        Self::Files,
        Self::Terminal,
    ];

    /// What an app has to open for it. The first one says who has it.
    fn needs(self) -> &'static [&'static str] {
        match self {
            Self::Web => &["x-scheme-handler/https", "x-scheme-handler/http"],
            Self::Mail => &["x-scheme-handler/mailto"],
            Self::Calendar => &["text/calendar"],
            Self::Music => &["audio/mpeg"],
            Self::Video => &["video/mp4"],
            Self::Photos => &["image/jpeg"],
            Self::Text => &["text/plain"],
            Self::Files => &["inode/directory"],
            Self::Terminal => &[],
        }
    }

    /// What it gets as well if it opens it.
    fn takes(self, kind: &str) -> bool {
        match self {
            Self::Web => ["text/html", "application/xhtml+xml", "x-scheme-handler/about", "x-scheme-handler/unknown"]
                .contains(&kind),
            Self::Calendar => ["x-scheme-handler/webcal", "x-scheme-handler/webcals"].contains(&kind),
            Self::Music => kind.starts_with("audio/"),
            Self::Video => kind.starts_with("video/"),
            Self::Photos => kind.starts_with("image/"),
            Self::Mail | Self::Text | Self::Files | Self::Terminal => false,
        }
    }
}

/// The type that an address of this scheme has in the lists: `mailto`.
pub fn of_scheme(scheme: &str) -> String {
    format!("x-scheme-handler/{}", scheme.to_ascii_lowercase())
}

/// Where the lists are, the one that wins first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Places {
    /// The user's configuration and that of the machine.
    config: Vec<PathBuf>,
    /// The folders with desktop files.
    apps: Vec<PathBuf>,
    /// `XDG_CURRENT_DESKTOP` in small letters. Each of them can have lists that win over those of all.
    desktops: Vec<String>,
}

impl Places {
    /// Those of the environment.
    pub fn new(variable: impl Fn(&str) -> Option<String>) -> Self {
        let set = |name| variable(name).filter(|value| !value.is_empty());
        let home = set("XDG_CONFIG_HOME").or_else(|| Some(format!("{}/.config", set("HOME")?)));
        let shared = set("XDG_CONFIG_DIRS").unwrap_or_else(|| "/etc/xdg".into());
        let config = home.into_iter().map(PathBuf::from).chain(std::env::split_paths(&shared));
        let desktops = set("XDG_CURRENT_DESKTOP").unwrap_or_default().to_lowercase();
        Self {
            config: config.filter(|folder| folder.is_absolute()).collect(),
            apps: folders(&variable),
            desktops: desktops.split(':').filter(|name| !name.is_empty()).map(Into::into).collect(),
        }
    }

    fn named(&self, folder: &Path, name: &str) -> Vec<PathBuf> {
        let own = self.desktops.iter().map(|desktop| folder.join(format!("{desktop}-{name}")));
        own.chain([folder.join(name)]).collect()
    }

    fn lists(&self) -> Vec<PathBuf> {
        self.config.iter().chain(&self.apps).flat_map(|folder| self.named(folder, "mimeapps.list")).collect()
    }

    fn terminals(&self) -> Vec<PathBuf> {
        self.config.iter().flat_map(|folder| self.named(folder, "xdg-terminals.list")).collect()
    }
}

/// Which app opens what, as it was when the files were read.
#[derive(Clone, Debug, Default)]
pub struct DefaultApps {
    places: Places,
    lists: Vec<(PathBuf, List)>,
    terminals: Vec<String>,
    apps: Apps,
    /// What each type is a kind of: a program's text is text.
    parents: BTreeMap<String, Vec<String>>,
}

impl DefaultApps {
    /// Reads the lists and the apps. Files are read one by one, so this belongs on a thread that may wait.
    pub fn read(places: Places, session: &Session) -> Self {
        let apps = Apps::read(&places.apps, session);
        let mut parents = BTreeMap::<_, Vec<_>>::new();
        for folder in &places.apps {
            let file = folder.with_file_name("mime").join("subclasses");
            for (kind, parent) in
                fs::read_to_string(file).unwrap_or_default().lines().filter_map(|it| it.split_once(' '))
            {
                parents.entry(kind.to_owned()).or_default().push(parent.trim().to_owned());
            }
        }
        let mut read = Self { places, apps, parents, ..Self::default() };
        read.read_lists();
        read
    }

    fn read_lists(&mut self) {
        let text = |file: &Path| fs::read(file).map(|text| String::from_utf8_lossy(&text).into_owned());
        let list = |file: PathBuf| Some((List::read(&text(&file).ok()?), file));
        self.lists = self.places.lists().into_iter().filter_map(list).map(|(list, file)| (file, list)).collect();
        let lines = self.places.terminals().into_iter().filter_map(|file| text(&file).ok());
        self.terminals =
            lines.flat_map(|text| text.lines().filter_map(terminal).map(Into::into).collect::<Vec<_>>()).collect();
    }

    /// The type and what it is a kind of, the nearest first.
    fn kinds<'a>(&'a self, kind: &'a str) -> Vec<&'a str> {
        let mut all = vec![kind];
        let mut at = 0;
        while let Some(kind) = all.get(at) {
            let parents = self.parents.get(*kind).into_iter().flatten().map(String::as_str);
            let is_text = kind.starts_with("text/").then_some("text/plain");
            for parent in parents.chain(is_text) {
                if !all.contains(&parent) {
                    all.push(parent);
                }
            }
            at += 1;
        }
        all
    }

    /// Whether what a list adds and removes counts for an app: not for one that is in a folder before that of the list.
    fn reaches(&self, list: &Path, app: &App) -> bool {
        let folders = &self.places.apps;
        let at = folders.iter().position(|folder| list.parent() == Some(&**folder)).unwrap_or(0);
        folders[at..].iter().any(|folder| app.file.starts_with(folder))
    }

    /// The apps for exactly this type, those that were added to it by hand first.
    fn associated(&self, kind: &str) -> Vec<&App> {
        let (mut found, mut removed) = (Vec::<&App>::new(), BTreeSet::<&str>::new());
        for (file, list) in &self.lists {
            let of =
                |group| list.of(group, kind).filter_map(|id| self.apps.get(id)).filter(|app| self.reaches(file, app));
            found.extend(of(ADDED).filter(|app| !removed.contains(&*app.id)));
            // What a list takes away counts for the lists behind it.
            removed.extend(of(REMOVED).map(|app| &*app.id));
        }
        let mut claim: Vec<_> = self
            .apps
            .iter()
            .filter(|app| app.types.iter().any(|it| it == kind) && !removed.contains(&*app.id))
            .collect();
        claim.sort_by_key(|app| app.name.to_lowercase());
        found.extend(claim);
        let mut seen = BTreeSet::new();
        found.retain(|app| seen.insert(&app.id));
        found
    }

    /// The apps that open files of a type, or addresses of a scheme ([`of_scheme`]).
    pub fn candidates_of_type(&self, kind: &str) -> Vec<&App> {
        let mut seen = BTreeSet::new();
        let all = self.kinds(kind).into_iter().flat_map(|kind| self.associated(kind));
        all.filter(|app| seen.insert(&app.id)).collect()
    }

    /// The app that opens it when nobody says with what.
    pub fn app_of_type(&self, kind: &str) -> Option<&App> {
        self.kinds(kind).into_iter().find_map(|kind| {
            let mut wanted = self.lists.iter().flat_map(|(_, list)| list.of(DEFAULT, kind));
            let there = self.associated(kind);
            // One that is no longer installed, or no longer opens the type, has the next one do it.
            wanted.find_map(|id| there.iter().find(|app| app.id == id)).or(there.first()).copied()
        })
    }

    /// The installed desktop files, including programs that only open files.
    pub fn installed(&self) -> impl Iterator<Item = &App> {
        self.apps.iter()
    }

    /// Whether resetting this type can take back a choice in the user's configuration.
    pub fn chosen(&self, kind: &str) -> bool {
        let own = self.own_lists();
        self.lists.iter().any(|(file, list)| own.contains(file) && list.of(DEFAULT, kind).next().is_some())
    }

    /// Every type that an app opens or a list has something about.
    pub fn types(&self) -> BTreeSet<&str> {
        let of_apps = self.apps.iter().flat_map(|app| &app.types).map(String::as_str);
        of_apps.chain(self.lists.iter().flat_map(|(_, list)| list.types())).collect()
    }

    /// The app that has a role.
    pub fn app(&self, role: Role) -> Option<&App> {
        match role.needs() {
            [kind, ..] => self.app_of_type(kind),
            [] => {
                let wanted = self.terminals.iter().find_map(|id| self.apps.get(id));
                wanted.or_else(|| self.candidates(role).into_iter().next())
            }
        }
    }

    /// The apps that can have it, by their names.
    pub fn candidates(&self, role: Role) -> Vec<&App> {
        let mut all: Vec<_> = match role.needs() {
            // A type that is a kind of another one is no reason here: an editor of text is no calendar.
            [kind, ..] => self.associated(kind),
            [] => self.apps.iter().filter(|app| app.categories.iter().any(|it| it == "TerminalEmulator")).collect(),
        };
        all.sort_by_key(|app| app.name.to_lowercase());
        all
    }

    /// Gives a role to an app, with all of its kind that the app opens.
    pub fn set(&mut self, role: Role, id: &str) -> io::Result<()> {
        if role.needs().is_empty() {
            return self.set_terminal(Some(id));
        }
        let app = self.apps.get(id).ok_or(io::ErrorKind::NotFound)?;
        let more = app.types.iter().map(String::as_str).filter(|kind| role.takes(kind));
        let kinds: BTreeSet<_> = role.needs().iter().copied().chain(more).map(str::to_owned).collect();
        self.write(&kinds, Some(id))
    }

    /// Has an app open files of a type, or addresses of a scheme.
    pub fn set_type(&mut self, kind: &str, id: &str) -> io::Result<()> {
        let is_type = kind.split_once('/').is_some_and(|(a, b)| !a.is_empty() && !b.is_empty());
        if !is_type || kind.contains(|sign: char| sign.is_whitespace() || sign.is_control() || "=;[]#".contains(sign)) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "it is no type"));
        }
        self.apps.get(id).ok_or(io::ErrorKind::NotFound)?;
        self.write(&BTreeSet::from([kind.to_owned()]), Some(id))
    }

    /// Takes back what the user has chosen for a role, so that it is what the machine and the apps say.
    pub fn reset(&mut self, role: Role) -> io::Result<()> {
        if role.needs().is_empty() {
            return self.set_terminal(None);
        }
        let own = self.own_lists();
        let of_role = |kind: &&str| role.needs().contains(kind) || role.takes(kind);
        let kinds = self.lists.iter().filter(|(file, _)| own.contains(file)).flat_map(|(_, list)| list.types());
        let kinds = kinds.filter(of_role).map(str::to_owned).collect();
        self.write(&kinds, None)
    }

    /// The same for a type.
    pub fn reset_type(&mut self, kind: &str) -> io::Result<()> {
        self.write(&BTreeSet::from([kind.to_owned()]), None)
    }

    /// The user's own lists. The last one is for all desktops.
    fn own_lists(&self) -> Vec<PathBuf> {
        self.places.config.first().map(|folder| self.places.named(folder, "mimeapps.list")).unwrap_or_default()
    }

    fn write(&mut self, kinds: &BTreeSet<String>, id: Option<&str>) -> io::Result<()> {
        let own = self.own_lists();
        let Some(general) = own.last() else { return Err(io::Error::other("there is no home folder")) };
        for file in &own {
            let is_general = file == general;
            let there = self.lists.iter().find(|(there, _)| there == file).map(|(_, list)| list);
            let has = |kind: &str| there.is_some_and(|list| list.of(DEFAULT, kind).next().is_some());
            // One for this desktop only is changed where it would win over the other one.
            let of_file = |kind: &&String| is_general || has(kind);
            if !kinds.iter().any(|kind| of_file(&kind)) || !is_general && there.is_none() {
                continue;
            }
            let before = text_of(file)?;
            let mut text = before.clone();
            for kind in kinds.iter().filter(of_file) {
                text = put(&text, DEFAULT, kind, id.map(|id| vec![id.to_owned()]).unwrap_or_default());
                let Some(id) = id else { continue };
                let others = |group| -> Vec<String> {
                    List::read(&text).of(group, kind).filter(|other| *other != id).map(Into::into).collect()
                };
                let (removed, mut added) = (others(REMOVED), others(ADDED));
                text = put(&text, REMOVED, kind, removed);
                // Some programs only take a default that is among the apps for the type.
                if is_general && self.apps.get(id).is_some_and(|app| !app.types.contains(kind)) {
                    added.insert(0, id.to_owned());
                    text = put(&text, ADDED, kind, added);
                }
            }
            if text != before {
                write_whole(file, &text)?;
            }
        }
        self.read_lists();
        Ok(())
    }

    fn set_terminal(&mut self, id: Option<&str>) -> io::Result<()> {
        if let Some(id) = id {
            self.apps.get(id).ok_or(io::ErrorKind::NotFound)?;
        }
        let own = self.places.config.first().map(|folder| self.places.named(folder, "xdg-terminals.list"));
        let own = own.unwrap_or_default();
        // The first one there is wins, and is the one to change.
        let Some(file) = own.iter().find(|file| file.exists()).or(own.last()) else {
            return Err(io::Error::other("there is no home folder"));
        };
        let before = text_of(file)?;
        let chosen = self.terminals.first().filter(|_| id.is_none());
        let is_out = |line: &str| terminal(line).is_some_and(|it| Some(it) == id || Some(it) == chosen.map(|it| &**it));
        let mut lines: Vec<_> = before.lines().filter(|line| !is_out(line)).map(str::to_owned).collect();
        if let Some(id) = id {
            let first = lines.iter().position(|line| terminal(line).is_some()).unwrap_or(lines.len());
            lines.insert(first, format!("{id}.desktop"));
        }
        let text: String = lines.into_iter().map(|line| line + "\n").collect();
        if text != before {
            write_whole(file, &text)?;
        }
        self.read_lists();
        Ok(())
    }
}

/// The app that a line of the terminals' list names. It can have an action behind it, and other lines are orders.
fn terminal(line: &str) -> Option<&str> {
    let line = line.trim();
    let line = line.strip_prefix('+').unwrap_or(line);
    let (id, rest) = line.split_once(".desktop")?;
    let is_app = !id.is_empty() && !id.starts_with(['#', '-', '/']) && (rest.is_empty() || rest.starts_with(':'));
    is_app.then_some(id)
}

/// Nothing is in a file that is not there. One that can not be read is not written over.
fn text_of(file: &Path) -> io::Result<String> {
    match fs::read_to_string(file) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        text => text,
    }
}

/// Writes a file whole or not at all, where it is when it is a link: those who keep their files elsewhere go on doing so.
fn write_whole(file: &Path, text: &str) -> io::Result<()> {
    let file = fs::canonicalize(file).unwrap_or_else(|_| file.to_owned());
    file.parent().map_or(Ok(()), fs::create_dir_all)?;
    let mut name = OsString::from(".");
    name.push(file.file_name().unwrap_or_default());
    name.push(format!(".{}", std::process::id()));
    let new = file.with_file_name(name);
    let written = fs::write(&new, text).and_then(|()| fs::rename(&new, &file));
    if written.is_err() {
        fs::remove_file(&new).ok();
    }
    written
}
