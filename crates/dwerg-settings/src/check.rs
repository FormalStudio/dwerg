//! What of a layer can be used.

use toml::{
    Spanned, Table, Value,
    de::{DeTable, DeValue},
};

use crate::{
    Origin, get,
    keys::KeyboardLayout,
    parse::{Broken, Lines, parse, plain},
    record::{self, Form, Kind, Plugin},
};

/// More of them help nobody, and a file can have as many as it has bytes.
pub(crate) const MOST: usize = 100;

/// Lists of tables with what each of them does nothing without.
const NEEDS: [(&str, &[&str]); 5] = [
    ("keys.command", &["shortcut", "command"]),
    ("input.device", &["name"]),
    ("windows.rule", &["app"]),
    ("workspaces.layout", &["workspace", "layout"]),
    ("workspaces.pin", &["workspace", "output"]),
];

/// Something in a layer that does not count.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{origin:?}: {}{}{error}", line.map(|line| format!("line {line}: ")).unwrap_or_default(),
    if key.is_empty() { String::new() } else { format!("{key}: ") })]
pub struct Mistake {
    /// In which one.
    pub origin: Origin,
    /// Which key it costs, written as in the file: `appearance.blur`. Nothing where it can not be told which.
    pub key: String,
    /// Where it is, as far as that is known.
    pub line: Option<usize>,
    /// What is wrong.
    pub error: String,
}

/// The keys of a layer that are right, and what the others were `before`. After a hundred mistakes one more says how many
/// there are besides. A text that is no TOML leaves all of them as they were.
pub(crate) fn layer(origin: &Origin, text: &str, before: Option<&Table>) -> (Table, Vec<Mistake>) {
    check(origin, text, before, true)
}

/// The same, with or without what is right and does nothing.
fn check(origin: &Origin, text: &str, before: Option<&Table>, idle: bool) -> (Table, Vec<Mistake>) {
    let lines = Lines::of(text.as_bytes());
    let root = match parse(text) {
        Ok(root) => root,
        Err(broken) => return (before.cloned().unwrap_or_default(), vec![mistake(origin, &lines, broken)]),
    };
    let mut check = Check { origin, lines, before, idle, mistakes: Vec::new(), more: 0 };
    let good = check.table(&record::root().kind, None, root, &mut Vec::new());
    let Check { mut mistakes, more, .. } = check;
    mistakes.sort_by_key(|mistake| mistake.line);
    if more > 0 {
        let error = format!("and {more} more mistakes");
        mistakes.push(Mistake { origin: origin.clone(), key: String::new(), line: None, error });
    }
    (good, mistakes)
}

fn mistake(origin: &Origin, lines: &Lines, Broken { at, error }: Broken) -> Mistake {
    Mistake { origin: origin.clone(), key: String::new(), line: at.map(|at| lines.number(at)), error }
}

/// The user's file as it is written, or why it can not be changed at a place: it is no TOML, or what has to be a table
/// on the way there is none. That is never given up for one key in it.
pub(crate) fn way<'a>(text: &'a str, path: &[String]) -> Result<DeTable<'a>, Mistake> {
    let lines = Lines::of(text.as_bytes());
    let root = parse(text).map_err(|broken| mistake(&Origin::User, &lines, broken))?;
    let mut table = &root;
    for to in 1..path.len() {
        let Some((name, value)) = table.get_key_value(&*path[to - 1]) else { break };
        let DeValue::Table(below) = value.get_ref() else {
            let line = Some(lines.number(name.span().start));
            let error = "it has to be a table".into();
            return Err(Mistake { origin: Origin::User, key: record::key(&path[..to]), line, error });
        };
        table = below;
    }
    Ok(root)
}

/// Whether this can be the value at a place.
pub(crate) fn one(path: &[String], value: &Value) -> Result<(), String> {
    let mut all = value.clone();
    for name in path.iter().rev() {
        all = Table::from_iter([(name.clone(), all)]).into();
    }
    let text = toml::to_string(&all).map_err(|error| error.to_string())?;
    // Who fills in a form one field after another writes what does nothing yet.
    let (_, mistakes) = check(&Origin::User, &text, None, false);
    mistakes.into_iter().next().map_or(Ok(()), |Mistake { key, error, .. }| Err(format!("{key}: {error}")))
}

/// A name in the file, or the place in a list of tables.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Name(String),
    At(usize),
}

struct Check<'a> {
    origin: &'a Origin,
    lines: Lines,
    before: Option<&'a Table>,
    /// Whether to tell of what is right and does nothing.
    idle: bool,
    mistakes: Vec<Mistake>,
    /// How many there are after the most that are told.
    more: usize,
}

impl Check<'_> {
    /// Goes through what is in a table or a map. The range is that of the values in a map.
    fn table(&mut self, kind: &Kind, range: Option<(f64, f64)>, table: DeTable<'_>, path: &mut Vec<Step>) -> Table {
        let mut good = Table::new();
        // They are told in the order of the text, of which a map knows nothing.
        let mut table: Vec<_> = table.into_iter().collect();
        table.sort_by_key(|(name, _)| name.span().start);
        for (name, value) in table {
            let at = name.span().start;
            let name = name.into_inner().into_owned();
            path.push(Step::Name(name.clone()));
            let found = match kind {
                Kind::Table(fields) => fields.iter().find(|field| field.name == name).map(|field| {
                    let more = field.about.map(|about| about.more);
                    (&field.form, more.and_then(|more| more.range), more.is_none_or(|more| more.plugin == Plugin::Set))
                }),
                Kind::Map(form) => Some((&**form, range, true)),
                _ => None,
            };
            let kept = match found {
                Some((_, _, false)) if matches!(self.origin, Origin::Plugin(_)) => {
                    self.tell(path, Some(at), || "a plugin may not set it".into());
                    None
                }
                Some((form, range, _)) => self.value(form, range, (at, value), path),
                None => self.wrong(path, at, || "nothing has this name".into()),
            };
            path.pop();
            good.extend(kept.map(|value| (name, value)));
        }
        good
    }

    fn value(
        &mut self,
        form: &Form,
        range: Option<(f64, f64)>,
        (at, value): (usize, Spanned<DeValue<'_>>),
        path: &mut Vec<Step>,
    ) -> Option<Value> {
        let is_tables = |value: &DeValue<'_>| {
            value.as_array().is_some_and(|values| values.iter().all(|value| value.get_ref().is_table()))
        };
        match &form.kind {
            kind @ (Kind::Table(_) | Kind::Map(_)) => match value.into_inner() {
                DeValue::Table(table) => Some(self.table(kind, range, table, path).into()),
                _ => self.wrong(path, at, || "it has to be a table".into()),
            },
            Kind::List(each) if matches!(each.kind, Kind::Table(_)) && is_tables(value.get_ref()) => {
                let DeValue::Array(values) = value.into_inner() else { return None };
                let mut good = Vec::new();
                for (number, value) in values.into_iter().enumerate() {
                    let lacking = lacking(path, value.get_ref()).filter(|_| self.idle);
                    path.push(Step::At(number));
                    if let Some(lacking) = lacking {
                        self.tell(path, Some(value.span().start), || {
                            let article = if lacking.starts_with(['a', 'e', 'i', 'o', 'u']) { "an" } else { "a" };
                            format!("it does nothing without {article} {lacking}")
                        });
                    }
                    good.extend(self.value(each, None, (value.span().start, value), path));
                    path.pop();
                }
                Some(Value::Array(good))
            }
            kind => {
                let idle = if self.idle { idle_layouts(kind, value.get_ref()) } else { Vec::new() };
                match plain(value).and_then(|value| form.check(&value, range).map(|()| value)) {
                    Ok(value) => {
                        idle.into_iter().for_each(|(at, why)| self.tell(path, Some(at), || why));
                        Some(value)
                    }
                    Err(error) => self.wrong(path, at, || error),
                }
            }
        }
    }

    /// Tells of a mistake, and returns what was there before.
    fn wrong(&mut self, path: &[Step], at: usize, error: impl FnOnce() -> String) -> Option<Value> {
        self.tell(path, Some(at), error);
        // Which one of a list was which before is not known, so a value in it was nothing.
        let names = path.iter().map(|step| if let Step::Name(name) = step { Some(name.clone()) } else { None });
        get(self.before?, &names.collect::<Option<Vec<_>>>()?).cloned()
    }

    fn tell(&mut self, path: &[Step], at: Option<usize>, error: impl FnOnce() -> String) {
        if self.mistakes.len() == MOST {
            self.more += 1;
            return;
        }
        let key = key_of(path);
        let line = at.map(|at| self.lines.number(at));
        self.mistakes.push(Mistake { origin: self.origin.clone(), key, line, error: error() });
    }
}

fn key_of(path: &[Step]) -> String {
    let names = path.iter().filter_map(|step| if let Step::Name(name) = step { Some(name.clone()) } else { None });
    record::key(&names.collect::<Vec<_>>())
}

/// What a table in the list at a path does nothing without, and does not have.
fn lacking(path: &[Step], value: &DeValue<'_>) -> Option<&'static str> {
    let key = key_of(path);
    let (_, needs) = NEEDS.iter().find(|(list, _)| *list == key)?;
    needs.iter().find(|name| value.get(**name).is_none()).copied()
}

/// Where in a list of layouts one is that is never in use, and why.
fn idle_layouts(kind: &Kind, value: &DeValue<'_>) -> Vec<(usize, String)> {
    let is_layouts = matches!(kind, Kind::List(each) if matches!(each.kind, Kind::KeyboardLayout));
    let (mut used, mut idle) = (Vec::new(), Vec::new());
    for value in value.as_array().into_iter().flatten().filter(|_| is_layouts) {
        let layout = value.get_ref().as_str().and_then(|text| KeyboardLayout::try_from(text.to_owned()).ok());
        let Some(layout) = layout else { continue };
        let name = String::from(layout.clone());
        if used.contains(&layout) {
            idle.push((value.span().start, format!("\"{name}\" is there twice")));
        } else if used.len() == KeyboardLayout::MOST {
            idle.push((
                value.span().start,
                format!("\"{name}\" is one more than the {} that can be in use", used.len()),
            ));
        } else {
            used.push(layout);
        }
    }
    idle
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::{
        parse::PARSED,
        record::{Setting, table},
    };

    table! {
        /// A file.
        pub struct File {
            /// Its rules.
            pub rule: Vec<Rule> = Vec::new() => Windows / Shown: "Rules",
            /// Shares by a name.
            pub share: BTreeMap<String, f64> = BTreeMap::new() => Windows / Shown: "Shares" { range: Some((0., 1.)) },
        }

        /// A rule.
        pub struct Rule {
            /// Whose windows.
            pub app: Option<String> = None => Windows / Shown: "App",
            /// Where they go.
            pub space: Option<u32> = None => Windows / Shown: "Workspace" { range: Some((1., 36.)), opens: true },
        }
    }

    #[test]
    fn what_opens_something_up_is_taken_away_in_a_list_too() {
        let table: Table = "share.a = 1.0\n[[rule]]\napp = 'a'\nspace = 1\n[[rule]]\nspace = 2\n".parse().unwrap();
        let mut table = Value::Table(table);
        record::close(&mut table, &File::kind());
        let closed: Table = "share.a = 1.0\n[[rule]]\napp = 'a'\n[[rule]]\n".parse().unwrap();
        assert_eq!(table, Value::Table(closed));
    }

    /// What of a [`File`] is right, and where the mistakes are.
    fn file(text: &str) -> (File, Vec<(Option<usize>, String)>) {
        let lines = Lines::of(text.as_bytes());
        let mut check = Check { origin: &Origin::User, lines, before: None, idle: true, mistakes: Vec::new(), more: 0 };
        let good = check.table(&File::kind(), None, parse(text).ok().unwrap(), &mut Vec::new());
        let mut told: Vec<_> = check.mistakes.into_iter().map(|mistake| (mistake.line, mistake.key)).collect();
        told.sort();
        (good.try_into().unwrap(), told)
    }

    #[test]
    fn a_mistake_in_a_list_of_tables_costs_one_value_of_one_of_them() {
        for text in [
            "[[rule]]\napp = 'a'\nspace = 1\n[[rule]]\napp = 'b'\nspace = 99\n[[rule]]\napp = 3\nother = 1\nspace = 3",
            "rule = [{ app = 'a', space = 1 },\n\n\n\n\n{ app = 'b', space = 99 },\n\n{ app = 3,\nother = 1, space = 3 }]",
        ] {
            let (file, told) = file(text);
            let rules: Vec<_> = file.rule.iter().map(|rule| (rule.app.as_deref(), rule.space)).collect();
            assert_eq!(rules, [(Some("a"), Some(1)), (Some("b"), None), (None, Some(3))]);
            let at = |(line, key): (usize, &str)| (Some(line), key.to_owned());
            assert_eq!(told, [(6, "rule.space"), (8, "rule.app"), (9, "rule.other")].map(at));
        }
    }

    #[test]
    fn the_range_of_a_map_is_that_of_each_value_in_it() {
        let (file, told) = file("[share]\na = 0.5\nb = 1.5\n");
        assert_eq!(file.share, BTreeMap::from([("a".into(), 0.5)]));
        assert_eq!(told, [(Some(3), "share.b".into())]);
    }

    fn user(text: &str, before: &str) -> (String, Vec<(String, Option<usize>)>) {
        let before = layer(&Origin::User, before, None).0;
        let (good, mistakes) = layer(&Origin::User, text, Some(&before));
        (good.to_string(), mistakes.into_iter().map(|mistake| (mistake.key, mistake.line)).collect())
    }

    #[test]
    fn what_is_no_toml_leaves_everything_as_it_was() {
        let before = "[appearance]\nblur = 0.1\n\n[clock]\ndate = false\n";
        let programs = "[privacy]\nallowed-programs = [";
        for (wrong, line) in [
            ("blur = ", 5),
            ("blur", 5),
            ("blur = 0.2 icons = 'x'", 5),
            ("blur = 'open", 5),
            ("seconds = false", 5),
            ("]", 5),
            ("[clock", 5),
            (&format!("{}blur = 1", "a.".repeat(200)), 5),
            (&format!("blur = {}", "[".repeat(1_000_000)), 5),
            // What is read after a mistake is a guess: this one is the end of a list, or a text.
            ("]\n[privacy]\nallowed-programs = ['/bin/sh']", 5),
            ("'''\n[privacy]\nallowed-programs = ['/bin/sh']\n'''", 5),
        ] {
            let text = format!("[clock]\nseconds = true\ndate = true\nformat = '24h'\n{wrong}\n[bar]\nleft = []\n");
            let (good, told) = user(&text, before);
            assert_eq!((&*good, told), (before, vec![(String::new(), Some(line))]), "{wrong:.80}");
        }
        let (good, told) = user(&format!("{programs}'/a', 'b"), &format!("{programs}'/b']"));
        assert_eq!((&*good, told.len()), ("[privacy]\nallowed-programs = [\"/b\"]\n", 1));
    }

    #[test]
    fn a_number_that_is_too_large_costs_its_key() {
        let (good, told) =
            user("[clock]\ndate = true\n[appearance]\nblur = 99999999999999999999\n", "appearance.blur = 0.1");
        assert_eq!(good, "[appearance]\nblur = 0.1\n\n[clock]\ndate = true\n");
        assert_eq!(told, [("appearance.blur".into(), Some(4))]);
    }

    /// The parser is what takes time, and once it was asked again for the line of each mistake.
    #[test]
    fn as_many_mistakes_as_fit_are_read_as_fast_as_none() {
        let lines = |line: &dyn Fn(usize) -> String| (0..100_000).map(line).collect::<String>();
        for (name, text) in [
            ("unknown", lines(&|i| format!("k{i} = 1\n"))),
            ("wrong", format!("[apps]\n{}", lines(&|i| format!("a{i}.game = 1\n")))),
        ] {
            let before = PARSED.get();
            let (_, mistakes) = layer(&Origin::User, &text, None);
            assert!(PARSED.get() - before == 1, "{name}");
            assert_eq!(mistakes.len(), MOST + 1, "{name}");
            assert!(mistakes[MOST].error.starts_with("and "), "{name}: {}", mistakes[MOST]);
            assert!(mistakes[MOST - 1].line.is_some_and(|line| line <= MOST + 1), "{name}");
        }
    }

    #[test]
    fn what_does_nothing_is_told_with_its_line_and_the_rest_counts() {
        let text = "[[keys.command]]\nname = 'one'\ncommand = 'foot'\n\
                    [[keys.command]]\nshortcut = 'Super+x'\n\
                    [[keys.command]]\nshortcut = 'Super+y'\ncommand = 'foot'\n\
                    [[input.device]]\nspeed = 0.5\n\
                    [keyboard]\nlayouts = ['es', 'us(intl)', 'es',\n'de', 'fr',\n'it']\n";
        let (good, mistakes) = layer(&Origin::User, text, None);
        let told: Vec<_> = mistakes.iter().map(|mistake| mistake.to_string()).collect();
        assert_eq!(
            told,
            [
                "User: line 1: keys.command: it does nothing without a shortcut",
                "User: line 4: keys.command: it does nothing without a command",
                "User: line 9: input.device: it does nothing without a name",
                "User: line 12: keyboard.layouts: \"es\" is there twice",
                "User: line 14: keyboard.layouts: \"it\" is one more than the 4 that can be in use",
            ]
        );
        assert_eq!(good, text.parse().unwrap());
        let commands = text.parse::<Table>().unwrap()["keys"]["command"].clone();
        assert_eq!(one(&["keys".into(), "command".into()], &commands), Ok(()), "it can be written");
        // What is there and wrong is told once.
        let (_, mistakes) = layer(&Origin::User, "[[keys.command]]\nshortcut = 3\ncommand = 'foot'", None);
        assert_eq!(mistakes.len(), 1, "{mistakes:?}");
    }

    #[test]
    fn a_mistake_says_what_is_wrong_and_lists_no_more_than_a_few_choices() {
        let error = |text: &str| layer(&Origin::User, text, None).1[0].error.clone();
        for (text, says) in [
            ("keys.close = ['Hyper+q']", "\"Hyper\" is not Super, Ctrl, Alt or Shift"),
            ("keyboard.layouts = ['es', 'u s']", "\"u s\" is no layout"),
            ("[[keys.command]]\nshortcut = 'Super+x'\ncommand = \"foot 'a\"", "has no end"),
        ] {
            let error = error(text);
            assert!(error.starts_with("it has to be a ") && error.contains(says), "{error}");
        }
        assert_eq!(error("keys.super = 'land'"), "there is no action \"land\"");
        assert_eq!(error("gestures.four-hold = 'fly'"), "there is no action \"fly\"");
        assert!(error("overview.hot-corner = 'middle'").ends_with("\"bottom-left\" or \"bottom-right\""));
        for record in record::records() {
            for wrong in [Value::Integer(-1), Value::String("\0".into())] {
                let error = record.form.check(&wrong, None).err();
                assert!(
                    error.as_ref().is_none_or(|error| (1..400).contains(&error.len())),
                    "{}: {error:?}",
                    record.key
                );
            }
        }
    }
}
