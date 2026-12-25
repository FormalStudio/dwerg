//! Reads the user's file, and changes one key of it.

use std::{
    fs::{self, File, Permissions},
    io::{self, Write},
    os::unix::fs::{MetadataExt, PermissionsExt, fchown},
    path::{Path, PathBuf},
};

use toml::{Table, Value};

use crate::{Origin, check, edit, get, record};

/// More than anybody writes by hand.
const LARGEST: u64 = 1 << 22;

/// Why a value was not written.
#[derive(Debug, thiserror::Error)]
pub enum NotWritten {
    /// The file can not be read or replaced.
    #[error("{0}")]
    File(#[from] io::Error),
    /// The file has a mistake, which only the user can put right.
    #[error("{0}")]
    Mistake(String),
    /// The key is none, or this is no value for it.
    #[error("{0}")]
    Wrong(String),
}

/// Changes one key of the user's file and nothing else in it, and returns what the file says of that key then.
///
/// `change` gets what the file says now, or nothing, and returns what it has to say. With nothing the key goes from the
/// file, and the default is back. The key is written as in the file: `apps."org.example.Notes".game`.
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
        let before = state(&file)?;
        let text = match read(&file) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
            read => read?,
        };
        let (value, new) = with(&text, &path, &mut change)?;
        if new == text {
            return Ok(value);
        }
        if replace(&file, &new, before)? {
            folder.sync_all()?;
            return Ok(value);
        }
    }
}

/// The value and the text of the file after a change.
fn with(
    text: &str,
    path: &[String],
    change: impl FnOnce(Option<Value>) -> Option<Value>,
) -> Result<(Option<Value>, String), NotWritten> {
    let mut mistakes = Vec::new();
    check::layer(&Origin::User, text, None, &mut mistakes);
    // What the user wrote is not given up for something that can not be read.
    let in_the_way = mistakes.into_iter().find(|mistake| {
        let wrong = if mistake.key.is_empty() { Some(Vec::new()) } else { record::path(&mistake.key) };
        wrong.is_none_or(|wrong| wrong.starts_with(path) || path.starts_with(&wrong))
    });
    if let Some(mistake) = in_the_way {
        return Err(NotWritten::Mistake(mistake.to_string()));
    }
    let table: Table = text.parse().map_err(|error: toml::de::Error| NotWritten::Mistake(error.to_string()))?;
    let new = change(get(&table, path).cloned());
    // A list of tables that has none is not there.
    let new = new.filter(|new| new.as_array().is_none_or(|new| !new.is_empty()) || !record::is_tables(path));
    // A key that is not there can not go, but one that is none is a mistake of the caller's.
    if record::at(path).is_none() {
        return Err(NotWritten::Wrong(format!("nothing has the name {}", record::key(path))));
    }
    if let Some(new) = &new {
        check::one(path, new).map_err(NotWritten::Wrong)?;
    }
    let text = edit::with(text, path, new.as_ref()).ok_or_else(|| {
        NotWritten::Mistake(format!("{} is written in a way that can not be changed", record::key(path)))
    })?;
    Ok((new, text))
}

/// The text of a file. What is no file, or can not be a settings file, is not waited for.
pub(crate) fn read(file: &Path) -> io::Result<String> {
    let is = fs::metadata(file)?;
    if !is.is_file() {
        return Err(io::Error::other("it is no file"));
    }
    if is.len() > LARGEST {
        return Err(io::Error::other("it is too large"));
    }
    fs::read_to_string(file)
}

/// What is another one when somebody has written the file.
type Known = Option<(u64, u64, i64, i64)>;

fn state(file: &Path) -> io::Result<Known> {
    match file.metadata() {
        Ok(is) => Ok(Some((is.ino(), is.len(), is.mtime(), is.mtime_nsec()))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// The file that is meant, which may be linked to from here, as from a folder of dotfiles.
fn target(file: &Path) -> io::Result<PathBuf> {
    match file.canonicalize() {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            if file.is_symlink() {
                return Err(io::Error::new(error.kind(), "it is a link to a file that is not there"));
            }
            std::path::absolute(file)
        }
        found => found,
    }
}

/// Puts a file with this text in the place of one, which is whole at every moment. Not if that is another one than before.
fn replace(file: &Path, text: &str, before: Known) -> io::Result<bool> {
    let folder = file.parent().ok_or_else(|| io::Error::other("it is in no folder"))?;
    let mut new = tempfile::Builder::new()
        .prefix(".settings.toml.")
        .permissions(Permissions::from_mode(0o666))
        .tempfile_in(folder)?;
    new.write_all(text.as_bytes())?;
    match file.metadata() {
        Ok(before) => {
            let own = new.as_file().metadata()?;
            if (own.uid(), own.gid()) != (before.uid(), before.gid()) {
                fchown(new.as_file(), Some(before.uid()), Some(before.gid()))?;
            }
            new.as_file().set_permissions(before.permissions())?;
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    new.as_file().sync_all()?;
    if state(file)? != before {
        return Ok(false);
    }
    new.persist(file)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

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
                "apps = { a = { game = true } , b = { game = false } } # x\n",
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
    fn what_is_wrong_is_not_written_and_what_can_not_be_read_is_not_written_over() {
        for (key, new) in [("appearance.blur", "2"), ("appearance.blur", "nan"), ("dock.click", "'x'"), ("dock.x", "1")]
        {
            assert!(matches!(set("", key, Some(new)), Err(NotWritten::Wrong(_))), "{key} = {new}");
        }
        for text in ["[appearance]\nblur = 'x'", "\nappearance = 3", "a\n[appearance"] {
            for new in [Some("0.5"), None] {
                let error = set(text, "appearance.blur", new).unwrap_err();
                assert!(matches!(&error, NotWritten::Mistake(text) if text.contains("line ")), "{error}");
            }
        }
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
