//! Every setting there is, written into files and read back, and files that are edited at random.

#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

use std::{collections::BTreeMap, fs, ops::Range, path::Path};

use dwerg_settings::{Form, Kind, Origin, Record, Settings, Waits, records, write};
use toml::{
    Spanned, Table, Value,
    de::{DeTable, DeValue},
};

/// Numbers that are the same in each run.
struct Random(u64);

impl Random {
    fn below(&mut self, end: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % end as u64) as usize
    }

    fn of<'a, T>(&mut self, all: &'a [T]) -> &'a T {
        &all[self.below(all.len())]
    }
}

/// Some value of a kind.
fn value(kind: &Kind, range: Option<(f64, f64)>, random: &mut Random) -> Value {
    let (least, most) = range.unwrap_or((0., 1000.));
    match kind {
        Kind::Switch => (random.below(2) == 0).into(),
        Kind::Whole => (least as i64 + random.below((most - least) as usize + 1) as i64).into(),
        Kind::Number => ((least * 10. + random.below(((most - least) * 10.) as usize + 1) as f64) / 10.).into(),
        Kind::Text | Kind::File => {
            (*random.of(&["", "org.a.B", "it's", "a \"b\"", "# no\tcomment", "ñ, [é]", "\\", "two\nlines"])).into()
        }
        Kind::Times => (*random.of(&["20:00-06:00", "09:30-17:05"])).into(),
        Kind::Size => (*random.of(&["2560x1440", "640x480"])).into(),
        Kind::Place => vec![random.below(9) as i64 * 100 - 400, random.below(9) as i64].into(),
        Kind::Colour => (*random.of(&["#36363a", "#00000080"])).into(),
        Kind::Shortcut => (*random.of(&["Super+Shift+Left", "Print", "Super++"])).into(),
        Kind::Command => (*random.of(&["foot", "sh -c 'echo a # b'"])).into(),
        Kind::KeyboardLayout => (*random.of(&["es", "us(intl)"])).into(),
        Kind::KeyboardOption => "caps:escape".into(),
        Kind::Choice(choices) => random.of(choices).value.into(),
        Kind::Either(kinds) => {
            let kind = random.below(kinds.len());
            value(&kinds[kind], range, random)
        }
        Kind::List(form) => {
            // A list of tables without one is not in the file.
            let count = random.below(5).max(matches!(form.kind, Kind::Table(_)).into());
            (0..count).map(|_| value(&form.kind, range, random)).collect::<Vec<_>>().into()
        }
        Kind::Map(form) => {
            let names = ["bar", "a.b", "two words"];
            let one = |name: &&str| ((*name).to_owned(), value(&form.kind, range, random));
            Table::from_iter(names.iter().map(one)).into()
        }
        Kind::Table(fields) => {
            let mut table = Table::new();
            for field in fields {
                if random.below(2) == 0 {
                    let range = field.about.and_then(|about| about.more.range);
                    table.insert(field.name.clone(), value(&field.form.kind, range, random));
                }
            }
            table.into()
        }
    }
}

fn some(Record { form: Form { kind, .. }, about, .. }: &Record, random: &mut Random) -> Value {
    value(kind, about.more.range, random)
}

/// A key with a name in place of the star.
fn key(record: &Record, random: &mut Random) -> String {
    record.key.replace('*', random.of(&["plain", "\"org.example.Notes\"", "'two words'"]))
}

fn read(file: &Path) -> Settings {
    let text = fs::read_to_string(file).unwrap();
    Settings::from_layers([(Origin::User, text)], &Settings::default()).0
}

/// The rows of the roadmap, each with whether its package is done.
fn packages(roadmap: &str) -> BTreeMap<&str, bool> {
    let cells = roadmap.lines().filter_map(|line| line.strip_prefix("| ")?.split(" | ").next());
    cells.filter_map(|cell| Some((cell.split(' ').next()?, cell.contains("**done**")))).collect()
}

#[test]
fn a_setting_waits_for_a_package_only_until_that_is_done() {
    let rows = "| WP | Owns |\n| 2K lock, **done** | `a` **done** |\n| 3E power | when 2K is **done** |\n";
    assert_eq!(packages(rows), BTreeMap::from([("WP", false), ("2K", true), ("3E", false)]));
    let packages = packages(include_str!("../../../docs/ROADMAP.md"));
    for Record { key, about, .. } in records() {
        if let Some(Waits::For(package)) = about.more.waits {
            assert_eq!(packages.get(package), Some(&false), "{key} waits for {package}");
        }
    }
    let reference = dwerg_settings::reference();
    assert!(reference.contains("| not yet: 3E | "), "{reference}");
}

#[test]
fn every_key_goes_into_a_file_and_comes_back() {
    let dir = tempfile::tempdir().unwrap();
    let mut random = Random(0x2545_f491_4f6c_dd1d);
    for (number, record) in records().iter().enumerate() {
        let file = dir.path().join(format!("{number}.toml"));
        let key = key(record, &mut random);
        for _ in 0..12 {
            let new = some(record, &mut random);
            write(&file, &key, |_| Some(new.clone())).unwrap_or_else(|error| panic!("{key} = {new}: {error}"));
            let text = fs::read_to_string(&file).unwrap();
            let (settings, mut mistakes) = Settings::from_layers([(Origin::User, text)], &Settings::default());
            // One that is only half made is told of, and stays.
            mistakes.retain(|_| {
                ![
                    "keys.command",
                    "input.device",
                    "keyboard.layouts",
                    "windows.rule",
                    "workspaces.layout",
                    "workspaces.pin",
                ]
                .contains(&&*key)
            });
            assert_eq!((mistakes, settings.value(&key)), (vec![], Some(new)), "{key}");
            assert_eq!(settings.origin(&key), &Origin::User);
        }
        write(&file, &key, |_| None).unwrap();
        let settings = read(&file);
        assert_eq!((settings.value(&key), settings.origin(&key)), (record.default.clone(), &Origin::Default), "{key}");
    }
}

#[test]
fn every_record_says_what_the_settings_app_needs() {
    for Record { key, help, form, default, about } in records() {
        assert!(!help.is_empty() && help.ends_with(['.', '`']), "{key}: {help:?}");
        assert!(!about.label.is_empty() && !about.label.ends_with('.'), "{key}");
        for name in about.more.gnome {
            assert!(name.split(' ').count() == 2 && name.contains('.'), "{key}: {name:?} is no schema with a key");
        }
        let same = records().iter().filter(|record| record.key == *key).count();
        assert_eq!(same, 1, "{key} is there twice");
        if let Some(default) = default.as_ref().filter(|_| !key.contains('*')) {
            let mut file = Value::Table(Table::new());
            for part in key.split('.').rev() {
                let inner = if file.as_table().is_some_and(Table::is_empty) { default.clone() } else { file };
                file = Table::from_iter([(part.to_owned(), inner)]).into();
            }
            let (_, mistakes) =
                Settings::from_layers([(Origin::User, toml::to_string(&file).unwrap())], &Settings::default());
            assert_eq!(mistakes, [], "the default of {key}, {:?}", form.kind);
        }
    }
}

#[test]
fn a_wrong_value_of_any_form_is_written_over_and_reset() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.toml");
    let mut random = Random(0x2545_f491_4f6c_dd1d);
    for record in records() {
        let key = record.key.replace('*', "plain");
        let (above, last) = key.rsplit_once('.').unwrap_or(("", &key));
        let in_its_section = [
            format!("{above} = {{ {last}.x = 1, {last}.y.z = 2 }}"),
            format!("{above} = {{ {last} = {{ x.y = 1 }} }}"),
            format!("[{above}]\n{last}.x = 1\n{last}.y = 2"),
        ];
        let anywhere = [
            format!("{key}.x = 1"),
            format!("{key} = {{ x = 1 }} # why"),
            format!("[{key}]\n# why\nx = 1\ny.z = 2"),
            format!("[{key}.x]\ny = 1"),
            format!("[[{key}]]\nx = 1\n[[{key}]]"),
            format!("{key} = [[1], 'a']"),
            format!("{key} = 1979-05-27"),
        ];
        for wrong in in_its_section.into_iter().filter(|_| !above.is_empty()).chain(anywhere) {
            let text = format!("# Mine\n{wrong}\n[unknown]\nx = 1\n");
            for new in [Some(some(record, &mut random)), None] {
                fs::write(&file, &text).unwrap();
                write(&file, &key, |_| new.clone())
                    .unwrap_or_else(|error| panic!("{key} = {new:?}: {error} in\n{text}"));
                let after = fs::read_to_string(&file).unwrap();
                let wanted = new.clone().or_else(|| record.default.clone());
                assert_eq!(read(&file).value(&key), wanted, "{key} = {new:?} in\n{text}\nis\n{after}");
                assert_eq!(others(&text, &key), others(&after, &key), "{key} = {new:?}");
                assert!(after.starts_with("# Mine\n"), "{after}");
                assert!(new.is_some() || !after.contains(last), "{after}");
            }
        }
    }
}

#[test]
fn what_is_no_table_above_a_key_is_never_removed() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.toml");
    let mut random = Random(0x2545_f491_4f6c_dd1d);
    for record in records() {
        let key = record.key.replace('*', "plain");
        let Some((above, last)) = key.rsplit_once('.') else { continue };
        for wrong in
            [format!("{above} = 3"), format!("[[{above}]]\n{last} = 'mine'\n[[{above}]]"), format!("{above} = [{{}}]")]
        {
            let text = format!("# Mine\n{wrong}\n");
            fs::write(&file, &text).unwrap();
            for new in [Some(some(record, &mut random)), None] {
                let error = write(&file, &key, |_| new.clone()).unwrap_err().to_string();
                assert!(error.contains("line 2") && error.contains("it has to be a table"), "{key}: {error}");
                assert_eq!(fs::read_to_string(&file).unwrap(), text);
            }
        }
    }
}

/// Files as people have them, with mistakes that are not the writer's to put right.
const FILES: [&str; 5] = [
    "\n",
    "# Mine\n\n[appearance]\nblur = 0.5 # calm\nicons = 3 # wrong\n# colours\n[appearance.colours]\nbar = \"#000000\"\n\n\
     [unknown] # nobody's\nx = [1, # one\n 2]\n\n[[unknown.list]]\na = nan\n[[unknown.list]]\na = 1\n\n# The end",
    "dock.pinned = [ # all\n  \"a\", # first\n\n  # Play\n  'b', \"c\" # last\n]\ndock.running = 'no'\nclock.date = true\n\n\
     [apps.plain]\n# A game\ngame = true\n[bar] # top\nleft = [\"clock\"]\n",
    "bar = { left = [\"a\", 'b'], center = [] } # inline\nclock = { date = 1 }\n\n[fonts]\n  # indented\n  scale = 1.5\n",
    "\u{feff}[bar]\r\nleft = [\r\n  \"a\", # x\r\n  \"b\"\r\n]\r\n\r\n[apps.\"org.example.Notes\"]\r\ngame = false # no",
];

/// The comments of a file, which are the text after a `#` that is outside of quotes.
fn comments(text: &str) -> Vec<&str> {
    text.lines()
        .filter_map(|line| {
            let mut quote = None;
            let at = line.char_indices().find(|(_, c)| {
                match quote {
                    Some(open) if open == *c => quote = None,
                    None if matches!(c, '"' | '\'') => quote = Some(*c),
                    _ => {}
                }
                quote.is_none() && *c == '#'
            })?;
            Some(line[at.0..].trim_end())
        })
        .collect()
}

/// The names in a key.
fn names(key: &str) -> Vec<String> {
    let mut value: Value = format!("{key} = 0").parse::<Table>().unwrap().into();
    let mut names = Vec::new();
    while let Value::Table(table) = value {
        let (name, below) = table.into_iter().next().unwrap();
        names.push(name);
        value = below;
    }
    names
}

/// What a file says besides one key.
fn others(text: &str, key: &str) -> String {
    let mut table: Table = text.trim_start_matches('\u{feff}').parse().unwrap();
    let key = names(key);
    fn take(table: &mut Table, path: &[String]) {
        if let [first, rest @ ..] = path {
            if rest.is_empty() {
                table.remove(first);
            } else if let Some(Value::Table(below)) = table.get_mut(first) {
                take(below, rest);
            }
            if table.get(first).and_then(Value::as_table).is_some_and(Table::is_empty) {
                table.remove(first);
            }
        }
    }
    take(&mut table, &key);
    table.to_string()
}

/// Whether a text is the other one with something more in one place of it.
fn is_more(old: &str, new: &str) -> bool {
    let first = old.bytes().zip(new.bytes()).take_while(|(a, b)| a == b).count();
    old.len() <= new.len() && new.as_bytes().ends_with(&old.as_bytes()[first..])
}

/// The end of a value. The place of a table with a header is only that header.
fn end(value: &Spanned<DeValue<'_>>) -> usize {
    let below = match value.get_ref() {
        DeValue::Array(all) => all.iter().map(end).max(),
        DeValue::Table(table) => table.values().map(end).max(),
        _ => None,
    };
    below.unwrap_or(0).max(value.span().end)
}

/// The lines of a key and its value, or of what is there in the place of the table that it is in.
fn place(text: &str, names: &[String]) -> Range<usize> {
    let file = DeTable::parse(text).unwrap();
    let (mut table, mut place) = (file.get_ref(), 0..0);
    for name in names {
        let Some((key, value)) = table.get_key_value(&**name) else { break };
        place = key.span().start..end(value);
        match value.get_ref() {
            DeValue::Table(below) => table = below,
            _ => break,
        }
    }
    let start = text[..place.start].rfind('\n').map_or(0, |at| at + 1);
    start..text[place.end..].find('\n').map_or(text.len(), |at| place.end + at + 1)
}

/// Removing the last table also takes away one empty separator line above its header.
fn removed_last_table(before: &str, after: &str, own: Range<usize>) -> bool {
    if own.end != before.len() || !before[own.clone()].trim_start().starts_with("[[") {
        return false;
    }
    matches!(before[..own.start].strip_prefix(after), Some(end @ ("\n" | "\r\n")) if after.ends_with(end))
}

#[test]
fn removing_the_last_device_takes_only_its_blank_separator() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.toml");
    for end in ["\n", "\r\n"] {
        let prefix = format!("\u{feff}[appearance]{end}icons = \"\" # keep{end}");
        for gap in ["", end] {
            let before = format!("{prefix}{gap}[[input.device]]{end}name = \"Pad\"{end}speed = 0.0");
            fs::write(&file, &before).unwrap();
            write(&file, "input.device", |_| None).unwrap();
            let after = fs::read_to_string(&file).unwrap();
            assert_eq!(after, prefix);
            let own = place(&before, &names("input.device"));
            assert_eq!(removed_last_table(&before, &after, own), !gap.is_empty());
        }
    }
}

#[test]
fn a_file_edited_at_random_changes_in_one_key_at_a_time() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.toml");
    let mut random = Random(0x9e37_79b9_7f4a_7c15);
    for round in 0..100 {
        fs::write(&file, FILES[round % FILES.len()]).unwrap();
        for _ in 0..12 {
            let before = fs::read_to_string(&file).unwrap();
            // The keys with a mistake are few among all.
            let wrong = ["appearance.icons", "dock.running", "clock.date"];
            let known = random.below(8) == 0;
            let name = *random.of(&wrong);
            let record = records().iter().find(|record| known && record.key == name);
            let record = record.unwrap_or_else(|| random.of(records()));
            let key = key(record, &mut random);
            let new = (random.below(4) > 0).then(|| some(record, &mut random));
            write(&file, &key, |_| new.clone()).unwrap_or_else(|error| panic!("{key} = {new:?}: {error}\n{before}"));
            let after = fs::read_to_string(&file).unwrap();
            let context = format!("{key} = {new:?} in\n{before}\nis\n{after}");
            assert_eq!(others(&before, &key), others(&after, &key), "{context}");
            let wanted = new.clone().or_else(|| record.default.clone());
            assert_eq!(read(&file).value(&key), wanted, "{context}");
            if !matches!(record.form.kind, Kind::Map(_)) {
                // Either a line came between two others, or the key's own lines are other ones.
                let own = place(&before, &names(&key));
                let at_own = after.starts_with(&before[..own.start]) && after.ends_with(&before[own.end..]);
                let removed = new.is_none() && removed_last_table(&before, &after, own.clone());
                assert!(is_more(&before, &after) || at_own || removed, "{own:?} {context}");
            }
            // A comment goes only with a value it is beside.
            let (old, now) = (comments(&before), comments(&after));
            assert!(now.len() <= old.len() && old.len() - now.len() <= 5, "{context}");
            assert!(now.iter().all(|comment| old.contains(comment)), "{context}");
            if after.contains("\r\n") && before.starts_with('\u{feff}') {
                assert_eq!(after.matches('\n').count(), after.matches("\r\n").count(), "{context}");
            }
        }
    }
}

#[test]
fn two_who_edit_a_file_at_random_at_once_lose_nothing_of_each_other() {
    let dir = tempfile::tempdir().unwrap();
    for (round, before) in FILES.iter().enumerate() {
        let file = dir.path().join(format!("{round}.toml"));
        fs::write(&file, before).unwrap();
        // A key with a mistake is refused, whoever writes it.
        let mistakes = Settings::from_layers([(Origin::User, (*before).into())], &Settings::default()).1;
        let keys: Vec<_> = records().iter().filter(|r| mistakes.iter().all(|m| m.key != r.key)).collect();
        let edit = &|own: usize| {
            let mut random = Random(0x9e37_79b9 + (round * 2 + own) as u64);
            let keys: Vec<_> = keys.iter().skip(own).step_by(2).collect();
            let mut last = std::collections::BTreeMap::new();
            for _ in 0..80 {
                let record = random.of(&keys);
                // Each has a name of its own for what the user names.
                let key = record.key.replace('*', ["one", "\"org.example.Two\""][own]);
                let new = (random.below(4) > 0).then(|| some(record, &mut random));
                write(&file, &key, |_| new.clone()).unwrap();
                last.insert(key, new.or_else(|| record.default.clone()));
            }
            last
        };
        let [mut last, other] = std::thread::scope(|both| {
            [0, 1].map(|own| both.spawn(move || edit(own))).map(|writer| writer.join().unwrap())
        });
        last.extend(other);
        let settings = read(&file);
        for (key, value) in last {
            assert_eq!(settings.value(&key), value, "{key} in file {round}");
        }
    }
}
