//! Changes one key of the user's file.

use std::{
    fs::{self, File, Metadata, TryLockError},
    hash::{DefaultHasher, Hasher},
    io::{self, ErrorKind, Write},
    os::unix::fs::{MetadataExt, fchown},
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

use rustix::{
    fs::{Access, CWD, RenameFlags, access, renameat_with},
    io::Errno,
};
use tempfile::TempPath;
use toml::{Table, Value};

use crate::{
    Origin, check, edit, get,
    read::{LARGEST, Unread, read},
    record,
    watch::GONE,
};

/// How long the old file is there after the new one took its place, for a program that had it open already.
const LINGER: Duration = Duration::from_millis(10);

/// Why a value was not written.
#[derive(Debug, thiserror::Error)]
pub enum NotWritten {
    /// The file can not be read or replaced.
    #[error("{0}")]
    File(#[from] io::Error),
    /// The user, or what makes the file, does not want it to change.
    #[error("{} is read-only, so another program may make it", .0.display())]
    ReadOnly(PathBuf),
    /// The file has a mistake, which only the user can put right.
    #[error("{0}")]
    Mistake(String),
    /// The key is none, or this is no value for it.
    #[error("{0}")]
    Wrong(String),
}

impl From<Unread> for NotWritten {
    fn from(unread: Unread) -> Self {
        if unread.line.is_some() {
            Self::Mistake(check::Mistake::from(unread).to_string())
        } else {
            Self::File(unread.error)
        }
    }
}

/// Changes one key of the user's file and nothing else in it, and returns what the file says of that key then.
///
/// `change` gets what the file says now, or nothing, and returns what it has to say. With nothing the key goes from the
/// file, and the default is back. A wrong value counts as nothing and is replaced; what is wrong elsewhere stays, and
/// a key under something that is no table is refused. The key is written as in the file:
/// `apps."org.example.Notes".game`.
///
/// Who else writes with this function waits, and if a program that does not wait writes in between, `change` is asked
/// again with what is there then. This reads and writes a disk, so it is not for a thread that draws.
pub fn write(
    file: &Path,
    key: &str,
    mut change: impl FnMut(Option<Value>) -> Option<Value>,
) -> Result<Option<Value>, NotWritten> {
    let path = record::path(key).ok_or_else(|| NotWritten::Wrong(format!("{key} is no key")))?;
    rewrite(
        file,
        |text| with(text, &path, |local| change(local.or_else(|| crate::read::inherited(file, key)))),
        |_| Ok(()),
    )
}

/// The same for the whole text. `change` returns the answer and the new text. `about` gets the answer right before that
/// takes the place of the old one, and may say no. That can still fail, and then both are asked again.
pub(crate) fn rewrite<T>(
    file: &Path,
    mut change: impl FnMut(&str) -> Result<(T, String), NotWritten>,
    mut about: impl FnMut(&T) -> io::Result<()>,
) -> Result<T, NotWritten> {
    let file = target(file)?;
    let folder = file.parent().ok_or_else(|| io::Error::other("it is in no folder"))?;
    fs::create_dir_all(folder)?;
    // The file is another one after each change, so the lock is on what it is in.
    let folder = File::open(folder)?;
    folder.lock()?;
    let mut was = false;
    loop {
        let before = settled(&file, was)?;
        was |= before.is_some();
        let text = before.as_deref().unwrap_or_default();
        let (value, new) = change(text)?;
        if new == text {
            return Ok(value);
        }
        if new.len() as u64 > LARGEST {
            return Err(io::Error::other("the file would be too large to be read").into());
        }
        if before.is_some() && is_locked(&file)? {
            return Err(NotWritten::ReadOnly(file));
        }
        about(&value)?;
        if replace(&file, &new, before.as_deref())? {
            // It has the new text, whatever becomes of that in a power cut.
            if let Err(error) = folder.sync_all() {
                tracing::warn!("{} may be lost in a power cut: {error}", file.display());
            }
            return Ok(value);
        }
    }
}

/// Has the user's file say this of an app, by its id, or nothing: one key of its table, like `all-keys`.
pub fn write_app(file: &Path, id: &str, key: &str, value: Option<Value>) -> Result<(), NotWritten> {
    let key = record::key(&["apps", id, key].map(ToOwned::to_owned));
    write(file, &key, |_| value.clone()).map(drop)
}

/// Makes the user's file, with nothing in it, unless it is there. It is for who opens it in an editor. This reads and
/// writes a disk.
pub fn make(file: &Path) -> io::Result<()> {
    let file = target(file)?;
    let folder = file.parent().ok_or_else(|| io::Error::other("it is in no folder"))?;
    fs::create_dir_all(folder)?;
    let folder = File::open(folder)?;
    folder.lock()?;
    match File::create_new(&file) {
        Err(error) if error.kind() == ErrorKind::AlreadyExists => Ok(()),
        made => made.and_then(|_| folder.sync_all()),
    }
}

/// Makes the user's file with this text, and says whether it did: not where a file or a link is by then. This reads and
/// writes a disk.
pub fn write_new(file: &Path, text: &str) -> io::Result<bool> {
    let folder = file.parent().ok_or_else(|| io::Error::other("it is in no folder"))?;
    fs::create_dir_all(folder)?;
    let folder = File::open(folder)?;
    folder.lock()?;
    let is_ours = replace(file, text, None)?;
    folder.sync_all()?;
    Ok(is_ours)
}

/// Whether [`write`](fn@write) would say that the file is [read-only](NotWritten::ReadOnly). This reads a disk.
pub fn is_read_only(file: &Path) -> bool {
    target(file).and_then(|file| is_locked(&file)).unwrap_or(false)
}

/// Whether it is not to be written. One that is not there is not: an editor can have moved it away for a moment.
fn is_locked(file: &Path) -> io::Result<bool> {
    match file.metadata() {
        // The administrator may write everything, so the file is asked as well.
        Ok(is) if is.permissions().readonly() => return Ok(true),
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    match access(file, Access::WRITE_OK) {
        Ok(()) | Err(Errno::NOENT) => Ok(false),
        Err(Errno::ACCESS | Errno::PERM | Errno::ROFS) => Ok(true),
        Err(error) => Err(error.into()),
    }
}

/// The text of the file, if it is there. Many programs make a file empty before they write it, or move it away, so an
/// empty one, and one that is gone and `was` there, is looked at for a while.
fn settled(file: &Path, was: bool) -> Result<Option<String>, Unread> {
    let end = Instant::now() + GONE;
    loop {
        let read = match read(file) {
            Err(Unread { error, .. }) if error.kind() == ErrorKind::NotFound => None,
            read => Some(read?),
        };
        if Instant::now() > end || read.as_ref().map_or(!was, |text| !text.is_empty()) {
            return Ok(read);
        }
        thread::sleep(Duration::from_millis(10));
    }
}

/// The value and the text of the file after a change.
pub(crate) fn with(
    text: &str,
    path: &[String],
    change: impl FnOnce(Option<Value>) -> Option<Value>,
) -> Result<(Option<Value>, String), NotWritten> {
    check::way(text, path).map_err(|mistake| NotWritten::Mistake(mistake.to_string()))?;
    let good = check::layer(&Origin::User, text, None).0;
    let old = get(&good, path);
    let new = change(old.cloned());
    // A key that is not there can not go, but one that is none is a mistake of the caller's.
    if record::at(path).is_none() {
        return Err(NotWritten::Wrong(format!("nothing has the name {}", record::key(path))));
    }
    if let Some(new) = &new {
        check::one(path, new).map_err(NotWritten::Wrong)?;
    }
    let after = edit::with(text, path, old, new.as_ref()).filter(|after| is_right(text, after, path, new.as_ref()));
    let after = after.ok_or_else(|| {
        NotWritten::Mistake(format!("{} is written in a way that can not be changed", record::key(path)))
    })?;
    Ok((new, after))
}

/// Whether a text says this of a key, and of all others what the one before says. The user's file is not replaced on the
/// word of the code that edits it.
fn is_right(before: &str, after: &str, path: &[String], new: Option<&Value>) -> bool {
    let apart = |text| {
        let mut all = edit::loose_table(text, &check::way(text, path).ok()?);
        let own = take(&mut all, path);
        Some((own, Value::Table(all)))
    };
    let (Some((_, before)), Some((own, rest))) = (apart(before), apart(after)) else { return false };
    let good = check::layer(&Origin::User, after, None).0;
    let none = Value::Table(Table::new());
    let is_new = match new {
        Some(new) => same(get(&good, path).unwrap_or(&none), new),
        None => same(&own.unwrap_or_else(|| none.clone()), &none),
    };
    is_new && same(&before, &rest)
}

/// Takes a value away and returns it.
fn take(table: &mut Table, path: &[String]) -> Option<Value> {
    match path {
        [last] => table.remove(last),
        [first, rest @ ..] => take(table.get_mut(first)?.as_table_mut()?, rest),
        [] => None,
    }
}

/// Whether two values are one, where a table with nothing in it is as good as none.
pub(crate) fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Table(a), Value::Table(b)) => {
            let none = Value::Table(Table::new());
            let or_none = |table: &Table, name| same(table.get(name).unwrap_or(&none), &none);
            a.iter().all(|(name, value)| b.get(name).map_or_else(|| or_none(a, name), |other| same(value, other)))
                && b.keys().all(|name| a.contains_key(name) || or_none(b, name))
        }
        (Value::Array(a), Value::Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b)),
        (Value::Float(a), Value::Float(b)) => a == b || a.is_nan() && b.is_nan(),
        _ => a == b,
    }
}

/// The file that is meant, which may be linked to from here, as from a folder of dotfiles.
fn target(file: &Path) -> io::Result<PathBuf> {
    let end = Instant::now() + GONE;
    loop {
        match file.canonicalize() {
            Err(error) if error.kind() == ErrorKind::NotFound => {
                if !file.is_symlink() {
                    return std::path::absolute(file);
                }
                if Instant::now() > end {
                    return Err(io::Error::new(error.kind(), "it is a link to a file that is not there"));
                }
                thread::sleep(Duration::from_millis(10));
            }
            found => return found,
        }
    }
}

/// How the names of the files begin that a write leaves behind when it is cut off. One is not whole yet, and the other
/// one is or was in the place of the settings file. Its name goes on with what our two texts are, so that a third is known.
const PART: &str = ".settings.toml.new.";
const WHOLE: &str = ".settings.toml.old.";

/// A text in a few letters.
fn mark(text: &[u8]) -> String {
    let mut hasher = DefaultHasher::new();
    hasher.write(text);
    format!("{:016x}", hasher.finish())
}

/// Puts a file with this text in the place of one, which is whole at every moment. Not if that is another one than was
/// read: then what somebody else has saved is there.
fn replace(file: &Path, text: &str, read: Option<&str>) -> io::Result<bool> {
    let folder = file.parent().ok_or_else(|| io::Error::other("it is in no folder"))?;
    // Only the user can read it, also while it is not yet as open as the one before.
    let mut new = tempfile::Builder::new().prefix(PART).tempfile_in(folder)?;
    new.write_all(text.as_bytes())?;
    let Some(read) = read else {
        new.as_file().sync_all()?;
        return match new.persist_noclobber(file) {
            Err(error) if error.error.kind() == ErrorKind::AlreadyExists => Ok(false),
            done => done.map(|_| true).map_err(io::Error::from),
        };
    };
    let before = match file.metadata() {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
        before => before?,
    };
    let own = new.as_file().metadata()?;
    if (own.uid(), own.gid()) != (before.uid(), before.gid()) {
        fchown(new.as_file(), Some(before.uid()), Some(before.gid()))?;
    }
    new.as_file().set_permissions(before.permissions())?;
    new.as_file().sync_all()?;
    // Whoever has the lock on the folder is the only one with this name.
    let whole = format!("{WHOLE}{}.{}", mark(read.as_bytes()), mark(text.as_bytes()));
    // What is there from before a crash can be all there is of what another program saved.
    let whole = (0..).map(|number| folder.join(format!("{whole}.{number}"))).find(|whole| !whole.exists());
    let whole = whole.ok_or_else(|| io::Error::other("no name is left"))?;
    new.persist_noclobber(&whole)?;
    let new = TempPath::try_from_path(whole)?;
    match exchange(new, file, read, LINGER)? {
        Swapped::Done => Ok(true),
        Swapped::Other => Ok(false),
        Swapped::Never(new) => late(new, file, read),
    }
}

/// What became of two files that had to change places.
enum Swapped {
    Done,
    /// Somebody else's is there.
    Other,
    /// This file system can not do it.
    Never(TempPath),
}

/// Lets the two change places and looks at the one that comes out. If that is not what was read, somebody has saved the
/// file since, and it goes back. A program that opened it before writes to it still, so it is looked at twice.
///
/// When it goes back there can be a later one in its place, so this ends when what comes out is what was put in last.
fn exchange(new: TempPath, file: &Path, read: &str, linger: Duration) -> io::Result<Swapped> {
    let swap = |flags| renameat_with(CWD, &*new, CWD, file, flags);
    let out = || new.symlink_metadata().ok().map(|is| state(&is));
    let mut put = out();
    match swap(RenameFlags::EXCHANGE) {
        Err(Errno::NOENT) => return Ok(Swapped::Other),
        Err(Errno::INVAL | Errno::NOSYS | Errno::OPNOTSUPP) => return Ok(Swapped::Never(new)),
        done => done?,
    }
    let is_old = || self::read(&new).is_ok_and(|text| text == read);
    if is_old() {
        thread::sleep(linger);
    }
    if is_old() {
        return Ok(Swapped::Done);
    }
    loop {
        let next = out();
        match swap(RenameFlags::EXCHANGE) {
            // Somebody has moved ours away, so it has no place to change.
            Err(Errno::NOENT) => match swap(RenameFlags::NOREPLACE) {
                Err(Errno::EXIST) => continue,
                Ok(()) => return Ok(Swapped::Other),
                Err(error) => {
                    // It can be the only one there is of what was saved.
                    new.keep()?;
                    return Err(error.into());
                }
            },
            Err(error) => {
                new.keep()?;
                return Err(error.into());
            }
            Ok(()) => {}
        }
        if out() == put {
            return Ok(Swapped::Other);
        }
        put = next;
    }
}

/// Looks after what was left by writes that were cut off, as by a crash. What is ours goes. What another program had
/// saved is moved to a name that the user can find, and that name is returned.
pub(crate) fn tidy(file: &Path) -> io::Result<Vec<PathBuf>> {
    let file = target(file)?;
    let Some(folder) = file.parent().filter(|folder| folder.is_dir()) else { return Ok(Vec::new()) };
    let lock = File::open(folder)?;
    match lock.try_lock() {
        Err(TryLockError::WouldBlock) => return Ok(Vec::new()),
        done => done.map_err(io::Error::from)?,
    }
    let mut found = Vec::new();
    for left in fs::read_dir(folder)? {
        let left = left?;
        let name = left.file_name();
        let Some(name) = name.to_str().filter(|_| left.file_type().is_ok_and(|is| is.is_file())) else { continue };
        let is_ours = match name.strip_prefix(WHOLE) {
            Some(marks) => {
                let text = fs::read(left.path())?;
                let own = mark(&text);
                marks.split('.').any(|mark| mark == own) || fs::read(&file).is_ok_and(|now| now == text)
            }
            None if name.starts_with(PART) => true,
            None => continue,
        };
        if is_ours {
            fs::remove_file(left.path())?;
            continue;
        }
        let mut number = 1;
        loop {
            let to = folder.join(format!("settings-recovered-{number}.toml"));
            match renameat_with(CWD, left.path(), CWD, &to, RenameFlags::NOREPLACE) {
                Err(Errno::EXIST) => number += 1,
                done => {
                    done?;
                    found.push(to);
                    break;
                }
            }
        }
    }
    Ok(found)
}

/// What is another one when somebody has written the file.
fn state(is: &Metadata) -> (u64, u64, i64, i64) {
    (is.ino(), is.len(), is.mtime(), is.mtime_nsec())
}

/// The same where two files can not change places, as on some network drives. What is saved between the last look and
/// the rename is lost: nothing here can tell of it.
fn late(new: TempPath, file: &Path, read: &str) -> io::Result<bool> {
    if !self::read(file).is_ok_and(|text| text == read) {
        return Ok(false);
    }
    new.persist(file)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use std::{
        fs::Permissions,
        os::unix::fs::{PermissionsExt, symlink},
        sync::atomic::{AtomicBool, Ordering},
    };

    use super::*;

    fn set(text: &str, key: &str, new: Option<&str>) -> Result<String, NotWritten> {
        let new = new.map(|new| format!("a = {new}").parse::<Table>().unwrap()["a"].clone());
        Ok(with(text, &record::path(key).unwrap(), |_| new)?.1)
    }

    #[test]
    fn empty_rules_override_the_manager_until_reset() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("settings.toml");
        let rule = "[[windows.rule]]\napp='browser'\nworkspace=1\n";
        fs::write(folder.path().join("fspec.toml"), rule).unwrap();
        let read = || crate::read_settings(&file, None).0.value("windows.rule").unwrap();
        assert_eq!(read().as_array().unwrap().len(), 1);
        for local in ["", rule] {
            fs::write(&file, local).unwrap();
            write(&file, "windows.rule", |_| Some(Value::Array(Vec::new()))).unwrap();
            assert_eq!(read(), Value::Array(Vec::new()));
            write(&file, "windows.rule", |_| None).unwrap();
            assert_eq!(read().as_array().unwrap().len(), 1);
        }
    }

    #[test]
    fn one_key_changes_and_the_mistakes_and_comments_stay() {
        let text = "# Mine\n[appearance]\nblur = 0.5 # calm\nicons = 3\nnew = 1\n\n# Why\n[dock]\nclick = 'focus'\n";
        for (key, new, from, to) in [
            ("appearance.blur", Some("0.25"), "blur = 0.5 #", "blur = 0.25 #"),
            ("appearance.blur", None, "blur = 0.5 # calm\n", ""),
            ("appearance.cursor", Some("'A \"b\"'"), "new = 1\n", "new = 1\ncursor = 'A \"b\"'\n"),
            ("dock.click", Some("'new-window'"), "'focus'", "\"new-window\""),
            ("dock.running", None, "", ""),
            ("clock.date", Some("false"), "'focus'\n", "'focus'\n\n[clock]\ndate = false\n"),
            ("apps.'org.a.B'.game", Some("true"), "'focus'\n", "'focus'\n\n[apps.\"org.a.B\"]\ngame = true\n"),
        ] {
            for end in ["\n", "\r\n"] {
                let wanted = text.replacen(from, to, 1).replace('\n', end);
                assert_eq!(set(&text.replace('\n', end), key, new).unwrap(), wanted, "{key}");
            }
        }
        let marked = "\u{feff}[clock]\ndate = true\n";
        assert_eq!(set(marked, "clock.date", Some("false")).unwrap(), "\u{feff}[clock]\ndate = false\n");
    }

    #[test]
    fn however_a_table_is_written_a_key_in_it_can_change() {
        for (text, new, after) in [
            ("apps.a.game = true\n", "apps.b.game", "apps.a.game = true\napps.b.game = false\n"),
            (
                "apps = { a = { game = true } } # x\n",
                "apps.b.game",
                "apps = { a = { game = true }, b = { game = false } } # x\n",
            ),
            ("[apps]\na.game = true\n", "apps.a.game", "[apps]\na.game = false\n"),
        ] {
            assert_eq!(set(text, new, Some("false")).unwrap(), after);
        }
        let inline = "clock = { date = true, seconds = true } # x";
        assert_eq!(set(inline, "clock.date", None).unwrap(), "clock = { seconds = true } # x");
        let colours = "[appearance.colours]\nbar = \"#000000\" # black\ncard = \"#111111\"\n";
        let new = set(colours, "appearance.colours", Some("{ bar = '#000000', track = '#222222' }")).unwrap();
        assert_eq!(new, "[appearance.colours]\nbar = \"#000000\" # black\ntrack = \"#222222\"\n");
    }

    #[test]
    fn a_new_key_leaves_every_other_line_where_it_is() {
        let text = "# dock\ndock.running = true\n# bar\nbar.left = []\n# dock again\ndock.click = 'focus'\n";
        assert_eq!(set(text, "clock.date", Some("false")).unwrap(), format!("{text}\n[clock]\ndate = false\n"));
        let after = format!("{text}dock.icon-size = 48\n");
        assert_eq!(set(text, "dock.icon-size", Some("48")).unwrap(), after);
        assert_eq!(set(text, "bar.left", None).unwrap(), text.replace("bar.left = []\n", ""));
        let mixed = "[dock]\r\nrunning = true\n  click = 'focus' # x\n\n# bar\n[bar]\nleft = []";
        let new = set(mixed, "dock.icon-size", Some("48")).unwrap();
        assert_eq!(new, mixed.replace("# x\n", "# x\n  icon-size = 48\r\n"), "each line keeps its end");
        assert_eq!(set(mixed, "bar.right", Some("[]")).unwrap(), format!("{mixed}\r\nright = []"));
    }

    #[test]
    fn a_value_that_is_wrong_can_be_set_and_reset_and_the_other_mistakes_stay() {
        for value in ["'x'", "7", "{ a = 1 }", "99999999999999999999"] {
            let text = format!("[appearance]\nblur = {value} # x\nicons = 3\nnew = 88888888888888888888\n");
            let half = text.replace(value, "0.5");
            assert_eq!(set(&text, "appearance.blur", Some("0.5")).unwrap(), half);
            let none = "[appearance]\nicons = 3\nnew = 88888888888888888888\n";
            assert_eq!(set(&text, "appearance.blur", None).unwrap(), none);
        }
        let map = "[appearance.colours]\nbar = 3\ncard = \"#111111\"\n";
        let new = set(map, "appearance.colours", Some("{ track = '#222222' }")).unwrap();
        assert_eq!(new, "[appearance.colours]\nbar = 3\ntrack = \"#222222\"\n", "nobody was told of the wrong one");
        let mut told = Some(Value::from(1));
        with("bar.left = [1]", &record::path("bar.left").unwrap(), |now| {
            told = now;
            None
        })
        .unwrap();
        assert_eq!(told, None);
    }

    #[test]
    fn what_is_wrong_is_not_written_and_what_is_no_toml_is_not_written_over() {
        for (key, new) in [("appearance.blur", "2"), ("appearance.blur", "nan"), ("dock.click", "'x'"), ("dock.x", "1")]
        {
            assert!(matches!(set("", key, Some(new)), Err(NotWritten::Wrong(_))), "{key} = {new}");
        }
        for text in ["[appearance]\nblur = ", "\na.b.c = 1 2", "a\n[appearance"] {
            for new in [Some("0.5"), None] {
                let error = set(text, "appearance.blur", new).unwrap_err();
                assert!(matches!(&error, NotWritten::Mistake(text) if text.contains("line ")), "{error}");
            }
        }
    }

    #[test]
    fn a_text_that_says_something_else_does_not_pass() {
        let path = record::path("dock.running").unwrap();
        let is_right = |after, new: bool| is_right("[bar]\nleft = []\n", after, &path, Some(&new.into()));
        assert!(is_right("[dock]\nrunning = true\n[bar]\nleft = []\n", true));
        assert!(!is_right("[dock]\nrunning = true\n[bar]\nleft = []\n", false), "another value");
        assert!(!is_right("[bar]\nleft = []\n", true), "none");
        assert!(!is_right("[dock]\nrunning = true\n", true), "another key is gone");
        assert!(!is_right("[dock]\nrunning = true\nx = 1\n[bar]\nleft = []\n", true), "one came");
        assert!(!is_right("[dock]\nrunning = true\n[bar]\nleft = [\n", true), "no TOML");
    }

    #[test]
    fn what_an_app_may_do_is_written_whatever_its_id_is() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.toml");
        for id in ["org.example.Notes", "plain", "a b", "it's \"so\"", "back\\slash", "\u{202e}é", "x]\ny = 1\n["] {
            fs::write(&file, "# mine\n[apps.other]\nall-keys = false\n").unwrap();
            for yes in [true, false] {
                write_app(&file, id, "all-keys", Some(yes.into())).unwrap();
                let text = fs::read_to_string(&file).unwrap();
                assert!(text.starts_with("# mine\n[apps.other]\nall-keys = false\n"), "{text}");
                let apps = crate::tests::read(&text).apps.clone();
                assert_eq!((apps.len(), apps[id].all_keys, apps["other"].all_keys), (2, Some(yes), Some(false)));
            }
        }
    }

    #[test]
    fn a_file_that_is_read_only_stays_as_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.toml");
        fs::write(&file, "[clock]\ndate = true\n").unwrap();
        fs::set_permissions(&file, Permissions::from_mode(0o444)).unwrap();
        let error = write(&file, "clock.date", |_| Some(false.into())).unwrap_err();
        assert!(matches!(&error, NotWritten::ReadOnly(at) if at.ends_with("settings.toml")), "{error}");
        assert_eq!(fs::read_to_string(&file).unwrap(), "[clock]\ndate = true\n");
        write(&file, "clock.date", |_| Some(true.into())).unwrap();
    }

    #[test]
    fn nobody_else_can_read_a_new_file_at_any_time() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.toml");
        write(&file, "clock.date", |_| Some(false.into())).unwrap();
        assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        let done = AtomicBool::new(false);
        thread::scope(|scope| {
            scope.spawn(|| {
                for i in 0..300 {
                    write(&file, "clock.date", |_| Some((i % 2 == 0).into())).unwrap();
                }
                done.store(true, Ordering::Relaxed);
            });
            while !done.load(Ordering::Relaxed) {
                for file in fs::read_dir(dir.path()).unwrap().flatten() {
                    let mode = file.metadata().map_or(0, |is| is.permissions().mode());
                    assert_eq!(mode & 0o077, 0, "{file:?}");
                }
            }
        });
    }

    #[test]
    fn a_file_is_made_with_its_folder_and_never_over_another() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("dwerg/settings.toml");
        make(&file).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "");
        fs::write(&file, "[tiling]\n").unwrap();
        make(&file).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "[tiling]\n");
    }

    #[test]
    fn a_link_stays_a_link_and_one_to_nothing_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let [link, real] = ["settings.toml", "dotfiles.toml"].map(|name| dir.path().join(name));
        fs::write(&real, "[fonts]\nscale = 2.0\n").unwrap();
        fs::set_permissions(&real, Permissions::from_mode(0o640)).unwrap();
        symlink(&real, &link).unwrap();
        write(&link, "fonts.scale", |_| Some(3.0.into())).unwrap();
        assert!(link.is_symlink() && fs::read_to_string(&real).unwrap().contains("scale = 3.0"));
        assert_eq!(real.metadata().unwrap().permissions().mode() & 0o777, 0o640);

        fs::remove_file(&real).unwrap();
        write(&link, "fonts.scale", |_| Some(3.0.into())).unwrap_err();
        assert!(link.is_symlink() && !real.exists());
        let new = dir.path().join("new/dwerg/settings.toml");
        write(&new, "clock.date", |_| Some(false.into())).unwrap();
        assert_eq!(fs::read_to_string(&new).unwrap(), "[clock]\ndate = false\n");
        assert_eq!(fs::read_dir(new.parent().unwrap()).unwrap().count(), 1, "nothing is left beside it");
    }

    #[test]
    fn two_that_write_at_once_both_have_their_keys() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.toml");
        let rest = "# A line that stays.\n".repeat(500) + "[dock]\nrunning = 3 # wrong\n";
        fs::write(&file, &rest).unwrap();
        std::thread::scope(|scope| {
            for writer in 0..2 {
                let file = &file;
                scope.spawn(move || {
                    for i in 0..25 {
                        write(file, &format!("apps.a{writer}-{i}.game"), |_| Some(true.into())).unwrap();
                        write(file, "bar.left", |now| {
                            let mut now = now.map_or_else(Vec::new, |now| now.as_array().unwrap().clone());
                            now.push(format!("{writer}.{i}").into());
                            Some(now.into())
                        })
                        .unwrap();
                    }
                });
            }
        });
        let text = fs::read_to_string(&file).unwrap();
        assert!(text.starts_with(&rest));
        let table: Table = text.parse().unwrap();
        assert_eq!((table["apps"].as_table().unwrap().len(), table["bar"]["left"].as_array().unwrap().len()), (50, 50));
    }

    #[test]
    fn a_program_that_does_not_wait_loses_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.toml");
        let mut asked = 0;
        write(&file, "clock.date", |now| {
            asked += 1;
            if asked == 1 {
                fs::write(&file, "# Another\n[clock]\ndate = true\n").unwrap();
            } else {
                assert_eq!(now, Some(true.into()));
            }
            Some(false.into())
        })
        .unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "# Another\n[clock]\ndate = false\n");
    }

    /// Another program saves the file all the time, and none of what it saves may be gone when it is done.
    #[test]
    fn nothing_that_another_program_saves_is_lost() {
        let dir = tempfile::tempdir().unwrap();
        let (file, other) = (dir.path().join("settings.toml"), dir.path().join("other"));
        fs::write(&file, "x = 0\n").unwrap();
        let done = AtomicBool::new(false);
        thread::scope(|scope| {
            scope.spawn(|| {
                let mut on = false;
                while !done.load(Ordering::Relaxed) {
                    on = !on;
                    write(&file, "clock.date", |_| Some(on.into())).unwrap();
                }
            });
            let is_there = |i: u64| {
                let text = format!("x = {i}\n");
                fs::write(&other, &text).unwrap();
                fs::rename(&other, &file).unwrap();
                thread::sleep(Duration::from_millis(1 + i % 3));
                // Away it is for a moment at most, while it changes places with ours.
                let end = Instant::now() + Duration::from_secs(5);
                while Instant::now() < end {
                    if fs::read_to_string(&file).is_ok_and(|now| now.starts_with(&text)) {
                        return true;
                    }
                }
                false
            };
            let lost = (1..=1500).find(|i| !is_there(*i));
            done.store(true, Ordering::Relaxed);
            assert_eq!(lost, None);
        });
        assert!(fs::read_to_string(&file).unwrap().starts_with("x = 1500\n"));
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1, "nothing is left beside it");
    }

    #[test]
    fn what_was_saved_last_is_there_whichever_way_two_files_change_places() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.toml");
        let new = || {
            let mut new = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
            new.write_all(b"new").unwrap();
            new.into_temp_path()
        };
        let is = |text: &str| assert_eq!(fs::read_to_string(&file).unwrap(), text);
        fs::write(&file, "old").unwrap();
        assert!(matches!(exchange(new(), &file, "read", LINGER), Ok(Swapped::Other)));
        is("old");
        assert!(matches!(exchange(new(), &file, "old", LINGER), Ok(Swapped::Done)));
        is("new");
        // Somebody has it open and writes when another one is in its place.
        until_in_time(|| {
            const LONG: Duration = Duration::from_secs(1);
            fs::write(&file, "new").unwrap();
            let mut open = File::options().write(true).open(&file).unwrap();
            let other = dir.path().join("other");
            fs::write(&other, "other").unwrap();
            let other = TempPath::try_from_path(other).unwrap();
            let begin = Instant::now();
            let (swapped, in_time) = thread::scope(|scope| {
                let saving = scope.spawn(|| {
                    while fs::read_to_string(&file).is_ok_and(|text| text == "new") {}
                    open.write_all(b"saved").unwrap();
                    begin.elapsed() < LONG
                });
                (exchange(other, &file, "new", LONG), saving.join().unwrap())
            });
            assert!(!in_time || matches!(swapped, Ok(Swapped::Other)));
            in_time
        });
        is("saved");
        fs::write(&file, "old").unwrap();
        assert!(!late(new(), &file, "read").unwrap());
        is("old");
        assert!(late(new(), &file, "old").unwrap());
        is("new");
        assert!(!replace(&file, "other", None).unwrap(), "there was none when it was read");
        is("new");
    }

    #[test]
    fn one_key_does_not_cost_what_is_wrong_above_it() {
        for text in ["[[dock]]\n# mine\npinned = ['a']\n", "dock = 3\n", "dock = [{ pinned = ['a'] }]\n"] {
            for new in [Some("'focus'"), None] {
                let error = set(text, "dock.click", new).unwrap_err().to_string();
                assert!(error.contains("line 1: dock: it has to be a table"), "{error}");
            }
        }
        let error = set("[bar]\nleft = []\n[[apps]]\nx = 1\n", "apps.a.game", Some("true")).unwrap_err().to_string();
        assert!(error.contains("line 3: apps:"), "{error}");
    }

    #[test]
    fn it_writes_no_file_that_it_could_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.toml");
        let text = "# A line that stays.\n".repeat(LARGEST as usize / 21 - 1);
        fs::write(&file, &text).unwrap();
        let long = Value::from("x".repeat(100));
        let error = write(&file, "appearance.icons", |_| Some(long.clone())).unwrap_err();
        assert!(error.to_string().contains("too large"), "{error}");
        assert_eq!(fs::read_to_string(&file).unwrap(), text);
    }

    /// Does something again while it says that a thread of its own was too late, as on a busy computer, which proves
    /// nothing.
    fn until_in_time(so: impl Fn() -> bool) {
        assert!((0..20).any(|_| so()), "nothing here is ever in time");
    }

    #[test]
    fn a_file_that_is_moved_away_during_a_write_is_waited_for() {
        until_in_time(is_waited_for);
    }

    fn is_waited_for() -> bool {
        let dir = tempfile::tempdir().unwrap();
        let (file, away) = (dir.path().join("settings.toml"), dir.path().join("away"));
        let come_back = |gone: Instant| {
            thread::sleep(GONE / 3);
            fs::rename(&away, &file).unwrap();
            gone.elapsed() < GONE
        };
        for (path, text) in [(file.clone(), "# Mine\n"), (dir.path().join("link.toml"), "# Linked\n")] {
            fs::write(&file, text).unwrap();
            if path != file {
                symlink(&file, &path).unwrap();
            }
            let (written, in_time) = thread::scope(|scope| {
                let mut back = None;
                let written = write(&path, "clock.date", |_| {
                    back.get_or_insert_with(|| {
                        let gone = Instant::now();
                        fs::rename(&file, &away).unwrap();
                        scope.spawn(move || come_back(gone))
                    });
                    Some(false.into())
                });
                (written, back.unwrap().join().unwrap())
            });
            if !in_time {
                return false;
            }
            written.unwrap();
            assert_eq!(fs::read_to_string(&file).unwrap(), format!("{text}\n[clock]\ndate = false\n"));
            // It can be away before that as well.
            fs::rename(&file, &away).unwrap();
            if path != file {
                let gone = Instant::now();
                let (written, in_time) = thread::scope(|scope| {
                    let back = scope.spawn(|| come_back(gone));
                    (write(&path, "clock.date", |_| Some(true.into())), back.join().unwrap())
                });
                if !in_time {
                    return false;
                }
                written.unwrap();
            }
        }
        true
    }

    #[test]
    fn a_write_keeps_what_a_crash_left_under_the_name_it_takes() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.toml");
        let texts = ["", "[clock]\ndate = false\n"].map(|text| format!("# Mine\n{text}"));
        for number in ["", ".0", ".1"] {
            let [read, new] = texts.each_ref().map(|text| mark(text.as_bytes()));
            fs::write(dir.path().join(format!("{WHOLE}{read}.{new}{number}")), format!("saved{number}")).unwrap();
        }
        fs::write(&file, &texts[0]).unwrap();
        assert!(replace(&file, &texts[1], Some(&texts[0])).unwrap());
        assert_eq!(fs::read_to_string(&file).unwrap(), texts[1]);
        let mut found: Vec<_> = tidy(&file).unwrap().iter().map(|file| fs::read_to_string(file).unwrap()).collect();
        found.sort();
        assert_eq!(found, ["saved", "saved.0", "saved.1"]);
    }

    #[test]
    fn what_a_crash_left_goes_and_what_another_program_saved_is_found() {
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name);
        let file = path("settings.toml");
        assert_eq!(tidy(&path("none/settings.toml")).unwrap(), [""; 0].map(PathBuf::from));
        fs::write(&file, "now").unwrap();
        let old = |read: &str, new: &str| format!("{WHOLE}{}.{}", mark(read.as_bytes()), mark(new.as_bytes()));
        for (name, text) in [
            (format!("{PART}abc"), "no"),
            (old("before", "ours"), "before"),
            (old("now", "ours"), "ours"),
            (old("a", "b"), "now"),
            (old("a", "c"), "saved"),
            (old("a", "d"), "also saved"),
            (".settings.toml.swp".into(), "vim's"),
            ("settings-recovered-1.toml".into(), "earlier"),
        ] {
            fs::write(path(&name), text).unwrap();
        }
        let lock = File::open(dir.path()).unwrap();
        lock.lock().unwrap();
        assert!(tidy(&file).unwrap().is_empty(), "somebody is writing");
        drop(lock);
        let mut found: Vec<_> = tidy(&file).unwrap().iter().map(|file| fs::read_to_string(file).unwrap()).collect();
        found.sort();
        assert_eq!(found, ["also saved", "saved"]);
        let mut left: Vec<_> =
            fs::read_dir(dir.path()).unwrap().map(|file| file.unwrap().file_name().into_string().unwrap()).collect();
        left.sort();
        let recovered = [1, 2, 3].map(|number| format!("settings-recovered-{number}.toml"));
        assert_eq!(left, [&[".settings.toml.swp".into()], &recovered[..], &["settings.toml".into()]].concat());
        assert!(tidy(&file).unwrap().is_empty());
    }

    #[test]
    fn an_empty_file_is_one_that_another_program_is_writing() {
        until_in_time(|| {
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join("settings.toml");
            File::create(&file).unwrap();
            let empty = Instant::now();
            let in_time = thread::scope(|scope| {
                let writing = scope.spawn(|| {
                    thread::sleep(GONE / 3);
                    fs::write(&file, "# Mine\n").unwrap();
                    empty.elapsed() < GONE
                });
                write(&file, "clock.date", |_| Some(false.into())).unwrap();
                writing.join().unwrap()
            });
            let text = fs::read_to_string(&file).unwrap();
            assert!(!in_time || text == "# Mine\n\n[clock]\ndate = false\n", "{text}");
            in_time
        });
    }

    /// The parent starts this test again in a shell whose files can not be larger than a block. The kernel refuses the
    /// write in the middle, as on a full disk.
    #[test]
    fn a_disk_that_is_full_leaves_the_file_as_it_was() {
        const FILE: &str = "DWERG_TEST_FULL";
        if let Some(file) = std::env::var_os(FILE) {
            let error = write(Path::new(&file), "clock.date", |_| Some(false.into())).unwrap_err();
            assert!(
                matches!(&error, NotWritten::File(error) if error.kind() == io::ErrorKind::FileTooLarge),
                "{error}"
            );
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.toml");
        let text = "# A line that stays.\n".repeat(500);
        fs::write(&file, &text).unwrap();
        let test = "write::tests::a_disk_that_is_full_leaves_the_file_as_it_was";
        let ran = std::process::Command::new("sh")
            .args(["-c", "trap '' XFSZ; ulimit -f 1; exec \"$0\" --exact \"$1\""])
            .arg(std::env::current_exe().unwrap())
            .arg(test)
            .env(FILE, &file)
            .output()
            .unwrap();
        assert!(ran.status.success(), "{}", String::from_utf8_lossy(&ran.stdout));
        assert!(String::from_utf8_lossy(&ran.stdout).contains("1 passed"));
        assert_eq!(fs::read_to_string(&file).unwrap(), text);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1, "nothing is left beside it");
    }
}
