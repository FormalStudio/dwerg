//! `session.autostart`: the programs that start with the desktop. They are in the standard folder that every desktop reads,
//! and not in the settings file.

use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs,
    io::{self, ErrorKind, Read as _, Write as _},
    path::{Path, PathBuf},
};

const GROUP: &str = "[Desktop Entry]";
const DELAY: &str = "X-GNOME-Autostart-Delay";
const ON: &str = "X-GNOME-Autostart-enabled";
/// In bytes. Those with a name in every language have some 20,000.
const LONGEST: u64 = 1 << 20;

/// A program that starts with the desktop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Startup {
    /// The name of its file without the ending.
    pub id: String,
    /// Its name for the user, in no language in particular.
    pub name: String,
    /// What is run.
    pub command: String,
    /// How many seconds after the desktop.
    pub delay: u32,
    /// Whether it starts. GNOME's tools turn one off like this and leave the file.
    pub on: bool,
}

/// Where these programs are written down.
#[derive(Clone, Debug)]
pub struct Startups {
    own: PathBuf,
    system: Vec<PathBuf>,
}

impl Startups {
    /// Of a user. `variable` is the environment.
    pub fn new(variable: impl Fn(&str) -> Option<OsString>) -> Option<Self> {
        let set = |name| variable(name).map(PathBuf::from).filter(|folder| folder.is_absolute());
        let own = set("XDG_CONFIG_HOME").or_else(|| Some(set("HOME")?.join(".config")))?;
        let system = variable("XDG_CONFIG_DIRS").filter(|dirs| !dirs.is_empty()).unwrap_or_else(|| "/etc/xdg".into());
        let system = std::env::split_paths(&system).filter(|folder| folder.is_absolute());
        Some(Self { own: own.join("autostart"), system: system.map(|folder| folder.join("autostart")).collect() })
    }

    /// Those the user has chosen.
    pub fn own(&self) -> io::Result<Vec<Startup>> {
        let mut found = BTreeMap::new();
        read(&self.own, &mut |id, one| drop(found.insert(id, one)))?;
        Ok(found.into_values().flatten().collect())
    }

    /// All there are, those of the system too.
    pub fn all(&self) -> Vec<Startup> {
        let mut all = BTreeMap::new();
        self.each(|id, one| drop(all.insert(id, one)));
        all.into_values().flatten().collect()
    }

    /// Tells of each file as soon as it is read, with nothing for one that starts no program. A later one stands for an
    /// earlier one of the same id. A folder that cannot be read keeps no other from its turn.
    pub fn each(&self, mut tell: impl FnMut(String, Option<Startup>)) {
        for folder in self.system.iter().rev().chain([&self.own]) {
            if let Err(error) = read(folder, &mut tell) {
                tracing::warn!("{} cannot be read: {error}", folder.display());
            }
        }
    }

    /// Has an installed app start with the desktop, by its desktop file. Returns the id.
    pub fn add_app(&self, file: &Path) -> io::Result<String> {
        let id = id(file).ok_or_else(|| io::Error::new(ErrorKind::InvalidInput, "it is no desktop file"))?;
        put(&self.file(&id), &fs::read_to_string(file)?)?;
        Ok(id)
    }

    /// Has a command start with the desktop, written as in a desktop file's `Exec`. Returns the id.
    pub fn add_command(&self, command: &str) -> io::Result<String> {
        let command = command.trim();
        if command.is_empty() || command.contains(char::is_control) {
            return Err(io::Error::new(ErrorKind::InvalidInput, "it is no command"));
        }
        let program = command.split_whitespace().next().unwrap_or_default();
        let program = program.rsplit('/').next().unwrap_or_default();
        let plain: String = program.chars().filter(|c| c.is_ascii_alphanumeric() || "-_".contains(*c)).collect();
        let plain = if plain.is_empty() { "command" } else { &plain };
        let names = std::iter::once(plain.to_owned()).chain((2..).map(|n| format!("{plain}-{n}")));
        let is_free = |id: &String| {
            let file = format!("{id}.desktop");
            [&self.own].into_iter().chain(&self.system).all(|folder| fs::symlink_metadata(folder.join(&file)).is_err())
        };
        let id = names.into_iter().find(is_free).unwrap_or_default();
        let exec = command.replace('\\', "\\\\").replace('%', "%%");
        put(&self.file(&id), &format!("{GROUP}\nType=Application\nName={program}\nExec={exec}\n"))?;
        Ok(id)
    }

    /// Turns a startup entry on or off. A system entry gets a private copy on the first change.
    pub fn set_enabled(&self, id: &str, enabled: bool) -> io::Result<()> {
        if id.contains('/') {
            return Err(ErrorKind::InvalidInput.into());
        }
        let own = self.file(id);
        let (file, before) = match fs::symlink_metadata(&own) {
            Ok(_) => (fs::canonicalize(&own)?, text(&own)?),
            Err(error) if error.kind() == ErrorKind::NotFound => {
                let mut files = self.system.iter().map(|dir| dir.join(format!("{id}.desktop")));
                let source = files.find(|path| path.exists()).ok_or(ErrorKind::NotFound)?;
                (own, text(&source)?)
            }
            Err(error) => return Err(error),
        };
        startup(id.into(), &before).ok_or(ErrorKind::NotFound)?;
        put(&file, &with_key(&before, ON, if enabled { "true" } else { "false" }))
    }

    /// Has one of the user's start so many seconds after the desktop.
    pub fn delay(&self, id: &str, seconds: u32) -> io::Result<()> {
        // In a folder of dotfiles there may be a link to it.
        let file = fs::canonicalize(self.file(id))?;
        put(&file, &with_key(&fs::read_to_string(&file)?, DELAY, &seconds.to_string()))
    }

    /// Has one of them start no more, the system's too.
    pub fn remove(&self, id: &str) -> io::Result<()> {
        let file = self.file(id);
        if self.system.iter().any(|folder| folder.join(format!("{id}.desktop")).exists()) {
            return put(&file, &format!("{GROUP}\nHidden=true\n"));
        }
        fs::remove_file(file)
    }

    fn file(&self, id: &str) -> PathBuf {
        self.own.join(format!("{id}.desktop"))
    }
}

fn id(file: &Path) -> Option<String> {
    Some(file.file_name()?.to_str()?.strip_suffix(".desktop")?.to_owned())
}

/// What the files of a folder say. Nothing for one that says that there is no such program.
fn read(folder: &Path, tell: &mut impl FnMut(String, Option<Startup>)) -> io::Result<()> {
    let files = match fs::read_dir(folder) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        files => files?,
    };
    for file in files {
        let file = file?.path();
        let Some(id) = id(&file) else { continue };
        match text(&file) {
            Ok(text) => tell(id.clone(), startup(id, &text)),
            Err(error) => tracing::warn!("{} cannot be read: {error}", file.display()),
        }
    }
    Ok(())
}

/// What a file says that is one. A pipe in its place would never end, and a device might not either.
fn text(file: &Path) -> io::Result<String> {
    let about = fs::metadata(file)?;
    if !about.is_file() || about.len() > LONGEST {
        return Err(io::Error::new(ErrorKind::InvalidData, "it is no desktop file"));
    }
    let mut text = String::new();
    fs::File::open(file)?.take(LONGEST).read_to_string(&mut text)?;
    Ok(text)
}

fn startup(id: String, text: &str) -> Option<Startup> {
    let get = |key| lines(text).find_map(|line| value(line, key));
    let is = |key| get(key).is_some_and(|value| value == "true");
    let command = get("Exec").filter(|_| !is("Hidden"))?.to_owned();
    let name = get("Name").unwrap_or(&id).to_owned();
    let delay = get(DELAY).and_then(|delay| delay.parse().ok()).unwrap_or(0);
    Some(Startup { id, name, command, delay, on: get(ON) != Some("false") })
}

/// The lines of the group that counts.
fn lines(text: &str) -> impl Iterator<Item = &str> {
    text.lines().skip_while(|line| line.trim() != GROUP).skip(1).take_while(|line| !line.starts_with('['))
}

fn value<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let (name, value) = line.split_once('=')?;
    (name.trim() == key).then(|| value.trim())
}

/// The text with another value for one key and all else as it was.
fn with_key(text: &str, key: &str, new: &str) -> String {
    let (mut after, mut inside, mut done) = (String::new(), false, false);
    let own = format!("{key}={new}\n");
    for line in text.split_inclusive('\n') {
        if inside && !done && (value(line, key).is_some() || line.starts_with('[')) {
            done = true;
            after.push_str(&own);
        }
        if line.starts_with('[') {
            inside = line.trim() == GROUP;
        }
        if !inside || value(line, key).is_none() {
            after.push_str(line);
        }
    }
    if inside && !done {
        if !after.ends_with('\n') {
            after.push('\n');
        }
        after.push_str(&own);
    }
    after
}

/// Writes a file whole or not at all.
fn put(file: &Path, text: &str) -> io::Result<()> {
    let folder = file.parent().ok_or_else(|| io::Error::other("it is in no folder"))?;
    fs::create_dir_all(folder)?;
    let mut new = tempfile::NamedTempFile::new_in(folder)?;
    new.write_all(text.as_bytes())?;
    new.persist(file)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folders() -> (tempfile::TempDir, Startups) {
        let dir = tempfile::tempdir().unwrap();
        let of = |name: &str| dir.path().join(name).into_os_string();
        let startups = Startups::new(|name| match name {
            "XDG_CONFIG_HOME" => Some(of("own")),
            "XDG_CONFIG_DIRS" => Some(of("system")),
            _ => None,
        });
        (dir, startups.unwrap())
    }

    fn ids(startups: Vec<Startup>) -> Vec<String> {
        startups.into_iter().map(|one| one.id).collect()
    }

    #[test]
    fn an_app_a_command_and_a_delay_are_files_that_other_desktops_read() {
        let (dir, startups) = folders();
        assert_eq!(startups.own().unwrap(), []);
        let app = dir.path().join("org.example.Mail.desktop");
        let text =
            "# Mail\n[Desktop Entry]\nName=Mail\nName[nl]=Post\nExec=mail %U\n\n[Desktop Action new]\nExec=mail new\n";
        fs::write(&app, text).unwrap();
        assert_eq!(startups.add_app(&app).unwrap(), "org.example.Mail");
        startups.delay("org.example.Mail", 5).unwrap();
        startups.delay("org.example.Mail", 7).unwrap();
        let written = fs::read_to_string(startups.file("org.example.Mail")).unwrap();
        assert_eq!(written, text.replace("[Desktop Action", &format!("{DELAY}=7\n[Desktop Action")));

        assert_eq!(startups.add_command("/opt/x/sync --at 50%").unwrap(), "sync");
        assert_eq!(startups.add_command("sync -v").unwrap(), "sync-2");
        assert!(startups.add_command("a\nHidden=true").is_err());
        let own = startups.own().unwrap();
        let said: Vec<_> = own.iter().map(|one| (&*one.name, &*one.command, one.delay)).collect();
        assert_eq!(said, [("Mail", "mail %U", 7), ("sync", "/opt/x/sync --at 50%%", 0), ("sync", "sync -v", 0)]);
        startups.remove("sync").unwrap();
        assert_eq!(ids(startups.own().unwrap()), ["org.example.Mail", "sync-2"]);
    }

    #[test]
    fn switching_a_system_entry_keeps_the_command_and_the_original() -> io::Result<()> {
        let (dir, startups) = folders();
        let system = dir.path().join("system/autostart/mail.desktop");
        let source = "[Desktop Entry]\nName=Mail\nExec=mail --hidden\n[Desktop Action new]\nExec=mail --compose\n";
        put(&system, source)?;
        for enabled in [false, true] {
            startups.set_enabled("mail", enabled)?;
            let entry = &startups.all()[0];
            assert_eq!(entry.on, enabled);
            assert_eq!(entry.command, "mail --hidden");
            assert_eq!(fs::read_to_string(&system)?, source);
            assert!(text(&startups.file("mail"))?.contains("Exec=mail --compose"));
        }
        startups.remove("mail")?;
        assert!(startups.set_enabled("mail", true).is_err());
        assert!(startups.set_enabled("../mail", true).is_err());
        Ok(())
    }

    #[test]
    fn the_users_file_stands_for_the_systems() {
        let (dir, startups) = folders();
        let system = dir.path().join("system/autostart");
        fs::create_dir_all(&system).unwrap();
        for name in ["a", "b", "c"] {
            fs::write(system.join(format!("{name}.desktop")), format!("[Desktop Entry]\nExec={name}\n")).unwrap();
        }
        fs::write(system.join("README"), "").unwrap();
        startups.remove("a").unwrap();
        put(&startups.file("b"), &format!("[Desktop Entry]\nExec=other\n{ON}=false\n")).unwrap();
        let all = startups.all();
        let said: Vec<_> = all.iter().map(|one| (&*one.id, &*one.command, one.on)).collect();
        assert_eq!(said, [("b", "other", false), ("c", "c", true)]);
        assert_eq!(ids(startups.own().unwrap()), ["b"]);
    }

    #[test]
    fn the_first_of_the_systems_folders_goes_before_the_others() {
        let dir = tempfile::tempdir().unwrap();
        for (folder, command) in [("one", "a"), ("two", "b")] {
            put(&dir.path().join(folder).join("autostart/x.desktop"), &format!("[Desktop Entry]\nExec={command}\n"))
                .unwrap();
        }
        let of = |name: &str| dir.path().join(name);
        let both = std::env::join_paths([of("one"), of("two")]).unwrap();
        let startups =
            Startups::new(|name| Some(if name == "XDG_CONFIG_DIRS" { both.clone() } else { of("own").into() }));
        assert_eq!(startups.unwrap().all()[0].command, "a");
    }

    #[test]
    fn what_cannot_be_read_is_passed_over() {
        let (dir, startups) = folders();
        put(&startups.file("good"), "[Desktop Entry]\nExec=good\n").unwrap();
        put(&startups.file("hidden"), "[Desktop Entry]\nExec=hidden\nHidden=true\n").unwrap();
        put(&startups.file("long"), &format!("[Desktop Entry]\nExec=long\n#{}", " ".repeat(LONGEST as usize))).unwrap();
        for (name, to) in [("zero", "/dev/zero"), ("gone", "/nowhere")] {
            std::os::unix::fs::symlink(to, startups.file(name)).unwrap();
        }
        let pipe = std::process::Command::new("mkfifo").arg(startups.file("pipe")).status().unwrap();
        assert!(pipe.success());
        // A file where the system's folder is to be.
        put(&dir.path().join("system/autostart"), "").unwrap();
        assert_eq!(ids(startups.all()), ["good"]);
    }

    #[test]
    fn a_link_to_a_file_stays_one() {
        let (dir, startups) = folders();
        let real = dir.path().join("dotfiles");
        fs::write(&real, "[Desktop Entry]\nExec=a").unwrap();
        fs::create_dir_all(&startups.own).unwrap();
        std::os::unix::fs::symlink(&real, startups.file("a")).unwrap();
        startups.delay("a", 3).unwrap();
        assert!(fs::symlink_metadata(startups.file("a")).unwrap().is_symlink());
        assert_eq!(fs::read_to_string(real).unwrap(), format!("[Desktop Entry]\nExec=a\n{DELAY}=3\n"));
    }
}
