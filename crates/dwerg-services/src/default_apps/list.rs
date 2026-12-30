//! A `mimeapps.list`: read whole, and written a line at a time.

use std::collections::BTreeMap;

/// The apps that open something, the best first.
pub(super) const DEFAULT: &str = "Default Applications";
/// Those that can open it as well, beside those that say so themselves.
pub(super) const ADDED: &str = "Added Associations";
/// Those that are not to, though they say that they can.
pub(super) const REMOVED: &str = "Removed Associations";

/// What is in one, by group and type: the names of desktop files without their ending.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct List(BTreeMap<String, BTreeMap<String, Vec<String>>>);

impl List {
    pub(super) fn read(text: &str) -> Self {
        let mut list = Self::default();
        let mut group = String::new();
        for line in text.lines() {
            if let Some(name) = title(line) {
                name.clone_into(&mut group);
            } else if let Some((key, value)) = pair(line) {
                let ids = value.split(';').map(str::trim).filter_map(|id| id.strip_suffix(".desktop"));
                list.0.entry(group.clone()).or_default().insert(key.to_owned(), ids.map(Into::into).collect());
            }
        }
        list
    }

    pub(super) fn of(&self, group: &str, kind: &str) -> impl Iterator<Item = &str> {
        self.0.get(group).and_then(|group| group.get(kind)).into_iter().flatten().map(String::as_str)
    }

    /// The types that it has something about.
    pub(super) fn types(&self) -> impl Iterator<Item = &str> {
        self.0.values().flat_map(BTreeMap::keys).map(String::as_str)
    }
}

fn title(line: &str) -> Option<&str> {
    line.trim().strip_prefix('[')?.strip_suffix(']')
}

fn pair(line: &str) -> Option<(&str, &str)> {
    let (key, value) = line.split_once('=')?;
    Some((key.trim(), value)).filter(|(key, _)| !key.is_empty() && !key.starts_with('#'))
}

/// The text with these apps for a type in a group, or without the line when there are none. All other lines stay as they
/// are, also those that nobody knows.
pub(super) fn put(text: &str, group: &str, kind: &str, ids: Vec<String>) -> String {
    let new = (!ids.is_empty())
        .then(|| format!("{kind}={}", ids.iter().map(|id| format!("{id}.desktop;")).collect::<String>()));
    let mut lines = Vec::<String>::new();
    let (mut is_in, mut new) = (false, new);
    // Where a line of the group goes that is not there yet.
    let mut end = None;
    for line in text.lines() {
        if let Some(name) = title(line) {
            is_in = name == group;
        } else if is_in && pair(line).is_some_and(|(key, _)| key == kind) {
            // One that is there twice counts once.
            lines.extend(new.take());
            end = Some(lines.len());
            continue;
        }
        lines.push(line.to_owned());
        if is_in && !line.trim().is_empty() {
            end = Some(lines.len());
        }
    }
    match (new, end) {
        (Some(new), Some(end)) => lines.insert(end, new),
        (Some(new), None) => {
            if lines.last().is_some_and(|line| !line.trim().is_empty()) {
                lines.push(String::new());
            }
            lines.extend([format!("[{group}]"), new]);
        }
        (None, _) => {}
    }
    lines.into_iter().map(|line| line + "\n").collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "# by hand\n[Default Applications]\ntext/html=firefox.desktop\nimage/png=eog.desktop;gimp.desktop;\n\n\
                        [Something Else]\ntext/html=kept\nno pair\n";

    #[test]
    fn a_line_is_changed_added_or_taken_out_and_the_others_stay() {
        let put = |text: &str, group, kind, ids: &[&str]| {
            super::put(text, group, kind, ids.iter().map(|id| (*id).to_owned()).collect())
        };
        let changed = put(TEXT, DEFAULT, "text/html", &["chromium"]);
        assert_eq!(changed, TEXT.replace("firefox.desktop", "chromium.desktop;"));
        let added = put(TEXT, DEFAULT, "audio/mpeg", &["mpv", "vlc"]);
        assert_eq!(added, TEXT.replace("gimp.desktop;\n", "gimp.desktop;\naudio/mpeg=mpv.desktop;vlc.desktop;\n"));
        assert_eq!(put(&added, DEFAULT, "audio/mpeg", &[]), TEXT);
        assert_eq!(put(TEXT, REMOVED, "text/html", &[]), TEXT);
        assert_eq!(put(TEXT, ADDED, "a/b", &["c"]), format!("{TEXT}\n[Added Associations]\na/b=c.desktop;\n"));
        assert_eq!(put("", DEFAULT, "a/b", &["c"]), "[Default Applications]\na/b=c.desktop;\n");
        let twice = "[Default Applications]\na/b=1.desktop\nc/d=2.desktop\na/b=3.desktop\n";
        assert_eq!(put(twice, DEFAULT, "a/b", &["4"]), "[Default Applications]\na/b=4.desktop;\nc/d=2.desktop\n");
    }
}
