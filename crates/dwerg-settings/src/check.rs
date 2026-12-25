//! What of a layer can be used.

use toml::{
    Spanned, Table, Value,
    de::{DeTable, DeValue},
};

use crate::{
    Origin, get,
    parse::{Broken, Lines, Parsed, is_inline, is_spread, parse, plain},
    record::{self, Form, Kind, Plugin},
};

/// More of them help nobody, and a file can have as many as it has bytes.
pub(crate) const MOST: usize = 100;
/// How often a text is read again without the lines at which the parser ended.
const TRIES: usize = 3;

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
/// there are besides.
///
/// While a part of the text is no TOML, a key that is nowhere in the rest stays as it was too, since it can be in that
/// part.
pub(crate) fn layer(origin: &Origin, text: &str, before: Option<&Table>) -> (Table, Vec<Mistake>) {
    mended(origin, text, before, Vec::new(), TRIES)
}

/// The same for a text where some lines were `lost` already.
fn mended(
    origin: &Origin,
    text: &str,
    before: Option<&Table>,
    mut lost: Vec<Broken>,
    tries: usize,
) -> (Table, Vec<Mistake>) {
    let Parsed { root, mut broken } = parse(text);
    if tries > 0
        && let Some(text) = without_bare_keys(text, &mut broken, &mut lost)
    {
        return mended(origin, &text, before, lost, tries - 1);
    }
    broken.append(&mut lost);
    broken.sort_by_key(|broken| broken.at);
    let lines = Lines::of(text.as_bytes());
    let told = vec![false; broken.len()];
    let mut check = Check { origin, text, lines, broken: &broken, told, before, mistakes: Vec::new(), more: 0 };
    let mut good = Table::new();
    if broken.iter().all(|broken| broken.at.is_some()) {
        good = check.table(&record::root().kind, None, root, false, &mut Vec::new());
    }
    for (number, broken) in broken.iter().enumerate() {
        if !check.told[number] {
            check.tell(&[], broken.at, || broken.why());
        }
    }
    if let Some(before) = before.filter(|_| !broken.is_empty()) {
        fill(&mut good, before);
    }
    let Check { mut mistakes, more, .. } = check;
    mistakes.sort_by_key(|mistake| mistake.line);
    if more > 0 {
        let error = format!("and {more} more mistakes");
        mistakes.push(Mistake { origin: origin.clone(), key: String::new(), line: None, error });
    }
    (good, mistakes)
}

/// The parser ends at a line with a key and no value, as somebody leaves it who is not done. With spaces in its place the
/// rest can be read, and every place in the text is where it was. Nothing when there is no such line.
fn without_bare_keys(text: &str, broken: &mut Vec<Broken>, lost: &mut Vec<Broken>) -> Option<String> {
    let lines = Lines::of(text.as_bytes());
    let line = |broken: &Broken| {
        let (start, end) = lines.around(broken.at?);
        let line = &text[start..end.min(text.len())];
        let bare = !line.contains('=') && !line.trim_start().starts_with('[') && !line.trim().is_empty();
        bare.then_some(start..start + line.len())
    };
    let bare: Vec<_> = broken.extract_if(.., |broken| line(broken).is_some()).collect();
    let mut mended = text.as_bytes().to_vec();
    bare.iter().filter_map(line).for_each(|line| mended[line].fill(b' '));
    let found = !bare.is_empty();
    lost.extend(bare);
    String::from_utf8(mended).ok().filter(|_| found)
}

/// The first place where the user's file is no TOML.
pub(crate) fn broken(text: &str) -> Option<Mistake> {
    let first = parse(text).broken.into_iter().next()?;
    let line = first.at.map(|at| Lines::of(text.as_bytes()).number(at));
    Some(Mistake { origin: Origin::User, key: String::new(), line, error: first.why() })
}

/// Adds what is only in the other one.
fn fill(table: &mut Table, other: &Table) {
    for (name, value) in other {
        match (table.get_mut(name), value) {
            (Some(Value::Table(table)), Value::Table(value)) => fill(table, value),
            (Some(_), _) => {}
            (None, _) => drop(table.insert(name.clone(), value.clone())),
        }
    }
}

/// Whether this can be the value at a place.
pub(crate) fn one(path: &[String], value: &Value) -> Result<(), String> {
    let mut all = value.clone();
    for name in path.iter().rev() {
        all = Table::from_iter([(name.clone(), all)]).into();
    }
    let text = toml::to_string(&all).map_err(|error| error.to_string())?;
    let (_, mistakes) = layer(&Origin::User, &text, None);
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
    text: &'a str,
    lines: Lines,
    broken: &'a [Broken],
    /// Which of those were told with their key.
    told: Vec<bool>,
    before: Option<&'a Table>,
    mistakes: Vec<Mistake>,
    /// How many there are after the most that are told.
    more: usize,
}

/// A value on its way through the check, with its key's place.
struct Said<'a> {
    at: usize,
    value: Spanned<DeValue<'a>>,
    /// Whether it is inside of a value that is one statement.
    within: bool,
}

impl Check<'_> {
    /// Goes through what is in a table or a map. The range is that of the values in a map.
    fn table(
        &mut self,
        kind: &Kind,
        range: Option<(f64, f64)>,
        table: DeTable<'_>,
        within: bool,
        path: &mut Vec<Step>,
    ) -> Table {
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
            let broken =
                if within || is_spread(self.text, &value) { None } else { self.broken_in(at, value.span().end) };
            let kept = if let Some(broken) = broken {
                let broken = &self.broken[broken];
                self.wrong(path, broken.at.unwrap_or(at), || broken.why())
            } else {
                match found {
                    Some((_, _, false)) if matches!(self.origin, Origin::Plugin(_)) => {
                        self.tell(path, Some(at), || "a plugin may not set it".into());
                        None
                    }
                    Some((form, range, _)) => self.value(form, range, Said { at, value, within }, path),
                    None => self.wrong(path, at, || "nothing has this name".into()),
                }
            };
            path.pop();
            good.extend(kept.map(|value| (name, value)));
        }
        good
    }

    /// The first error in a statement whose last name and whose value are there. It has the rest of its line too, where
    /// what is missing would be.
    fn broken_in(&mut self, name: usize, end: usize) -> Option<usize> {
        if self.broken.is_empty() {
            return None;
        }
        let (start, line_end) = self.lines.around(name);
        let end = end.max(line_end);
        let all = self.broken;
        let first = all.partition_point(|broken| broken.at < Some(start));
        let count = all[first..].iter().take_while(|broken| broken.at.is_some_and(|at| at <= end)).count();
        self.told[first..first + count].fill(true);
        (count > 0).then_some(first)
    }

    fn value(
        &mut self,
        form: &Form,
        range: Option<(f64, f64)>,
        Said { at, value, within }: Said<'_>,
        path: &mut Vec<Step>,
    ) -> Option<Value> {
        let within = within || !is_spread(self.text, &value);
        let is_tables = |value: &DeValue<'_>| {
            value.as_array().is_some_and(|values| values.iter().all(|value| value.get_ref().is_table()))
        };
        match &form.kind {
            kind @ (Kind::Table(_) | Kind::Map(_)) => match value.into_inner() {
                DeValue::Table(table) => Some(self.table(kind, range, table, within, path).into()),
                _ => self.wrong(path, at, || "it has to be a table".into()),
            },
            Kind::List(each) if matches!(each.kind, Kind::Table(_)) && is_tables(value.get_ref()) => {
                let DeValue::Array(values) = value.into_inner() else { return None };
                let mut good = Vec::new();
                for (number, value) in values.into_iter().enumerate() {
                    path.push(Step::At(number));
                    let within = is_inline(self.text, &value);
                    good.extend(self.value(each, None, Said { at: value.span().start, value, within }, path));
                    path.pop();
                }
                Some(Value::Array(good))
            }
            _ => match plain(value).and_then(|value| form.check(&value, range).map(|()| value)) {
                Ok(value) => Some(value),
                Err(error) => self.wrong(path, at, || error),
            },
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
        let names = path.iter().filter_map(|step| if let Step::Name(name) = step { Some(name.clone()) } else { None });
        let key = record::key(&names.collect::<Vec<_>>());
        let line = at.map(|at| self.lines.number(at));
        self.mistakes.push(Mistake { origin: self.origin.clone(), key, line, error: error() });
    }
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
            pub space: Option<u32> = None => Windows / Shown: "Workspace" { range: Some((1., 36.)) },
        }
    }

    /// What of a [`File`] is right, and where the mistakes are.
    fn file(text: &str) -> (File, Vec<(Option<usize>, String)>) {
        let (mistakes, lines) = (Vec::new(), Lines::of(text.as_bytes()));
        let origin = &Origin::User;
        let mut check = Check { origin, text, lines, broken: &[], told: vec![], before: None, mistakes, more: 0 };
        let good = check.table(&File::kind(), None, parse(text).root, false, &mut Vec::new());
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
    fn what_is_no_toml_costs_its_statement() {
        let before = "[clock]\ndate = false\n[fonts]\nscale = 1.5\n[appearance]\nblur = 0.1\n";
        for (wrong, key) in [
            ("blur = ", "appearance.blur"),
            ("blur = 0.2.3", "appearance.blur"),
            ("blur = 0.2 icons = 'x'", "appearance.blur"),
            ("blur = 'open", "appearance.blur"),
            ("blur = 99999999999999999999", "appearance.blur"),
            ("blur", "appearance.blur"),
            ("blur\na.b # x\nx y", ""),
            ("= 3", "appearance.\"\""),
            ("cursor-size = 48", ""),
        ] {
            let text = format!("[clock]\nseconds = true\n[appearance]\ncursor-size = 32\n{wrong}\n[bar]\nleft = []\n");
            let (good, told) = user(&text, before);
            let good: Table = good.parse().unwrap();
            assert_eq!(told[0].1, Some(5), "{wrong}: {told:?}");
            assert!(
                told.len() == wrong.lines().count() && (told[0].0 == key || told[0].0.is_empty()),
                "{wrong}: {told:?}"
            );
            // What is right counts, and what is not there can be in the broken part.
            let said = |table: &str, name: &str| {
                get(&good, &[table.into(), name.into()]).map(Value::to_string).unwrap_or_default()
            };
            assert_eq!((said("clock", "seconds"), said("appearance", "cursor-size")), ("true".into(), "32".into()));
            assert_eq!((said("bar", "left"), said("appearance", "blur")), ("[]".into(), "0.1".into()), "{wrong}");
            if !wrong.contains("999") {
                assert_eq!(said("fonts", "scale"), "1.5", "{wrong}");
            }
        }
        let (good, told) = user("[clock\nseconds = true\n[bar]\nleft = []\n", "[clock]\nseconds = false\n");
        assert_eq!((&*good, told), ("[bar]\nleft = []\n\n[clock]\nseconds = false\n", vec![(String::new(), Some(1))]));
        // A bracket that is never closed takes all that follows.
        let (good, _) = user("[bar]\nleft = [\n[clock]\ndate = true\n", "[clock]\ndate = false\n");
        assert_eq!(good, "[bar]\n\n[clock]\ndate = false\n");
    }

    #[test]
    fn what_nobody_can_read_leaves_everything_as_it_was() {
        let deep = format!("[clock]\ndate = true\n[bar]\n{}left = 1\n", "a.".repeat(200));
        assert_eq!(user(&deep, "[clock]\ndate = false\n").0, "[clock]\ndate = false\n");
        let brackets = format!("[clock]\ndate = true\n[bar]\nleft = {}", "[".repeat(1_000_000));
        let (good, told) = user(&brackets, "[clock]\ndate = false\n[bar]\nleft = []\n");
        assert_eq!((&*good, told), ("[bar]\nleft = []\n\n[clock]\ndate = true\n", vec![("bar.left".into(), Some(4))]));
    }

    /// The parser is what takes time, and once it was asked again for the line of each mistake.
    #[test]
    fn as_many_mistakes_as_fit_are_read_as_fast_as_none() {
        let lines = |line: &dyn Fn(usize) -> String| (0..100_000).map(line).collect::<String>();
        for (name, text) in [
            ("unknown", lines(&|i| format!("k{i} = 1\n"))),
            ("wrong", format!("[apps]\n{}", lines(&|i| format!("a{i}.game = 1\n")))),
            ("broken", lines(&|i| format!("k{i} = \n"))),
            ("twice", "[clock]\n".repeat(100_000)),
            ("open", lines(&|i| format!("k{i} = [\n"))),
        ] {
            let before = PARSED.get();
            let (_, mistakes) = layer(&Origin::User, &text, None);
            assert!(PARSED.get() - before <= 1 + TRIES, "{name}");
            assert_eq!(mistakes.len(), MOST + 1, "{name}");
            assert!(mistakes[MOST].error.starts_with("and "), "{name}: {}", mistakes[MOST]);
            assert!(mistakes[MOST - 1].line.is_some_and(|line| line < 110 || name == "open"), "{name}");
        }
    }
}
