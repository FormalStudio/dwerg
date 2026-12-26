//! Changes one value in the text of a TOML file. Every step replaces one part of the text, so all else is the user's
//! byte for byte. A map or a list of tables takes a step for each value in it that is another one.

use std::ops::Range;

use toml::{
    Spanned, Table, Value,
    de::{DeTable, DeValue},
};

use crate::{
    check::Step,
    list::{List, comma},
    parse::{is_inline, is_sections, is_spread, parse, plain},
};

/// Some editors begin a file with it.
const MARK: &str = "\u{feff}";

/// The text with another value at a place, or with none there. `old` is what whoever wants it knows to be there: what
/// is wrong in a map or in a list of tables is not in it, and stays.
///
/// Nothing for a text that is no TOML, or where something other than a table is on the way there.
pub(crate) fn with(text: &str, path: &[String], old: Option<&Value>, new: Option<&Value>) -> Option<String> {
    let (mark, text) = text.strip_prefix(MARK).map_or(("", text), |text| (MARK, text));
    let mut path = path.iter().cloned().map(Step::Name).collect();
    Some(format!("{mark}{}", change(text, &mut path, old, new)?))
}

/// A line with a key and its value, or with a header, and where it is.
struct Part {
    path: Vec<Step>,
    header: bool,
    /// From the last name of the key, or from the bracket, to the end of the value or to the other bracket.
    at: Range<usize>,
}

/// All lines that say something, in the order of the text.
fn parts(text: &str, root: &DeTable<'_>) -> Vec<Part> {
    let mut all = Vec::new();
    collect(text, root, &mut Vec::new(), &mut all);
    all.sort_by_key(|part| part.at.start);
    all
}

fn collect(text: &str, table: &DeTable<'_>, path: &mut Vec<Step>, all: &mut Vec<Part>) {
    for (name, value) in table {
        path.push(Step::Name(name.get_ref().to_string()));
        match value.get_ref() {
            DeValue::Array(tables) if is_sections(text, value) => {
                for (number, one) in tables.iter().enumerate() {
                    path.push(Step::At(number));
                    all.push(Part { path: path.clone(), header: true, at: one.span() });
                    one.get_ref().as_table().into_iter().for_each(|table| collect(text, table, path, all));
                    path.pop();
                }
            }
            DeValue::Table(table) if !is_inline(text, value) => {
                if text[value.span().start..].starts_with('[') {
                    all.push(Part { path: path.clone(), header: true, at: value.span() });
                }
                collect(text, table, path, all);
            }
            _ => {
                let at = name.span().start..value.span().end;
                all.push(Part { path: path.clone(), header: false, at });
            }
        }
        path.pop();
    }
}

/// How far the text goes along a path.
struct Way<'a, 'b> {
    /// How many steps of it are there.
    there: usize,
    /// What is at the last one of them. Nothing for the whole file.
    value: Option<&'a Spanned<DeValue<'b>>>,
    /// How many steps go to the last table in braces on the way, and that table.
    braces: Option<(usize, &'a Spanned<DeValue<'b>>)>,
}

fn walk<'a, 'b>(text: &str, root: &'a DeTable<'b>, path: &[Step]) -> Way<'a, 'b> {
    let mut way = Way { there: 0, value: None, braces: None };
    for step in path {
        let next = match (way.value.map(Spanned::get_ref), step) {
            (None, Step::Name(name)) => root.get(&**name),
            (Some(DeValue::Table(table)), Step::Name(name)) => table.get(&**name),
            (Some(DeValue::Array(all)), Step::At(at)) => all.get(*at),
            _ => None,
        };
        let Some(next) = next else { break };
        way.there += 1;
        way.value = Some(next);
        if is_inline(text, next) {
            way.braces = Some((way.there, next));
        }
    }
    way
}

/// A value by itself, with the text of a number that is too large to be one.
pub(crate) fn loose(text: &str, value: &Spanned<DeValue<'_>>) -> Value {
    match value.get_ref() {
        DeValue::Table(table) => loose_table(text, table).into(),
        DeValue::Array(all) => Value::Array(all.iter().map(|value| loose(text, value)).collect()),
        _ => plain(value.clone()).unwrap_or_else(|_| text[value.span()].into()),
    }
}

pub(crate) fn loose_table(text: &str, table: &DeTable<'_>) -> Table {
    table.iter().map(|(name, value)| (name.get_ref().to_string(), loose(text, value))).collect()
}

/// A text with something else in one part of it.
fn replaced(text: &str, part: Range<usize>, by: &str) -> String {
    [&text[..part.start], by, &text[part.end..]].concat()
}

fn change(text: &str, path: &mut Vec<Step>, old: Option<&Value>, new: Option<&Value>) -> Option<String> {
    let root = parse(text).ok()?;
    let way = walk(text, &root, path);
    let Some(value) = way.value.filter(|_| way.there == path.len()) else {
        return match new {
            None => Some(text.to_owned()),
            Some(Value::Table(new)) if !new.is_empty() && way.braces.is_none() => names(text, path, &Table::new(), new),
            Some(new) => insert(text, &root, path, new),
        };
    };
    let now = loose(text, value);
    if Some(&now) == new {
        return Some(text.to_owned());
    }
    match (value.get_ref(), new) {
        (DeValue::Table(_), Some(Value::Table(new))) => {
            names(text, path, old.and_then(Value::as_table).unwrap_or(&Table::new()), new)
        }
        (DeValue::Array(_), Some(Value::Array(new)))
            if is_sections(text, value) && !new.is_empty() && new.iter().all(Value::is_table) =>
        {
            entries(text, path, old.unwrap_or(&now).as_array()?, new)
        }
        _ if is_spread(text, value) => {
            let cleared = match (way.braces, value.get_ref()) {
                (Some(_), DeValue::Table(below)) => clear(text, path, &loose_table(text, below))?,
                _ => parts(text, &root)
                    .iter()
                    .rev()
                    .filter(|part| part.path.starts_with(path))
                    .fold(text.to_owned(), |text, part| without(&text, std::slice::from_ref(part), path)),
            };
            // With nothing gone this would go on for ever.
            if cleared.len() < text.len() { change(&cleared, path, None, new) } else { None }
        }
        (_, None) => Some(remove(text, &root, &way, path)),
        (DeValue::Array(all), Some(Value::Array(new))) => {
            let list = List::new(text, value.span(), all.iter().map(Spanned::span))?;
            let old = old.and_then(Value::as_array).or(now.as_array())?;
            Some(list.with(text, old.clone(), new))
        }
        (_, Some(new)) => Some(replaced(text, value.span(), &on_one_line(new))),
    }
}

/// Takes away each value of a table that is written in the keys: `{ a.b = 1 }`.
fn clear(text: &str, path: &mut Vec<Step>, table: &Table) -> Option<String> {
    table.keys().try_fold(text.to_owned(), |text, name| {
        path.push(Step::Name(name.clone()));
        let text = change(&text, path, None, None);
        path.pop();
        text
    })
}

/// Changes what differs between two tables.
fn names(text: &str, path: &mut Vec<Step>, old: &Table, new: &Table) -> Option<String> {
    let mut text = text.to_owned();
    for name in old.keys().chain(new.keys().filter(|name| !old.contains_key(*name))) {
        if old.get(name) != new.get(name) {
            path.push(Step::Name(name.clone()));
            text = change(&text, path, old.get(name), new.get(name))?;
            path.pop();
        }
    }
    Some(text)
}

/// Changes a list where each value is a table under a header of its own.
fn entries(text: &str, path: &mut Vec<Step>, old: &[Value], new: &[Value]) -> Option<String> {
    if old.len() > new.len() {
        let gone = gone(old, new);
        path.push(Step::At(gone));
        let text = without(text, &parts(text, &parse(text).ok()?), path);
        path.pop();
        return entries(&text, path, &[&old[..gone], &old[gone + 1..]].concat(), new);
    }
    // One that only has another place takes its lines there, with the comments in them.
    let is_right = |at: usize| new.get(at) == old.get(at);
    let moves = (0..old.len()).filter(|at| !is_right(*at)).find_map(|at| {
        let from = (at + 1..old.len()).find(|from| !is_right(*from) && old[*from] == new[at])?;
        Some((at, from, swapped(text, path, at, from)?))
    });
    if let Some((at, from, text)) = moves {
        let mut old = old.to_vec();
        old.swap(at, from);
        return entries(&text, path, &old, new);
    }
    let mut text = text.to_owned();
    for (at, (old, new)) in old.iter().zip(new).enumerate() {
        path.push(Step::At(at));
        text = names(&text, path, old.as_table()?, new.as_table()?)?;
        path.pop();
    }
    if new.len() > old.len() {
        text = append(&text, &parse(&text).ok()?, path, &new[old.len()..])?;
    }
    Some(text)
}

/// The text with two tables of a list in each other's place, the first one before the other. Nothing where something else
/// is between the lines of one of them.
fn swapped(text: &str, path: &[Step], one: usize, other: usize) -> Option<String> {
    let text = if text.ends_with('\n') { text.to_owned() } else { [text, line_end(text)].concat() };
    let parts = parts(&text, &parse(&text).ok()?);
    let block = |at: usize| {
        let path = [path, &[Step::At(at)]].concat();
        let is_of = |part: &Part| part.path.starts_with(&path);
        let (first, last) = (parts.iter().position(is_of)?, parts.iter().rposition(is_of)?);
        let own = parts[first..=last].iter().all(is_of);
        let Range { start, end } = lines(&text, parts[first].at.start..parts[last].at.end);
        // What is written right over it is about it, except at the head of the file.
        let above = text[..start].split_inclusive('\n').rev().take_while(|line| line.trim_start().starts_with('#'));
        let above = start - above.map(str::len).sum::<usize>();
        own.then_some(if above == 0 { start..end } else { above..end })
    };
    let (one, other) = (block(one)?, block(other)?);
    let between = text.get(one.end..other.start)?;
    Some([&text[..one.start], &text[other.clone()], between, &text[one], &text[other.end..]].concat())
}

/// The first of the old tables that is not among the new ones, of which there are fewer: the one without which the least
/// changes in all others.
fn gone(old: &[Value], new: &[Value]) -> usize {
    let differ = |old: &Value, new: &Value| {
        let (Some(old), Some(new)) = (old.as_table(), new.as_table()) else { return usize::from(old != new) };
        let changed = old.iter().filter(|(name, value)| new.get(*name) != Some(*value)).count();
        changed + new.keys().filter(|name| !old.contains_key(*name)).count()
    };
    // How much changes when the tables from one place on become the new ones from another place on.
    let mut least = vec![vec![usize::MAX; new.len() + 1]; old.len() + 1];
    least[old.len()][new.len()] = 0;
    let stays = |least: &[Vec<usize>], at: usize, to: usize| match new.get(to) {
        Some(new) => least[at + 1][to + 1].saturating_add(differ(&old[at], new)),
        None => usize::MAX,
    };
    for at in (0..old.len()).rev() {
        for to in 0..=new.len() {
            least[at][to] = least[at + 1][to].min(stays(&least, at, to));
        }
    }
    (0..new.len()).find(|at| stays(&least, *at, *at) > least[*at][*at]).unwrap_or(new.len())
}

/// Takes away all lines that say something of a place, with the comments between them.
fn without(text: &str, parts: &[Part], path: &[Step]) -> String {
    let mut text = text.to_owned();
    let mut to = parts.len();
    while let Some(last) = parts[..to].iter().rposition(|part| part.path.starts_with(path)) {
        let first = parts[..last].iter().rposition(|part| !part.path.starts_with(path)).map_or(0, |other| other + 1);
        let mut lines = lines(&text, parts[first].at.start..parts[last].at.end);
        // One empty line between two tables is enough, and none after the last.
        let end = line_end(&text);
        if text[..lines.start].ends_with(&[end, end].concat()) {
            if text[lines.end..].starts_with(end) {
                lines.end += end.len();
            } else if lines.end == text.len() {
                lines.start -= end.len();
            }
        }
        text.replace_range(lines, "");
        to = first;
    }
    text
}

/// The whole lines that a part of a text is on.
fn lines(text: &str, part: Range<usize>) -> Range<usize> {
    let start = text[..part.start].rfind('\n').map_or(0, |at| at + 1);
    start..text[part.end..].find('\n').map_or(text.len(), |at| part.end + at + 1)
}

/// Takes away a value that is one statement, or is in one.
fn remove(text: &str, root: &DeTable<'_>, way: &Way<'_, '_>, path: &[Step]) -> String {
    let at = way.value.map_or(0..0, Spanned::span);
    let inside = match way.braces {
        // The place itself can be the last table in braces.
        Some((to, _)) if to == path.len() => walk(text, root, &path[..path.len() - 1]).braces,
        braces => braces,
    };
    let Some((_, table)) = inside else { return replaced(text, lines(text, at), "") };
    let all = written(text, table);
    let one = all.iter().position(|one| one.end == at.end).unwrap_or_default();
    let next = all.get(one + 1).map_or(table.span().end - 1, |next| next.start);
    let comma = comma(&text[at.end..next]).map(|comma| at.end + comma + 1);
    let blank = |from: usize| from + text[from..].bytes().take_while(|byte| matches!(byte, b' ' | b'\t')).count();
    let part = match one.checked_sub(1).map(|before| all[before].end..all[one].start) {
        Some(between) if one + 1 == all.len() && !text[between.clone()].contains(['#', '\n']) => between.start..at.end,
        _ => all[one].start..comma.map_or(at.end, blank),
    };
    replaced(text, part, "")
}

/// The keys in a table in braces with their values, in the order of the text.
fn written(text: &str, table: &Spanned<DeValue<'_>>) -> Vec<Range<usize>> {
    fn collect(text: &str, table: &DeTable<'_>, all: &mut Vec<Range<usize>>) {
        for (name, value) in table {
            match value.get_ref() {
                DeValue::Table(table) if !is_inline(text, value) => collect(text, table, all),
                _ => all.push(key_start(text, name.span().start)..value.span().end),
            }
        }
    }
    let mut all = Vec::new();
    table.get_ref().as_table().into_iter().for_each(|table| collect(text, table, &mut all));
    all.sort_by_key(|one| one.start);
    all
}

/// Where a key like `a."b".c` begins, from where its last name does.
fn key_start(text: &str, mut at: usize) -> usize {
    let before = |to: usize| text[..to].trim_end_matches([' ', '\t']);
    while let Some(names) = before(at).strip_suffix('.') {
        let names = before(names.len());
        at = match names.chars().next_back() {
            Some(quote @ ('"' | '\'')) => {
                let inside = &names[..names.len() - 1];
                let escaped = |at: usize| inside[..at].bytes().rev().take_while(|byte| *byte == b'\\').count() % 2 == 1;
                let opens = |(at, _): &(usize, &str)| quote == '\'' || !escaped(*at);
                inside.rmatch_indices(quote).find(opens).map_or(0, |(at, _)| at)
            }
            _ => names.trim_end_matches(is_plain).len(),
        };
    }
    at
}

/// Writes a value where there is none.
fn insert(text: &str, root: &DeTable<'_>, path: &[Step], new: &Value) -> Option<String> {
    let way = walk(text, root, path);
    let named = |steps: &[Step]| -> Option<Vec<String>> {
        steps.iter().map(|step| if let Step::Name(name) = step { Some(name.clone()) } else { None }).collect()
    };
    if let Some((to, table)) = way.braces
        && way.value.is_some_and(|value| value.get_ref().is_table())
    {
        let new = nested(&named(&path[way.there + 1..])?, new);
        return Some(in_braces(text, table, &named(&path[to..=way.there])?, &new));
    }
    if way.value.is_some_and(|value| !value.get_ref().is_table()) {
        return None;
    }
    let parts = parts(text, root);
    let there = &path[..way.there];
    let header = |part: usize| parts[..part].iter().rposition(|part| part.header);
    let above = |header: Option<usize>| header.map_or(&[][..], |header| &parts[header].path);
    // Beside `a.b = 1` it is written like that as well.
    let beside = parts.iter().enumerate().rev().find(|(at, part)| {
        !part.header && !there.is_empty() && part.path.starts_with(there) && above(header(*at)).len() < there.len()
    });
    if let Some((at, part)) = beside {
        let names = named(&path[above(header(at)).len()..])?;
        return Some(line(text, part.at.clone(), &format!("{} = {}", key(&names), on_one_line(new))));
    }
    if is_tables(new) {
        return append(text, root, path, new.as_array()?);
    }
    let names = named(&path[way.there..])?;
    let own = parts.iter().position(|part| part.header && part.path == there);
    if let ([name], Some(own)) = (&*names, own) {
        let after = parts[own + 1..].iter().take_while(|part| !part.header).last().unwrap_or(&parts[own]);
        return Some(line(
            text,
            after.at.clone(),
            &format!("{} = {}", key(std::slice::from_ref(name)), on_one_line(new)),
        ));
    }
    let ([above @ .., _], Some(last)) = (path, names.last()) else { return None };
    if above.is_empty() {
        let first = format!("{} = {}{}", key(std::slice::from_ref(last)), on_one_line(new), line_end(text));
        return Some(replaced(text, 0..0, &first));
    }
    let lines =
        [format!("[{}]", header_of(above)), format!("{} = {}", key(std::slice::from_ref(last)), on_one_line(new))];
    Some(section(text, &parts, path, &lines))
}

/// A value under names of its own: `{ a = { b = 1 } }` for `a.b`.
fn nested(names: &[String], value: &Value) -> Value {
    names.iter().rev().fold(value.clone(), |value, name| Table::from_iter([(name.clone(), value)]).into())
}

/// Adds a key to a table in braces.
fn in_braces(text: &str, table: &Spanned<DeValue<'_>>, names: &[String], new: &Value) -> String {
    let one = format!("{} = {}", key(names), on_one_line(new));
    if let Some(last) = written(text, table).last() {
        return replaced(text, last.end..last.end, &format!(", {one}"));
    }
    let inside = table.span().start + 1..table.span().end - 1;
    if text[inside.clone()].trim().is_empty() {
        return replaced(text, inside, &format!(" {one} "));
    }
    replaced(text, inside.start..inside.start, &format!(" {one}"))
}

/// Adds a line after the one that a part of a text ends on, as far to the right as that part begins.
fn line(text: &str, after: Range<usize>, line: &str) -> String {
    let start = lines(text, after.start..after.start).start;
    let right = text[start..].len() - text[start..].trim_start_matches([' ', '\t']).len();
    let end = line_end(text);
    let at = lines(text, after).end;
    let line = format!("{}{line}", &text[start..start + right]);
    let new = if text[..at].ends_with('\n') { format!("{line}{end}") } else { format!("{end}{line}") };
    replaced(text, at..at, &new)
}

/// Adds tables under headers of their own to a list.
fn append(text: &str, root: &DeTable<'_>, path: &[Step], new: &[Value]) -> Option<String> {
    let mut lines = Vec::new();
    for (number, table) in new.iter().enumerate() {
        if number > 0 {
            lines.push(String::new());
        }
        let name = header_of(path);
        lines.push(format!("[[{name}]]"));
        write_table(&name, table.as_table()?, &mut lines);
    }
    Some(section(text, &parts(text, root), path, &lines))
}

/// A table as a person would write it: tables under headers, everything else on one line.
fn write_table(name: &str, table: &Table, lines: &mut Vec<String>) {
    let below = |value: &Value| value.is_table() || is_tables(value);
    for (own, value) in table.iter().filter(|(_, value)| !below(value)) {
        lines.push(format!("{} = {}", key(std::slice::from_ref(own)), on_one_line(value)));
    }
    for (own, value) in table.iter().filter(|(_, value)| below(value)) {
        let name = format!("{name}.{}", key(std::slice::from_ref(own)));
        if let Some(table) = value.as_table() {
            lines.push(format!("[{name}]"));
            write_table(&name, table, lines);
        }
        for table in value.as_array().into_iter().flatten().filter_map(Value::as_table) {
            lines.push(format!("[[{name}]]"));
            write_table(&name, table, lines);
        }
    }
}

/// Adds lines that begin with a header, with an empty one before: at the end of the file, or of the last table that the
/// place is in where that is one of a list, or after the others of its own list.
fn section(text: &str, parts: &[Part], path: &[Step], lines: &[String]) -> String {
    let end = line_end(text);
    let list = path.iter().rposition(|step| matches!(step, Step::At(_))).map(|at| &path[..=at]);
    let of = |path: &[Step]| parts.iter().rev().find(|part| part.path.starts_with(path));
    let after = of(path).or_else(|| of(list?));
    let at = after.map_or(text.len(), |part| self::lines(text, part.at.clone()).end);
    let (before, new) = (&text[..at], lines.join(end));
    let empty = before.is_empty() || before.ends_with(&[end, end].concat()) || before == end;
    let new = match (empty, before.ends_with('\n')) {
        (true, _) => format!("{new}{end}"),
        (false, true) => format!("{end}{new}{end}"),
        (false, false) => format!("{end}{end}{new}"),
    };
    replaced(text, at..at, &new)
}

/// What is in the brackets over a place.
fn header_of(path: &[Step]) -> String {
    let names = path.iter().filter_map(|step| if let Step::Name(name) = step { Some(name.clone()) } else { None });
    key(&names.collect::<Vec<_>>())
}

fn is_tables(value: &Value) -> bool {
    value.as_array().is_some_and(|all| !all.is_empty() && all.iter().all(Value::is_table))
}

/// What a name can have that is written without quotes.
fn is_plain(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '_')
}

/// The key of a path as it is written.
pub(crate) fn key(path: &[String]) -> String {
    let name = |name: &String| {
        if !name.is_empty() && name.chars().all(is_plain) { name.clone() } else { quoted(name) }
    };
    path.iter().map(name).collect::<Vec<_>>().join(".")
}

fn quoted(text: &str) -> String {
    let escape = |c: char| match c {
        '"' | '\\' => format!("\\{c}"),
        '\n' => "\\n".into(),
        '\t' => "\\t".into(),
        c if c.is_control() => format!("\\u{:04X}", u32::from(c)),
        c => c.into(),
    };
    format!("\"{}\"", text.chars().map(escape).collect::<String>())
}

/// A value as text. The line ends in a text are written as `\\n`, so that they are not taken for those of the file.
pub(crate) fn on_one_line(value: &Value) -> String {
    match value {
        Value::String(text) if text.contains(char::is_control) => quoted(text),
        Value::Array(all) => format!("[{}]", all.iter().map(on_one_line).collect::<Vec<_>>().join(", ")),
        Value::Table(table) if !table.is_empty() => {
            let one = |(name, value): (&String, &Value)| {
                format!("{} = {}", key(std::slice::from_ref(name)), on_one_line(value))
            };
            format!("{{ {} }}", table.iter().map(one).collect::<Vec<_>>().join(", "))
        }
        value => value.to_string(),
    }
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

    fn get(text: &str, path: &str) -> Option<Value> {
        path.split('.').try_fold(Value::Table(text.parse().unwrap()), |value, name| value.get(name).cloned())
    }

    /// The text with another value, which is there then.
    fn set(text: &str, path: &str, new: Option<&Value>) -> String {
        let names: Vec<_> = path.split('.').map(str::to_owned).collect();
        let after = with(text, &names, get(text, path).as_ref(), new).unwrap();
        assert_eq!(get(&after, path).as_ref(), new, "{after}");
        after
    }

    /// The file with other rules.
    fn rules(text: &str, change: impl FnOnce(&mut Vec<Value>)) -> String {
        let mut all = get(text, "windows.rule").map_or_else(Vec::new, |rules| rules.as_array().unwrap().clone());
        change(&mut all);
        set(text, "windows.rule", (!all.is_empty()).then_some(Value::Array(all)).as_ref())
    }

    fn rule(text: &str) -> Value {
        Value::Table(text.parse().unwrap())
    }

    #[test]
    fn the_comments_of_a_file_that_says_nothing_stay_at_its_head() {
        let first = |text| with(text, &["bar".into(), "hide".into()], None, Some(&"always".into())).unwrap();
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
        let more = rules(RULES, |all| all.push(rule("app = 'd'\nmatch.title = 'z'")));
        let block = "\n[[windows.rule]]\napp = \"d\"\n[windows.rule.match]\ntitle = \"z\"\n";
        assert_eq!(more, RULES.replace("app = \"c\"\n", &format!("app = \"c\"\n{block}")));
        let table =
            rules(RULES, |all| drop(all[0].as_table_mut().unwrap().insert("match".into(), rule("title = 'y'"))));
        let block = "space = 1\n\n[windows.rule.match]\ntitle = \"y\"\n";
        assert_eq!(table, RULES.replace("space = 1\n", block), "in the table that it is for");
        let first = rules("dock.running = true\n", |all| all.push(rule("app = 'a'")));
        assert_eq!(first, "dock.running = true\n\n[[windows.rule]]\napp = \"a\"\n");
        let none = rules(RULES, Vec::clear);
        assert!(!none.contains("rule") && none.contains("# Mine\n") && none.contains("# Chat\n"), "{none}");
        assert!(none.ends_with("# The dock\n[dock]\nrunning = true\n"));
        let apart = "[[windows.rule]]\napp = 'a'\n[dock]\nrunning = true\n[windows.rule.match]\ntitle = 'x'\n";
        assert_eq!(rules(apart, Vec::clear), "[dock]\nrunning = true\n");
    }

    #[test]
    fn a_table_that_moves_takes_its_comments_with_it() {
        let [a, chat] =
            ["[[windows.rule]]\napp = \"a\" # first\nspace = 1\n", "# Chat\n[[windows.rule]]\napp = \"b\"\n"];
        let below = "[windows.rule.match]\ntitle = \"x\"\n";
        let c = "[[windows.rule]]\napp = \"c\"\n";
        assert_eq!(RULES, format!("# Mine\n{a}\n{chat}{below}\n{c}\n# The dock\n[dock]\nrunning = true\n"));
        let up = rules(RULES, |all| all.swap(0, 1));
        assert_eq!(up, format!("# Mine\n{chat}{below}\n{a}\n{c}\n# The dock\n[dock]\nrunning = true\n"));
        let round = rules(RULES, |all| all.rotate_left(1));
        assert_eq!(round, format!("# Mine\n{chat}{below}\n{c}\n{a}\n# The dock\n[dock]\nrunning = true\n"));
        let inside = rules(&RULES.replace("# Chat", "  # Chat"), |all| all.swap(0, 1));
        assert_eq!(inside, up.replace("# Chat", "  # Chat"));
        // Without a line end after the last one, and with a change of the other.
        let changed = rules(&format!("{chat}\n{}", c.trim_end()), |all| {
            all.swap(0, 1);
            all[1]["app"] = "d".into();
        });
        assert_eq!(changed, format!("# Chat\n{c}\n[[windows.rule]]\napp = \"d\"\n"), "the head of the file stays");
    }

    #[test]
    fn a_list_of_tables_on_one_line_stays_on_it() {
        let text = "windows = { rule = [{ app = 'a' }, { app = 'b' }] } # few\n";
        let new = rules(text, |all| all[1] = rule("app = 'c'"));
        assert_eq!(new, "windows = { rule = [{ app = 'a' }, { app = \"c\" }] } # few\n");
        let dotted = rules("windows.gap = 1\n[dock]\n", |all| all.push(rule("app = 'a'")));
        assert_eq!(dotted, "windows.gap = 1\nwindows.rule = [{ app = \"a\" }]\n[dock]\n");
    }

    #[test]
    fn a_key_in_braces_comes_and_goes_alone() {
        for (text, path, new, after) in [
            ("a = {}", "a.b", Some(1), "a = { b = 1 }"),
            ("a = { b = 1 } # x", "a.c", Some(2), "a = { b = 1, c = 2 } # x"),
            (
                "a = { b.c = 1, 'x' . \"y \\\" .\".z = 2 }",
                "a.b.d",
                Some(2),
                "a = { b.c = 1, 'x' . \"y \\\" .\".z = 2, b.d = 2 }",
            ),
            ("a = { b.c = 1, b.d = 2, e = 3 }", "a.b.d", None, "a = { b.c = 1, e = 3 }"),
            ("a = { b.c = 1, b . d = 2 }", "a.b.d", None, "a = { b.c = 1 }"),
            ("a = { b = 1 }", "a.b", None, "a = {  }"),
            ("a = {\n  b = 1, # one\n  c = 2, # two\n}", "a.b", None, "a = {\n  # one\n  c = 2, # two\n}"),
            ("a = {\n  b = 1, # one\n  c = 2, # two\n}", "a.c", None, "a = {\n  b = 1, # one\n  # two\n}"),
        ] {
            assert_eq!(set(text, path, new.map(Value::Integer).as_ref()), after);
        }
        let quoted = "a = { b = 1, 'x' . \"y \\\" .\".z = 2 }";
        let path = ["a", "x", "y \" .", "z"].map(str::to_owned);
        assert_eq!(with(quoted, &path, Some(&2.into()), None).unwrap(), "a = { b = 1 }");
    }

    #[test]
    fn a_table_goes_for_a_value_however_it_is_written() {
        for (text, after, none) in [
            ("dock = { click.x = 1, a = 2 } # x\n", "dock = { a = 2, click = 1 } # x\n", "dock = { a = 2 } # x\n"),
            ("dock = { click.x.y = 1, click.z = 1 }\n", "dock = { click = 1 }\n", "dock = {  }\n"),
            ("dock.click.x = 1\n[bar]\n", "[bar]\n\n[dock]\nclick = 1\n", "[bar]\n"),
            ("[dock]\nclick.x = 1\na = 2\nclick.y = 1\n", "[dock]\na = 2\nclick = 1\n", "[dock]\na = 2\n"),
            (
                "[dock.click]\n# why\na = 1\n[[dock.click.b]]\n[bar]\n",
                "# why\n[bar]\n\n[dock]\nclick = 1\n",
                "# why\n[bar]\n",
            ),
            ("[[dock.click]]\na = 1\n[bar]\n", "[bar]\n\n[dock]\nclick = 1\n", "[bar]\n"),
        ] {
            assert_eq!(set(text, "dock.click", Some(&1.into())), after);
            assert_eq!(set(text, "dock.click", None), none);
        }
        let none = Value::Array(Vec::new());
        assert_eq!(set("[[bar.left]]\na = 1\n", "bar.left", Some(&none)), "[bar]\nleft = []\n");
    }

    #[test]
    fn a_text_of_several_lines_is_written_on_one_and_is_the_same() {
        for text in ["two\nlines", "a \"b\" \\ \t\u{1}\r\n", "it's", "", "a.b", "both ' and \""] {
            let line = on_one_line(&text.into());
            assert!(!line.contains('\n'));
            assert_eq!(format!("a = {line}").parse::<Table>().unwrap()["a"].as_str(), Some(text));
            assert_eq!(crate::record::path(&key(&[text.into(), "b".into()])).unwrap(), [text, "b"]);
        }
    }
}
