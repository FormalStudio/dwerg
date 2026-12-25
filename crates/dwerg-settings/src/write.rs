//! Changes one key of the user's file.

use std::{
    fs::{self, File, Metadata},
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
use tempfile::NamedTempFile;
use toml::{Table, Value};

use crate::{
    Origin, check, edit, get,
    parse::parse,
    read::{Unread, read},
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
/// file, and the default is back. A wrong value counts as nothing and is replaced; what is wrong elsewhere stays. The
/// key is written as in the file: `apps."org.example.Notes".game`.
///
/// Who else writes with this function waits, and if a program that does not wait writes in between, `change` is asked
/// again with what is there then. This reads and writes a disk, so it is not for a thread that draws.
pub fn write(
    file: &Path,
    key: &str,
    mut change: impl FnMut(Option<Value>) -> Option<Value>,
) -> Result<Option<Value>, NotWritten> {
    let path = record::path(key).ok_or_else(|| NotWritten::Wrong(format!("{key} is no key")))?;
    let file = target(file)?;
    let folder = file.parent().ok_or_else(|| io::Error::other("it is in no folder"))?;
    fs::create_dir_all(folder)?;
    // The file is another one after each change, so the lock is on what it is in.
    let folder = File::open(folder)?;
    folder.lock()?;
    loop {
        let before = settled(&file)?;
        // The administrator may write everything, so the file is asked as well.
        let is_locked =
            before.is_some() && (file.metadata()?.permissions().readonly() || access(&file, Access::WRITE_OK).is_err());
        let text = before.as_deref().unwrap_or_default();
        let (value, new) = with(text, &path, &mut change)?;
        if new == text {
            return Ok(value);
        }
        if is_locked {
            return Err(NotWritten::ReadOnly(file));
        }
        if replace(&file, &new, before.as_deref())? {
            folder.sync_all()?;
            return Ok(value);
        }
    }
}

/// The text of the file, if it is there. Many programs make a file empty before they write it, so an empty one is
/// looked at for a while.
fn settled(file: &Path) -> Result<Option<String>, Unread> {
    let end = Instant::now() + GONE;
    loop {
        match read(file) {
            Err(Unread { error, .. }) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Ok(text) if text.is_empty() && Instant::now() < end => thread::sleep(Duration::from_millis(10)),
            read => return read.map(Some),
        }
    }
}

/// The value and the text of the file after a change.
fn with(
    text: &str,
    path: &[String],
    change: impl FnOnce(Option<Value>) -> Option<Value>,
) -> Result<(Option<Value>, String), NotWritten> {
    if let Some(mistake) = check::broken(text) {
        return Err(NotWritten::Mistake(mistake.to_string()));
    }
    let good = check::layer(&Origin::User, text, None).0;
    let old = get(&good, path);
    let new = change(old.cloned());
    // A list of tables that has none is not there.
    let new = new.filter(|new| new.as_array().is_none_or(|new| !new.is_empty()) || !record::is_tables(path));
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
    let rest = |text| {
        let mut all = edit::loose_table(text, &parse(text).root);
        take(&mut all, path);
        Value::Table(all)
    };
    let good = check::layer(&Origin::User, after, None).0;
    let none = Value::Table(Table::new());
    check::broken(after).is_none()
        && same(get(&good, path).unwrap_or(&none), new.unwrap_or(&none))
        && same(&rest(before), &rest(after))
}

/// Takes a value away. What has to be a table on the way to it and is none goes as well.
fn take(table: &mut Table, path: &[String]) {
    match path {
        [first, rest @ ..] if !rest.is_empty() => match table.get_mut(first) {
            Some(Value::Table(below)) => take(below, rest),
            _ => drop(table.remove(first)),
        },
        [last, ..] => drop(table.remove(last)),
        [] => {}
    }
}

/// Whether two values are one, where a table with nothing in it is as good as none.
fn same(a: &Value, b: &Value) -> bool {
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
    match file.canonicalize() {
        Err(error) if error.kind() == ErrorKind::NotFound => {
            if file.is_symlink() {
                return Err(io::Error::new(error.kind(), "it is a link to a file that is not there"));
            }
            std::path::absolute(file)
        }
        found => found,
    }
}

/// Puts a file with this text in the place of one, which is whole at every moment. Not if that is another one than was
/// read: then what somebody else has saved is there.
fn replace(file: &Path, text: &str, read: Option<&str>) -> io::Result<bool> {
    let folder = file.parent().ok_or_else(|| io::Error::other("it is in no folder"))?;
    // Only the user can read it, also while it is not yet as open as the one before.
    let mut new = tempfile::Builder::new().prefix(".settings.toml.").tempfile_in(folder)?;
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
    match exchange(&new, file, read, LINGER) {
        Err(Errno::NOENT) => Ok(false),
        Err(Errno::INVAL | Errno::NOSYS | Errno::OPNOTSUPP) => late(new, file, read),
        done => Ok(done?),
    }
}

/// Lets the two change places and looks at the one that comes out. If that is not what was read, somebody has saved the
/// file since, and it goes back. A program that opened it before writes to it still, so it is looked at twice. By then there can be a later one in its place, so this ends when what comes out is
/// what was put in last.
fn exchange(new: &NamedTempFile, file: &Path, read: &str, linger: Duration) -> Result<bool, Errno> {
    let swap = || renameat_with(CWD, new.path(), CWD, file, RenameFlags::EXCHANGE);
    let out = || new.path().symlink_metadata().ok().map(|is| state(&is));
    let mut put = out();
    swap()?;
    let is_old = || self::read(new.path()).is_ok_and(|text| text == read);
    if is_old() {
        thread::sleep(linger);
    }
    if is_old() {
        return Ok(true);
    }
    loop {
        let next = out();
        match swap() {
            // Somebody has taken the file away, and wants none.
            Err(Errno::NOENT) => return Ok(false),
            done => done?,
        }
        if out() == put {
            return Ok(false);
        }
        put = next;
    }
}

/// What is another one when somebody has written the file.
fn state(is: &Metadata) -> (u64, u64, i64, i64) {
    (is.ino(), is.len(), is.mtime(), is.mtime_nsec())
}

/// The same where two files can not change places, as on some network drives. What is saved between the last look and
/// the rename is lost: nothing here can tell of it.
fn late(new: NamedTempFile, file: &Path, read: &str) -> io::Result<bool> {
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
        assert_eq!(set("appearance = 3\n", "appearance.blur", Some("0.5")).unwrap(), "appearance = { blur = 0.5 }\n");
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
            let mut new = NamedTempFile::new_in(dir.path()).unwrap();
            new.write_all(b"new").unwrap();
            new
        };
        let is = |text: &str| assert_eq!(fs::read_to_string(&file).unwrap(), text);
        fs::write(&file, "old").unwrap();
        assert!(!exchange(&new(), &file, "read", LINGER).unwrap());
        is("old");
        assert!(exchange(&new(), &file, "old", LINGER).unwrap());
        is("new");
        // Somebody has it open and writes when another one is in its place.
        let mut open = File::options().write(true).open(&file).unwrap();
        thread::scope(|scope| {
            scope.spawn(|| {
                while fs::read_to_string(&file).is_ok_and(|text| text == "new") {}
                open.write_all(b"saved").unwrap();
            });
            let mut other = NamedTempFile::new_in(dir.path()).unwrap();
            other.write_all(b"other").unwrap();
            assert!(!exchange(&other, &file, "new", Duration::from_secs(1)).unwrap());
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
    fn an_empty_file_is_one_that_another_program_is_writing() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.toml");
        File::create(&file).unwrap();
        thread::scope(|scope| {
            scope.spawn(|| {
                thread::sleep(GONE / 3);
                fs::write(&file, "# Mine\n").unwrap();
            });
            write(&file, "clock.date", |_| Some(false.into())).unwrap();
        });
        assert_eq!(fs::read_to_string(&file).unwrap(), "# Mine\n\n[clock]\ndate = false\n");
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
