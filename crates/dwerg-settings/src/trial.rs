//! What displays have for a while, until somebody says that they can be seen. It goes back also after a power cut: a note
//! beside the settings that are kept says what there was.

use std::{
    fs::{self, File, TryLockError},
    io::{self, ErrorKind, Read, Seek, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

use toml::{Table, Value};

use crate::{
    Monitor, NotWritten, Said,
    layouts::{DISPLAYS, SomeOf, are_there, arranged, matches, tables},
    read::LARGEST,
    write::{rewrite, same, with},
};

/// The name of the note.
const NOTE: &str = "displays-before.toml";

/// Displays that have something else for a while.
#[derive(Debug)]
pub struct Trial {
    file: PathBuf,
    change: Change,
    /// Nobody else takes back what a living program has the note of.
    note: Option<(PathBuf, File)>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
struct Change {
    /// The text of the file.
    before: String,
    /// The same with the change.
    after: String,
    monitors: Vec<Monitor>,
    values: Vec<Changed>,
}

/// Something that a display has of its own.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
struct Changed {
    /// The place of the display among the monitors.
    at: usize,
    name: String,
    old: Option<Value>,
    new: Option<Value>,
}

impl Trial {
    /// Writes what some displays have of their own, as [`write_displays`](crate::write_displays) does. `kept` is the file
    /// of [`kept_file`](crate::kept_file).
    pub fn start(
        file: &Path,
        kept: Option<&Path>,
        monitors: &[Monitor],
        all: &[(usize, Vec<Said>)],
    ) -> Result<Self, NotWritten> {
        are_there(monitors, all)?;
        // Of two notes only one can be there.
        take_back(file, kept)?;
        // Without a note nobody could take it back after a crash.
        let mut note = match kept.map(|kept| kept.with_file_name(NOTE)) {
            Some(path) => {
                let note = lock(&path, true)?.ok_or_else(|| io::Error::other("another program waits for an answer"))?;
                Some((path, note))
            }
            None => None,
        };
        let path = [DISPLAYS.to_owned()];
        let change = |text: &str| {
            let mut before = Vec::new();
            let (_, after) = with(text, &path, |said| {
                let (new, was) = arranged(file, said.or_else(|| crate::read::inherited(file, DISPLAYS)), monitors, all);
                before = was;
                new
            })?;
            let new = all.iter().flat_map(|(at, values)| values.iter().map(|(name, new)| (*at, *name, new.clone())));
            let old = before.into_iter().flat_map(|(_, values)| values).map(|(_, old)| old);
            let values =
                new.zip(old).map(|((at, name, new), old)| Changed { at, name: name.into(), old, new }).collect();
            Ok((Change { before: text.into(), after: after.clone(), monitors: monitors.to_vec(), values }, after))
        };
        let result = rewrite(file, change, |change| match &mut note {
            Some((path, note)) => fill(path, note, change),
            None => Ok(()),
        });
        match result {
            Ok(change) => Ok(Self { file: file.into(), change, note }),
            Err(error) => {
                forget(note.as_ref());
                Err(error)
            }
        }
    }

    /// Whether the file still has all of it. One that cannot be read says nothing else.
    pub fn is_in(&self) -> bool {
        let Ok(text) = crate::read::read(&self.file) else { return true };
        let mut is_in = true;
        let see = |said: Option<Value>| {
            let tables = tables(said.clone());
            let of = matches(&tables, &self.change.monitors);
            is_in = self.change.values.iter().all(|value| value.is_in(of[value.at].map(|one| &tables[one])));
            said
        };
        with(&text, &[DISPLAYS.to_owned()], see).ok();
        is_in
    }

    /// Takes it back. What somebody else has changed since stays.
    pub fn undo(&self) -> Result<(), NotWritten> {
        self.change.undo(&self.file)
    }

    /// Forgets how it was before.
    pub fn end(&self) {
        forget(self.note.as_ref());
    }
}

impl Changed {
    fn is_in(&self, table: Option<&Table>) -> bool {
        self.has(table, self.new.as_ref())
    }

    /// Whether this is what a display has of its own there.
    fn has(&self, table: Option<&Table>, value: Option<&Value>) -> bool {
        match (table.and_then(|table| table.get(&self.name)), value) {
            (Some(now), Some(value)) => same(now, value),
            (now, value) => now.is_none() && value.is_none(),
        }
    }
}

impl Change {
    fn undo(&self, file: &Path) -> Result<(), NotWritten> {
        let path = [DISPLAYS.to_owned()];
        let change = |text: &str| {
            // With the text as it was, comments and the order of lines are back as well.
            if text == self.after {
                return Ok(((), self.before.clone()));
            }
            let (_, after) =
                with(text, &path, |said| arranged(file, said.clone(), &self.monitors, &self.back(said)).0)?;
            Ok(((), after))
        };
        rewrite(file, change, |_| Ok(()))
    }

    /// What goes back in a list that says something else by now.
    fn back(&self, said: Option<Value>) -> SomeOf<'_> {
        let tables = tables(said);
        let of = matches(&tables, &self.monitors);
        let is_in = |value: &Changed| value.is_in(of[value.at].map(|one| &tables[one]));
        // The rate went for another size, and is nothing to a third one.
        let was = |value: &Changed| value.has(of[value.at].map(|one| &tables[one]), value.old.as_ref());
        let has_its_size = |value: &Changed| {
            let mut of_it = self.values.iter().filter(|other| other.at == value.at && other.name == "mode");
            value.name != "rate" || value.new.is_some() || of_it.all(|mode| is_in(mode) || was(mode))
        };
        let back = self.values.iter().filter(|value| is_in(value) && has_its_size(value));
        back.map(|value| (value.at, vec![(&*value.name, value.old.clone())])).collect()
    }
}

/// Takes back what displays have since a program ended, or the machine went off, before anybody said that they can be
/// seen. `kept` is the file of [`kept_file`](crate::kept_file). It is for before the settings are read, and does not wait
/// for a program that still asks: that one takes them back itself.
pub fn take_back(file: &Path, kept: Option<&Path>) -> Result<(), NotWritten> {
    let Some(path) = kept.map(|kept| kept.with_file_name(NOTE)) else { return Ok(()) };
    let aside = |error: io::Error| {
        let aside = path.with_extension("wrong");
        tracing::warn!("{} says nothing of the displays: {error}", aside.display());
        fs::rename(&path, &aside).map_err(NotWritten::from)
    };
    let note = match open(&path) {
        Ok(Some(note)) => note,
        Ok(None) => return Ok(()),
        // It would stop every start from here on.
        Err(error) => return aside(error),
    };
    match read(&note) {
        Ok(Some(change)) => {
            change.undo(file)?;
            tracing::info!("displays that nobody said can be seen are as before");
        }
        Ok(None) => {}
        Err(error) => return aside(error),
    }
    forget(Some(&(path, note)));
    Ok(())
}

/// The note that is there, unless somebody has it.
fn open(path: &Path) -> io::Result<Option<File>> {
    match path.metadata() {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        // To read a pipe is to wait.
        Ok(is) if !is.is_file() => return Err(io::Error::other("it is no file")),
        is => {
            is?;
        }
    }
    lock(path, false)
}

/// What a note says. One that nothing was written into says nothing.
fn read(note: &File) -> io::Result<Option<Change>> {
    let mut text = String::new();
    note.take(LARGEST * 4).read_to_string(&mut text)?;
    if text.is_empty() {
        return Ok(None);
    }
    let change: Change = toml::from_str(&text).map_err(io::Error::other)?;
    if change.values.iter().any(|value| value.at >= change.monitors.len()) {
        return Err(io::Error::other("a display is none of those that were there"));
    }
    Ok(Some(change))
}

/// The note, for as long as it is held, if nobody else has it. With `makes` it is made if it is not there.
fn lock(path: &Path, makes: bool) -> io::Result<Option<File>> {
    if let Some(folder) = path.parent().filter(|_| makes) {
        fs::create_dir_all(folder)?;
    }
    loop {
        // Only the user can read it, for the text of the settings is in it.
        let note = File::options().read(true).write(true).create(makes).truncate(false).mode(0o600).open(path);
        let note = match note {
            Err(error) if error.kind() == ErrorKind::NotFound && !makes => return Ok(None),
            note => note?,
        };
        match note.try_lock() {
            Err(TryLockError::WouldBlock) => return Ok(None),
            Err(TryLockError::Error(error)) => return Err(error),
            Ok(()) => {}
        }
        // Whoever had it may have taken it away in between.
        let is_it =
            |there: fs::Metadata| note.metadata().is_ok_and(|own| (own.dev(), own.ino()) == (there.dev(), there.ino()));
        if path.metadata().is_ok_and(is_it) {
            return Ok(Some(note));
        }
    }
}

/// Writes the note, so that it is there after a power cut.
fn fill(path: &Path, note: &mut File, change: &Change) -> io::Result<()> {
    let text = toml::to_string(change).map_err(io::Error::other)?;
    note.set_len(0)?;
    note.rewind()?;
    note.write_all(text.as_bytes())?;
    note.sync_all()?;
    path.parent().map_or(Ok(()), |folder| File::open(folder)?.sync_all())
}

/// Takes a note away, also for after a power cut.
fn forget(note: Option<&(PathBuf, File)>) {
    let Some((path, note)) = note else { return };
    let folder = || path.parent().map_or(Ok(()), |folder| File::open(folder)?.sync_all());
    let empty = || note.set_len(0).and_then(|()| note.sync_all());
    if let Err(error) = fs::remove_file(path).and_then(|()| folder()).or_else(|_| empty()) {
        tracing::error!("{} is still there: {error}", path.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINE: &str = "# mine\n[[display]]\nmake = \"Dell\"\nrate = 144 # fast\nscale = 1.5\nmode = \"1920x1080\"\n";

    struct Files {
        file: PathBuf,
        kept: PathBuf,
        _folder: tempfile::TempDir,
    }

    impl Files {
        fn new() -> Self {
            let folder = tempfile::tempdir().unwrap();
            let [file, kept] = ["settings.toml", "state/last.toml"].map(|name| folder.path().join(name));
            fs::write(&file, MINE).unwrap();
            Self { file, kept, _folder: folder }
        }

        fn start(&self) -> Trial {
            let monitors = [Monitor { make: "Dell".into(), connector: "DP-1".into(), ..Monitor::default() }];
            let values = vec![("mode", Some("1280x720".into())), ("rate", None)];
            Trial::start(&self.file, Some(&self.kept), &monitors, &[(0, values)]).unwrap()
        }

        fn text(&self) -> String {
            fs::read_to_string(&self.file).unwrap()
        }

        fn change(&self, from: &str, to: &str) {
            assert!(self.text().contains(from), "{}", self.text());
            fs::write(&self.file, self.text().replace(from, to)).unwrap();
        }

        fn has_note(&self) -> bool {
            self.kept.with_file_name(NOTE).exists()
        }
    }

    #[test]
    fn it_goes_back_with_its_comments() {
        let files = Files::new();
        let trial = files.start();
        assert!(files.text().contains("1280x720") && !files.text().contains("rate"), "{}", files.text());
        trial.undo().unwrap();
        assert_eq!(files.text(), MINE);
        trial.end();
        assert!(!files.has_note());
    }

    #[test]
    fn what_somebody_else_changed_stays_and_the_rest_goes_back() {
        let files = Files::new();
        let trial = files.start();
        files.change("scale = 1.5", "scale = 2.0");
        trial.undo().unwrap();
        for said in ["mode = \"1920x1080\"", "rate = 144", "scale = 2.0", "# mine"] {
            assert!(files.text().contains(said), "{}", files.text());
        }
        trial.end();

        let files = Files::new();
        let trial = files.start();
        files.change("1280x720", "2560x1440");
        let theirs = files.text();
        trial.undo().unwrap();
        assert_eq!(files.text(), theirs, "the rate is of the size that was there");
        trial.end();

        let files = Files::new();
        let trial = files.start();
        files.change("1280x720", "1920x1080");
        trial.undo().unwrap();
        assert!(files.text().contains("rate = 144"), "{}", files.text());
    }

    #[test]
    fn each_value_goes_back_by_itself() {
        let files = Files::new();
        let monitors = [Monitor { make: "Dell".into(), connector: "DP-1".into(), ..Monitor::default() }];
        let values = vec![("mode", Some("1280x720".into())), ("rate", None), ("use", Some("mirror".into()))];
        let trial = Trial::start(&files.file, Some(&files.kept), &monitors, &[(0, values)]).unwrap();
        assert!(trial.is_in());
        files.change("mirror", "off");
        assert!(!trial.is_in());
        trial.undo().unwrap();
        for said in ["mode = \"1920x1080\"", "rate = 144", "use = \"off\""] {
            assert!(files.text().contains(said), "{}", files.text());
        }
    }

    #[test]
    fn without_a_note_nothing_is_tried() {
        let files = Files::new();
        let monitors = [Monitor { make: "Dell".into(), connector: "DP-1".into(), ..Monitor::default() }];
        let start = |mode: &str| {
            Trial::start(&files.file, Some(&files.kept), &monitors, &[(0, vec![("mode", Some(mode.into()))])])
        };
        let first = start("1280x720").unwrap();
        let text = files.text();
        assert!(start("800x600").is_err(), "the first one is not answered");
        assert_eq!(files.text(), text);
        first.end();
        drop(first);
        fs::remove_dir_all(files.kept.parent().unwrap()).unwrap();
        fs::write(files.kept.parent().unwrap(), "no folder").unwrap();
        assert!(start("800x600").is_err());
        assert_eq!(files.text(), text);
    }

    #[test]
    fn after_a_crash_the_next_start_takes_it_back() {
        let files = Files::new();
        let trial = files.start();
        take_back(&files.file, Some(&files.kept)).unwrap();
        assert!(files.text().contains("1280x720"), "somebody waits for the answer still");
        drop(trial);
        assert!(files.has_note());
        take_back(&files.file, Some(&files.kept)).unwrap();
        assert_eq!(files.text(), MINE);
        assert!(!files.has_note());

        files.start().end();
        let kept = files.text();
        take_back(&files.file, Some(&files.kept)).unwrap();
        assert_eq!(files.text(), kept, "somebody has said that it can be seen");
    }

    #[test]
    fn a_note_that_says_nothing_is_put_aside() {
        let files = Files::new();
        drop(files.start());
        let (note, text) = (files.kept.with_file_name(NOTE), files.text());
        let whole = fs::read(&note).unwrap();
        let far = String::from_utf8(whole.clone()).unwrap().replace("at = 0", "at = 7").into_bytes();
        for wrong in [&whole[..whole.len() / 2], b"\xff\xfe", &far] {
            fs::write(&note, wrong).unwrap();
            take_back(&files.file, Some(&files.kept)).unwrap();
            assert_eq!(files.text(), text);
            assert!(!files.has_note());
            assert_eq!(fs::read(note.with_extension("wrong")).unwrap(), wrong);
        }
        fs::remove_file(note.with_extension("wrong")).unwrap();
        fs::create_dir(&note).unwrap();
        take_back(&files.file, Some(&files.kept)).unwrap();
        assert!(!files.has_note());
    }
}
