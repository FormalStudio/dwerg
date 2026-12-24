//! Changes one value of the user's file and leaves the rest of it as the user wrote it.

mod list;

use std::{
    fs::{self, File, Permissions},
    io::{self, Write},
    os::unix::fs::{MetadataExt, PermissionsExt, fchown},
    path::{Path, PathBuf},
};

use toml_edit::{Array, Document, DocumentMut, TableLike, table, value};

use list::List;

/// Why a value was not written.
#[derive(Debug, thiserror::Error)]
pub enum NotWritten {
    /// The file can not be read or replaced.
    #[error("{0}")]
    File(#[from] io::Error),
    /// The file has a mistake, which only the user can put right.
    #[error("{0}")]
    Mistake(String),
}

/// What becomes of one pinned app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PinChange {
    /// It is before another one, or after all of them, and goes there from where it was.
    Put {
        /// The app.
        id: String,
        /// The other one.
        before: Option<String>,
    },
    /// It is pinned no longer.
    Take(String),
}

/// The app's id in a pin, which some write with the ending of its file.
pub fn of_pin(pin: &str) -> &str {
    pin.strip_suffix(".desktop").unwrap_or(pin)
}

/// The places that go from a list, and what then comes in at a place.
struct Plan {
    out: Vec<usize>,
    into: Option<(usize, String)>,
}

impl PinChange {
    /// The pins with this change.
    pub fn of(&self, pins: &[String]) -> Vec<String> {
        let mut pins = pins.to_vec();
        if let Some(Plan { out, into }) = self.plan(&pins) {
            out.iter().rev().for_each(|at| drop(pins.remove(*at)));
            into.into_iter().for_each(|(at, pin)| pins.insert(at, pin));
        }
        pins
    }

    /// Nothing when all is so already.
    fn plan(&self, pins: &[String]) -> Option<Plan> {
        let (Self::Put { id, .. } | Self::Take(id)) = self;
        let is = |id: &str, pin: &str| of_pin(pin) == of_pin(id);
        let out: Vec<_> = (0..pins.len()).filter(|at| is(id, &pins[*at])).collect();
        let Self::Put { before, .. } = self else { return (!out.is_empty()).then_some(Plan { out, into: None }) };
        let mut others = pins.iter().filter(|pin| !is(id, pin));
        let at = before.as_ref().and_then(|before| others.position(|pin| is(before, pin)));
        let at = at.unwrap_or(pins.len() - out.len());
        if out == [at] {
            return None;
        }
        let pin = out.first().map_or(id, |own| &pins[*own]).clone();
        Some(Plan { out, into: Some((at, pin)) })
    }
}

/// Makes a change in the list of pinned apps that is in the user's file now, and returns that list. `unsaid` are the
/// pins where the file says nothing of them. Whoever else writes with this function waits.
pub fn write_pin(file: &Path, change: &PinChange, unsaid: &[String]) -> Result<Vec<String>, NotWritten> {
    let file = target(file)?;
    let folder = file.parent().ok_or_else(|| io::Error::other("it is in no folder"))?;
    fs::create_dir_all(folder)?;
    // The file is another one after each change, so the lock is on what it is in.
    let folder = File::open(folder)?;
    folder.lock()?;
    let text = match fs::read_to_string(&file) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
        read => read?,
    };
    let (pins, new) = with_pin(&text, change, unsaid)?;
    if new != text {
        replace(&file, &new)?;
        folder.sync_all()?;
    }
    Ok(pins)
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

/// Puts a file with this text in the place of one, which is whole at every moment.
fn replace(file: &Path, text: &str) -> io::Result<()> {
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
    new.persist(file)?;
    Ok(())
}

/// The pins and the text of the file with a change.
fn with_pin(text: &str, change: &PinChange, unsaid: &[String]) -> Result<(Vec<String>, String), NotWritten> {
    let there = pins(text)?;
    let pins_now = there.as_ref().map_or(unsaid, |(pins, _)| pins);
    let Some(plan) = change.plan(pins_now) else { return Ok((pins_now.to_vec(), text.to_owned())) };
    let wanted = change.of(pins_now);
    let new = match there {
        Some((_, list)) => list.with(text, plan),
        None => {
            let mut file: DocumentMut = text.parse().map_err(mistake)?;
            let dock = file.entry("dock").or_insert_with(table).as_table_like_mut();
            let dock = dock.ok_or_else(|| NotWritten::Mistake("dock is no table".into()))?;
            dock.insert("pinned", value(Array::from_iter(&wanted)));
            with_line_ends_of(text, &file.to_string())
        }
    };
    // What the user wrote is not given up for something that can not be read.
    match pins(&new)? {
        Some((pins, _)) if pins == wanted => Ok((pins, new)),
        _ => Err(NotWritten::Mistake("dock.pinned is written in a way that can not be changed".into())),
    }
}

fn mistake(error: toml_edit::TomlError) -> NotWritten {
    NotWritten::Mistake(error.to_string())
}

/// The pins in a file, if it has any, and where.
fn pins(text: &str) -> Result<Option<(Vec<String>, List)>, NotWritten> {
    let file = Document::parse(text).map_err(mistake)?;
    let Some(dock) = file.get("dock") else { return Ok(None) };
    let no = |what: &str| NotWritten::Mistake(format!("{what}, so nothing is written over it"));
    let dock: &dyn TableLike = dock.as_table_like().ok_or_else(|| no("dock is no table"))?;
    let Some(pinned) = dock.get("pinned") else { return Ok(None) };
    let array = pinned.as_array().ok_or_else(|| no("dock.pinned is no list"))?;
    let pins: Option<Vec<_>> = array.iter().map(|pin| pin.as_str().map(str::to_owned)).collect();
    let list = List::new(text, pinned.span(), array.iter().map(|pin| pin.span()));
    Ok(Some((pins.ok_or_else(|| no("dock.pinned is no list of names"))?, list.ok_or_else(|| no("dock.pinned"))?)))
}

/// A text with other lines in one place, where all the others end as they did.
fn with_line_ends_of(before: &str, after: &str) -> String {
    let bare = |line: &str| line.trim_end_matches(['\r', '\n']).to_owned();
    let (old, new): (Vec<_>, Vec<_>) = (before.split_inclusive('\n').collect(), after.split_inclusive('\n').collect());
    let same = |(a, b): &(&&str, &&str)| bare(a) == bare(b);
    let first = old.iter().zip(&new).take_while(same).count();
    let most = old.len().min(new.len()) - first;
    let last = old.iter().rev().zip(new.iter().rev()).take(most).take_while(same).count();
    let end = line_end(before);
    let between = new[first..new.len() - last].iter().map(|line| format!("{}{end}", bare(line)));
    let mut text = old[..first].concat();
    // The last line of a file may have no end.
    if first > 0 && !text.ends_with('\n') {
        text.push_str(end);
    }
    text.extend(between);
    text + &old[old.len() - last..].concat()
}

/// How the lines of a text end.
fn line_end(text: &str) -> &'static str {
    if text.split_inclusive('\n').next().is_some_and(|line| line.ends_with("\r\n")) { "\r\n" } else { "\n" }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    fn put(id: &str, before: Option<&str>) -> PinChange {
        PinChange::Put { id: id.into(), before: before.map(Into::into) }
    }

    fn take(id: &str) -> PinChange {
        PinChange::Take(id.into())
    }

    fn strings(pins: &[&str]) -> Vec<String> {
        pins.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn a_pin_goes_before_another_or_to_the_end() {
        let pins = strings(&["a", "gone", "b.desktop", "c"]);
        for (change, after) in [
            (put("c", Some("b")), ["a", "gone", "c", "b.desktop"].as_slice()),
            (put("b", Some("a")), &["b.desktop", "a", "gone", "c"]),
            (put("a", None), &["gone", "b.desktop", "c", "a"]),
            (put("new", Some("a")), &["new", "a", "gone", "b.desktop", "c"]),
            (put("new", Some("other")), &["a", "gone", "b.desktop", "c", "new"]),
            (put("c", None), &["a", "gone", "b.desktop", "c"]),
            (take("b"), &["a", "gone", "c"]),
            (take("other"), &["a", "gone", "b.desktop", "c"]),
        ] {
            assert_eq!(change.of(&pins), after, "{change:?}");
        }
        assert_eq!(put("a", None).of(&strings(&["a", "b", "a.desktop"])), ["b", "a"]);
    }

    #[test]
    fn only_the_app_that_changed_is_another_one() {
        for (before, change, after) in [
            ("", put("c", None), "[dock]\npinned = [\"x\", \"y\", \"c\"]\n"),
            ("dock.running = false\n", take("x"), "dock.running = false\ndock.pinned = [\"y\"]\n"),
            (
                "# Mine\r\n[dock]\r\nrunning = false\r\n\r\n[fonts]\r\nscale = 1.5",
                take("y"),
                "# Mine\r\n[dock]\r\nrunning = false\r\npinned = [\"x\"]\r\n\r\n[fonts]\r\nscale = 1.5",
            ),
            (
                "# Mine\n[dock]\npinned = [ 'a',\"b\" ] # few\n\n[fonts]\nscale = 1.5",
                put("c", None),
                "# Mine\n[dock]\npinned = [ 'a',\"b\", \"c\" ] # few\n\n[fonts]\nscale = 1.5",
            ),
            ("dock = { pinned = [\"a\", 'b'] }", put("b", Some("a")), "dock = { pinned = ['b', \"a\"] }"),
            ("[dock]\npinned = []", put("a", None), "[dock]\npinned = [\"a\"]"),
            ("# Mine\n[dock]\n# Why\npinned = [\"a\"]\n", take("a"), "# Mine\n[dock]\n# Why\npinned = []\n"),
        ] {
            let (_, written) = with_pin(before, &change, &strings(&["x", "y"])).unwrap();
            assert_eq!(written, after);
        }
    }

    #[test]
    fn a_list_on_several_lines_keeps_its_comments_and_its_line_ends() {
        let list = "[dock]\npinned = [ # all\n  # Work\n  \"a\", # first\n  \"b\",\n\n  # Play\n  \"c\" # last\n]\n";
        for (change, after) in [
            (put("n", None), "# all\n  # Work\n  \"a\", # first\n  \"b\",\n\n  # Play\n  \"c\", # last\n  \"n\"\n"),
            (
                put("n", Some("a")),
                "# all\n  \"n\",\n  # Work\n  \"a\", # first\n  \"b\",\n\n  # Play\n  \"c\" # last\n",
            ),
            (put("a", None), "# all\n  # Work\n  \"b\",\n\n  # Play\n  \"c\", # last\n  \"a\" # first\n"),
            (put("c", Some("b")), "# all\n  # Work\n  \"a\", # first\n  \"c\", # last\n  \"b\"\n\n  # Play\n"),
            (take("b"), "# all\n  # Work\n  \"a\", # first\n\n  # Play\n  \"c\" # last\n"),
            (take("c"), "# all\n  # Work\n  \"a\", # first\n  \"b\"\n\n  # Play\n"),
        ] {
            for end in ["\n", "\r\n"] {
                let written = with_pin(&list.replace('\n', end), &change, &[]).unwrap().1;
                assert_eq!(written, format!("[dock]\npinned = [ {after}]\n").replace('\n', end), "{change:?}");
            }
        }
        // Where a comment ends one of the lines, nothing may come after it on the same.
        for list in
            ["[\"a\", # x\n\"b\"]", "[ # x\n\"a\", \"b\"]", "[\n\"a\", \"b\", # x\n]", "[\"a\" # x\n, \"b\" # y\n,]"]
        {
            for change in [take("a"), take("b"), put("b", Some("a")), put("n", Some("a")), put("n", Some("b"))] {
                let written = with_pin(&format!("dock.pinned = {list}"), &change, &[]).unwrap().0;
                assert_eq!(written, change.of(&strings(&["a", "b"])));
            }
        }
    }

    #[test]
    fn what_is_no_list_of_names_is_not_written_over() {
        for text in ["dock = 3", "[dock", "[dock]\npinned = \"a\"", "[dock]\npinned = [\"a\", 1]"] {
            with_pin(text, &put("c", None), &[]).unwrap_err();
        }
        let elsewhere = "[dock]\npinned = [\"mine.A\"]\nrunning = 3\n[dock2]\n";
        assert_eq!(with_pin(elsewhere, &put("c", None), &strings(&["x"])).unwrap().0, ["mine.A", "c"]);
    }

    #[test]
    fn a_link_stays_a_link_and_one_to_nothing_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let [link, real] = ["settings.toml", "dotfiles.toml"].map(|name| dir.path().join(name));
        fs::write(&real, "[fonts]\nscale = 2.0\n").unwrap();
        fs::set_permissions(&real, Permissions::from_mode(0o640)).unwrap();
        symlink(&real, &link).unwrap();
        write_pin(&link, &put("org.b.Two", None), &[]).unwrap();
        assert!(link.is_symlink() && fs::read_to_string(&real).unwrap().contains("org.b.Two"));
        assert_eq!(real.metadata().unwrap().permissions().mode() & 0o777, 0o640);

        fs::remove_file(&real).unwrap();
        write_pin(&link, &put("a", None), &[]).unwrap_err();
        assert!(link.is_symlink() && !real.exists());
        let new = dir.path().join("new/dwerg/settings.toml");
        assert_eq!(write_pin(&new, &put("a", None), &strings(&["b"])).unwrap(), ["b", "a"]);
        assert_eq!(fs::read_dir(new.parent().unwrap()).unwrap().count(), 1, "nothing is left beside it");
    }

    #[test]
    fn two_that_write_at_once_both_have_their_pins() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.toml");
        let rest = "# A line that stays.\n".repeat(2000);
        fs::write(&file, format!("{rest}[dock]\npinned = [\"mine\"]\n")).unwrap();
        std::thread::scope(|scope| {
            for writer in 0..2 {
                let file = &file;
                scope.spawn(move || {
                    for i in 0..25 {
                        write_pin(file, &put(&format!("app.{writer}.{i}"), None), &[]).unwrap();
                    }
                });
            }
        });
        let text = fs::read_to_string(&file).unwrap();
        assert!(text.starts_with(&rest));
        assert_eq!(pins(&text).unwrap().unwrap().0.len(), 51);
    }
}
