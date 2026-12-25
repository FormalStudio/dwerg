//! The pinned apps, of which the dash changes one at a time.

use std::path::Path;

use toml::Value;

use crate::write::{NotWritten, write};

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

impl PinChange {
    /// The pins with this change.
    pub fn of(&self, pins: &[String]) -> Vec<String> {
        let (Self::Put { id, .. } | Self::Take(id)) = self;
        let is = |id: &str, pin: &str| of_pin(pin) == of_pin(id);
        let mut others: Vec<_> = pins.iter().filter(|pin| !is(id, pin)).cloned().collect();
        if let Self::Put { before, .. } = self {
            let at = before.as_ref().and_then(|before| others.iter().position(|pin| is(before, pin)));
            // One that is there stays as it is written.
            let pin = pins.iter().find(|pin| is(id, pin)).unwrap_or(id).clone();
            others.insert(at.unwrap_or(others.len()), pin);
        }
        others
    }
}

/// Makes a change in the list of pinned apps that is in the user's file now, and returns that list. `unsaid` are the
/// pins where the file says nothing of them.
pub fn write_pin(file: &Path, change: &PinChange, unsaid: &[String]) -> Result<Vec<String>, NotWritten> {
    let mut pins = Vec::new();
    write(file, "dock.pinned", |said| {
        let now = said.clone().and_then(|said| said.try_into().ok()).unwrap_or_else(|| unsaid.to_vec());
        pins = change.of(&now);
        if pins == now { said } else { Some(Value::from(pins.clone())) }
    })?;
    Ok(pins)
}

#[cfg(test)]
mod tests {
    use std::fs;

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

    /// The pins and the text of a file with a change.
    fn with_pin(text: &str, change: &PinChange, unsaid: &[String]) -> Result<(Vec<String>, String), NotWritten> {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.toml");
        fs::write(&file, text).unwrap();
        let pins = write_pin(&file, change, unsaid)?;
        Ok((pins, fs::read_to_string(&file).unwrap()))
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
    fn a_long_list_changes_and_keeps_its_comments() {
        let pins: Vec<_> = (0..5000).map(|pin| format!("app{pin}")).collect();
        let text = format!(
            "[dock]\npinned = [\n{}]\n",
            pins.iter().map(|pin| format!("  '{pin}', # {pin}\n")).collect::<String>()
        );
        for change in [put("app0", None), put("app4999", Some("app0")), put("n", Some("app2500")), take("app2500")] {
            let (now, after) = with_pin(&text, &change, &[]).unwrap();
            assert_eq!(now, change.of(&pins));
            assert!(after.contains("  'app4999', # app4999\n") && after.contains("  'app0', # app0\n"));
        }
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.toml");
        fs::write(&file, &text).unwrap();
        let other = Value::from(pins.iter().rev().cloned().collect::<Vec<_>>());
        assert_eq!(write(&file, "dock.pinned", |_| Some(other.clone())).unwrap(), Some(other));
    }

    #[test]
    fn what_is_no_list_of_names_counts_as_none() {
        for text in ["[dock", "dock = 3", "[[dock]]"] {
            with_pin(text, &put("c", None), &[]).unwrap_err();
        }
        for text in ["[dock]\npinned = \"a\"", "[dock]\npinned = [\"a\", 1]"] {
            assert_eq!(with_pin(text, &put("c", None), &strings(&["x"])).unwrap().0, ["x", "c"]);
        }
        let elsewhere = "[dock]\npinned = [\"mine.A\"]\nrunning = 3\n[dock2]\n";
        assert_eq!(with_pin(elsewhere, &put("c", None), &strings(&["x"])).unwrap().0, ["mine.A", "c"]);
    }
}
