//! Changes one value in the text of a TOML file and leaves the rest of it as the user wrote it.

use std::collections::BTreeSet;

use toml::{Table, Value};
use toml_edit::{ArrayOfTables, Document, DocumentMut, InlineTable, Item, TableLike};

use crate::{check::Step, list::List};

/// Some editors begin a file with it.
const MARK: &str = "\u{feff}";

/// The text with another value at a place, or with none there. Nothing when the way it is written does not let that
/// happen without a change elsewhere.
pub(crate) fn with(text: &str, path: &[String], new: Option<&Value>) -> Option<String> {
    let (mark, text) = text.strip_prefix(MARK).map_or(("", text), |text| (MARK, text));
    let mut wanted: Table = text.parse().ok()?;
    put(&mut wanted, path, new)?;
    let mut steps: Vec<_> = path.iter().cloned().map(Step::Name).collect();
    let changed = change(text, &mut steps, new)?;
    let read = changed.parse().ok()?;
    same(&Value::Table(read), &Value::Table(wanted)).then(|| format!("{mark}{changed}"))
}

fn put(table: &mut Table, path: &[String], new: Option<&Value>) -> Option<()> {
    match (path, new) {
        ([last], Some(new)) => drop(table.insert(last.clone(), new.clone())),
        ([last], None) => drop(table.remove(last)),
        ([first, rest @ ..], _) => {
            put(table.entry(first).or_insert_with(|| Table::new().into()).as_table_mut()?, rest, new)?;
        }
        ([], _) => return None,
    }
    Some(())
}

/// Whether two values are one, where a table with nothing in it is as good as none.
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Table(a), Value::Table(b)) => {
            let names: BTreeSet<_> = a.keys().chain(b.keys()).collect();
            let none = Value::Table(Table::new());
            names.into_iter().all(|name| same(a.get(name).unwrap_or(&none), b.get(name).unwrap_or(&none)))
        }
        (Value::Array(a), Value::Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b)),
        (Value::Float(a), Value::Float(b)) => a == b || a.is_nan() && b.is_nan(),
        _ => a == b,
    }
}

/// The table at a place, whichever way it is written.
pub(crate) fn table<'a>(file: &'a Item, path: &[Step]) -> Option<&'a dyn TableLike> {
    let mut table = file.as_table_like()?;
    let mut path = path.iter().peekable();
    while let Some(Step::Name(name)) = path.next() {
        let item = table.get(name)?;
        table = match (path.next_if(|step| matches!(step, Step::At(_))), item) {
            (Some(Step::At(at)), Item::ArrayOfTables(tables)) => tables.get(*at)?,
            (Some(Step::At(at)), item) => item.as_array()?.get(*at)?.as_inline_table()?,
            _ => item.as_table_like()?,
        };
    }
    Some(table)
}

/// What the file says at a place.
fn value(text: &str, path: &[Step]) -> Option<Value> {
    path.iter().try_fold(Value::Table(text.parse().ok()?), |value, step| match step {
        Step::Name(name) => value.get(name).cloned(),
        Step::At(at) => value.get(*at).cloned(),
    })
}

fn change(text: &str, path: &mut Vec<Step>, new: Option<&Value>) -> Option<String> {
    let old = value(text, path);
    if old.as_ref() == new {
        return Some(text.to_owned());
    }
    let file = Document::parse(text).ok()?;
    let [tables @ .., Step::Name(last)] = &**path else { return None };
    let item = table(file.as_item(), tables).and_then(|table| table.get(last));
    match (item, old, new) {
        (None, _, Some(new)) => insert(text, path, new),
        (Some(Item::ArrayOfTables(all)), Some(Value::Array(old)), new) => {
            let new = new.map_or(Some(&[][..]), |new| new.as_array().map(Vec::as_slice))?;
            entries(text, path, (all, &old), new)
        }
        (Some(Item::Table(_)), Some(Value::Table(old)), None) => names(text, path, &old, &Table::new()),
        (Some(_), Some(Value::Table(old)), Some(Value::Table(new))) => names(text, path, &old, new),
        (Some(_), _, None) => remove(text, &file, path),
        (Some(Item::Value(toml_edit::Value::Array(list))), Some(Value::Array(old)), Some(Value::Array(new))) => {
            let list = List::new(text, list.span(), list.iter().map(toml_edit::Value::span))?;
            Some(list.with(text, old, new))
        }
        (Some(Item::Value(old)), _, Some(new)) => {
            let at = old.span()?;
            Some(format!("{}{}{}", &text[..at.start], on_one_line(new), &text[at.end..]))
        }
        _ => None,
    }
}

/// Changes what differs between two tables.
fn names(text: &str, path: &mut Vec<Step>, old: &Table, new: &Table) -> Option<String> {
    let mut text = text.to_owned();
    for name in old.keys().chain(new.keys().filter(|name| !old.contains_key(*name))) {
        if old.get(name) != new.get(name) {
            path.push(Step::Name(name.clone()));
            text = change(&text, path, new.get(name))?;
            path.pop();
        }
    }
    Some(text)
}

/// Changes a list where each value is a table under a header of its own.
fn entries(text: &str, path: &mut Vec<Step>, (all, old): (&ArrayOfTables, &[Value]), new: &[Value]) -> Option<String> {
    if old.len() > new.len() {
        let gone = (0..old.len()).find(|at| new.get(*at) != Some(&old[*at]))?;
        let table = all.get(gone)?;
        let mut lines = lines(text, table.span()?.start..end_of(table)?);
        // One empty line between two tables is enough.
        if text[..lines.start].ends_with("\n\n") && text[lines.end..].starts_with('\n') {
            lines.end += 1;
        }
        let text = format!("{}{}", &text[..lines.start], &text[lines.end..]);
        return change(&text, path, (!new.is_empty()).then(|| new.to_vec().into()).as_ref());
    }
    let mut text = text.to_owned();
    for (at, (old, new)) in old.iter().zip(new).enumerate() {
        path.push(Step::At(at));
        text = names(&text, path, old.as_table()?, new.as_table()?)?;
        path.pop();
    }
    if new.len() == old.len() {
        return Some(text);
    }
    let mut file: DocumentMut = text.parse().ok()?;
    let [tables @ .., Step::Name(last)] = &**path else { return None };
    let table = place(Place::Table(file.as_table_mut()), tables)?;
    let Place::Table(table) = table else { return None };
    let all = table.get_mut(last)?.as_array_of_tables_mut()?;
    for new in &new[old.len()..] {
        all.push(to_table(new.as_table()?)?);
    }
    Some(with_line_ends_of(&text, &file.to_string()))
}

/// Where the last thing that is written in a table ends.
fn end_of(table: &toml_edit::Table) -> Option<usize> {
    table.iter().try_fold(table.span()?.end, |end, (_, item)| {
        Some(end.max(match item {
            Item::Table(table) => end_of(table)?,
            Item::ArrayOfTables(all) => all.iter().map(end_of).collect::<Option<Vec<_>>>()?.into_iter().max()?,
            item => item.span()?.end,
        }))
    })
}

/// The whole lines that a part of a text is on.
fn lines(text: &str, part: std::ops::Range<usize>) -> std::ops::Range<usize> {
    let start = text[..part.start].rfind('\n').map_or(0, |at| at + 1);
    start..text[part.end..].find('\n').map_or(text.len(), |at| part.end + at + 1)
}

fn remove(text: &str, file: &Document<&str>, path: &[Step]) -> Option<String> {
    let [tables @ .., Step::Name(last)] = path else { return None };
    let inline = (1..=tables.len()).any(|to| {
        let [before @ .., Step::Name(name)] = &tables[..to] else { return false };
        table(file.as_item(), before).and_then(|table| table.get(name)).is_some_and(Item::is_value)
    });
    if inline {
        let mut file: DocumentMut = text.parse().ok()?;
        match place(Place::Table(file.as_table_mut()), tables)? {
            Place::Table(table) => drop(table.remove(last)),
            Place::Inline(table) => drop(table.remove(last)),
        }
        return Some(with_line_ends_of(text, &file.to_string()));
    }
    let (key, item) = table(file.as_item(), tables)?.get_key_value(last)?;
    let lines = lines(text, key.span()?.start..item.span()?.end);
    Some(format!("{}{}", &text[..lines.start], &text[lines.end..]))
}

/// A table that can be changed.
enum Place<'a> {
    Table(&'a mut toml_edit::Table),
    Inline(&'a mut InlineTable),
}

/// The table at a place, made if it is not there.
fn place<'a>(table: Place<'a>, path: &[Step]) -> Option<Place<'a>> {
    let (name, rest) = match path {
        [] => return Some(table),
        [Step::Name(name), rest @ ..] => (name, rest),
        [Step::At(_), ..] => return None,
    };
    let table = match table {
        Place::Table(table) => {
            // In `a.b = 1` the table is written in the key, and one beside `b` has to be as well.
            let dotted = table.is_dotted();
            let below = || {
                let mut below = toml_edit::Table::new();
                below.set_implicit(true);
                below.set_dotted(dotted);
                Item::Table(below)
            };
            match table.entry(name).or_insert_with(below) {
                Item::Table(table) => Place::Table(table),
                Item::Value(toml_edit::Value::InlineTable(table)) => Place::Inline(table),
                Item::ArrayOfTables(all) => {
                    let [Step::At(at), rest @ ..] = rest else { return None };
                    return place(Place::Table(all.get_mut(*at)?), rest);
                }
                _ => return None,
            }
        }
        Place::Inline(table) => Place::Inline(table.get_or_insert(name, InlineTable::new()).as_inline_table_mut()?),
    };
    place(table, rest)
}

/// Writes a value where there is none.
fn insert(text: &str, path: &[Step], new: &Value) -> Option<String> {
    let mut file: DocumentMut = text.parse().ok()?;
    if file.is_empty() && !text.trim().is_empty() {
        // The comments of a file that says nothing are its head, not its end.
        let end = line_end(text);
        let first = insert("", path, new)?.replace('\n', end);
        return Some(format!("{}{end}{end}{first}", text.trim_end()));
    }
    let [tables @ .., Step::Name(last)] = path else { return None };
    match place(Place::Table(file.as_table_mut()), tables)? {
        Place::Table(table) => drop(table.insert(last, to_item(new)?)),
        Place::Inline(table) => drop(table.insert(last, on_one_line(new).parse().ok()?)),
    }
    Some(with_line_ends_of(text, &file.to_string()))
}

/// A value as a person would write it: tables under headers, everything else on one line.
fn to_item(value: &Value) -> Option<Item> {
    Some(match value {
        Value::Table(table) => Item::Table(to_table(table)?),
        Value::Array(all) if !all.is_empty() && all.iter().all(Value::is_table) => {
            let tables = all.iter().filter_map(Value::as_table).map(to_table).collect::<Option<Vec<_>>>()?;
            Item::ArrayOfTables(tables.into_iter().collect())
        }
        value => Item::Value(on_one_line(value).parse().ok()?),
    })
}

fn to_table(table: &Table) -> Option<toml_edit::Table> {
    table.iter().map(|(name, value)| Some((name.clone(), to_item(value)?))).collect()
}

/// A value as text. The line ends in a text are written as `\\n`, so that they are not taken for those of the file.
pub(crate) fn on_one_line(value: &Value) -> String {
    match value {
        Value::String(text) if text.contains(char::is_control) => {
            let escape = |c: char| match c {
                '"' | '\\' => format!("\\{c}"),
                '\n' => "\\n".into(),
                '\t' => "\\t".into(),
                c if c.is_control() => format!("\\u{:04X}", u32::from(c)),
                c => c.into(),
            };
            format!("\"{}\"", text.chars().map(escape).collect::<String>())
        }
        Value::Array(all) => format!("[{}]", all.iter().map(on_one_line).collect::<Vec<_>>().join(", ")),
        Value::Table(table) if !table.is_empty() => {
            let one =
                |(name, value): (&String, &Value)| format!("{} = {}", toml_edit::Key::new(name), on_one_line(value));
            format!("{{ {} }}", table.iter().map(one).collect::<Vec<_>>().join(", "))
        }
        value => value.to_string(),
    }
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
    text += &old[old.len() - last..].concat();
    if !before.is_empty() && !before.ends_with('\n') {
        text.truncate(text.trim_end_matches(['\r', '\n']).len());
    }
    text
}

/// How the lines of a text end.
pub(crate) fn line_end(text: &str) -> &'static str {
    if text.split_inclusive('\n').next().is_some_and(|line| line.ends_with("\r\n")) { "\r\n" } else { "\n" }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RULES: &str = "# Mine\n[[windows.rule]]\napp = \"a\" # first\nspace = 1\n\n# Chat\n[[windows.rule]]\n\
                         app = \"b\"\n[windows.rule.match]\ntitle = \"x\"\n\n[[windows.rule]]\napp = \"c\"\n\n# The dock\n\
                         [dock]\nrunning = true\n";

    /// The file with other rules.
    fn rules(text: &str, change: impl FnOnce(&mut Vec<Value>)) -> String {
        let table: Table = text.parse().unwrap();
        let old = table.get("windows").and_then(|windows| windows.get("rule"));
        let mut all = old.map_or_else(Vec::new, |rules| rules.as_array().unwrap().clone());
        change(&mut all);
        let new = (!all.is_empty()).then_some(Value::Array(all));
        with(text, &["windows".into(), "rule".into()], new.as_ref()).unwrap()
    }

    fn rule(text: &str) -> Value {
        Value::Table(text.parse().unwrap())
    }

    #[test]
    fn the_comments_of_a_file_that_says_nothing_stay_at_its_head() {
        let first = |text| with(text, &["bar".into(), "hide".into()], Some(&"always".into())).unwrap();
        assert_eq!(first("# Mine\n"), "# Mine\n\n[bar]\nhide = \"always\"\n");
        assert_eq!(first("# Mine\r\n\r\n"), "# Mine\r\n\r\n[bar]\r\nhide = \"always\"\r\n");
        assert_eq!(first(""), "[bar]\nhide = \"always\"\n");
    }

    #[test]
    fn one_table_of_a_list_changes_and_the_others_stay() {
        let field = rules(RULES, |all| drop(all[0].as_table_mut().unwrap().insert("space".into(), 2.into())));
        assert_eq!(field, RULES.replace("space = 1", "space = 2"));
        let below = rules(RULES, |all| all[1]["match"]["title"] = "y".into());
        assert_eq!(below, RULES.replace("\"x\"", "\"y\""));
        let gone = rules(RULES, |all| drop(all.remove(1)));
        let block = "[[windows.rule]]\napp = \"b\"\n[windows.rule.match]\ntitle = \"x\"\n\n";
        assert_eq!(gone, RULES.replace(block, "\n"), "the comment over it can be about more than this one");
        let more = rules(RULES, |all| all.push(rule("app = 'd'")));
        assert_eq!(more, RULES.replace("app = \"c\"\n", "app = \"c\"\n\n[[windows.rule]]\napp = \"d\"\n"));
        let first = rules("dock.running = true\n", |all| all.push(rule("app = 'a'")));
        assert_eq!(first, "dock.running = true\n\n[[windows.rule]]\napp = \"a\"\n");
        let none = rules(RULES, Vec::clear);
        assert!(!none.contains("rule") && none.contains("# Mine\n") && none.contains("# Chat\n"), "{none}");
        assert!(none.ends_with("# The dock\n[dock]\nrunning = true\n"));
    }

    #[test]
    fn a_list_of_tables_on_one_line_stays_on_it() {
        let text = "windows = { rule = [{ app = 'a' }, { app = 'b' }] } # few\n";
        let new = rules(text, |all| all[1] = rule("app = 'c'"));
        assert_eq!(new, "windows = { rule = [{ app = 'a' }, { app = \"c\" }] } # few\n");
    }

    #[test]
    fn a_text_of_several_lines_is_written_on_one_and_is_the_same() {
        for text in ["two\nlines", "a \"b\" \\ \t\u{1}\r\n", "it's", ""] {
            let line = on_one_line(&text.into());
            assert!(!line.contains('\n'));
            assert_eq!(format!("a = {line}").parse::<Table>().unwrap()["a"].as_str(), Some(text));
        }
    }
}
