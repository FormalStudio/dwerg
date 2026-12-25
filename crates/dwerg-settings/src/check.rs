//! What of a layer can be used.

use toml::{Table, Value};

use crate::{
    Origin, get,
    record::{self, Field, Form, Kind},
};

/// Something in a layer that does not count.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{origin:?}: {}{}{error}", line.map(|line| format!("line {line}: ")).unwrap_or_default(),
    if key.is_empty() { String::new() } else { format!("{key}: ") })]
pub struct Mistake {
    /// In which one.
    pub origin: Origin,
    /// Which key it costs, written as in the file: `appearance.blur`. Nothing when it costs the whole layer.
    pub key: String,
    /// Where it is, as far as that is known.
    pub line: Option<usize>,
    /// What is wrong.
    pub error: String,
}

/// The keys of a layer that are right, and what the others were `before`.
pub(crate) fn layer(origin: &Origin, text: &str, before: Option<&Table>, mistakes: &mut Vec<Mistake>) -> Table {
    match text.parse() {
        Ok(table) => {
            let mut check = Check { origin, text, before, mistakes };
            check.table(&record::root().kind, table, &mut Vec::new())
        }
        Err(error) => {
            let error: toml::de::Error = error;
            let line = error.span().map(|at| line_of(text, at.start));
            let error = error.message().to_owned();
            mistakes.push(Mistake { origin: origin.clone(), key: String::new(), line, error });
            before.cloned().unwrap_or_default()
        }
    }
}

/// Whether this can be the value at a place.
pub(crate) fn one(path: &[String], value: &Value) -> Result<(), String> {
    let mut all = value.clone();
    for name in path.iter().rev() {
        all = Table::from_iter([(name.clone(), all)]).into();
    }
    let Value::Table(all) = all else { return Err("it has no name".into()) };
    let mut mistakes = Vec::new();
    Check { origin: &Origin::User, text: "", before: None, mistakes: &mut mistakes }.table(
        &record::root().kind,
        all,
        &mut Vec::new(),
    );
    mistakes.into_iter().next().map_or(Ok(()), |Mistake { key, error, .. }| Err(format!("{key}: {error}")))
}

/// A name in the file, or the place in a list of tables.
#[derive(Clone, Debug)]
pub(crate) enum Step {
    Name(String),
    At(usize),
}

struct Check<'a> {
    origin: &'a Origin,
    text: &'a str,
    before: Option<&'a Table>,
    mistakes: &'a mut Vec<Mistake>,
}

impl Check<'_> {
    /// Goes through what is in a table or a map.
    fn table(&mut self, kind: &Kind, table: Table, path: &mut Vec<Step>) -> Table {
        let mut good = Table::new();
        for (name, value) in table {
            path.push(Step::Name(name.clone()));
            let found = match kind {
                Kind::Table(fields) => fields
                    .iter()
                    .find(|field| field.name == name)
                    .map(|Field { form, about, .. }| (form, about.and_then(|about| about.more.range))),
                Kind::Map(form) => Some((&**form, None)),
                _ => None,
            };
            let kept = match found {
                Some((form, range)) => self.value(form, range, value, path),
                None => self.wrong(path, "nothing has this name".into()),
            };
            path.pop();
            good.extend(kept.map(|value| (name, value)));
        }
        good
    }

    fn value(&mut self, form: &Form, range: Option<(f64, f64)>, value: Value, path: &mut Vec<Step>) -> Option<Value> {
        match (&form.kind, value) {
            (kind @ (Kind::Table(_) | Kind::Map(_)), Value::Table(table)) => {
                Some(Value::Table(self.table(kind, table, path)))
            }
            (Kind::List(each), Value::Array(values))
                if matches!(each.kind, Kind::Table(_)) && values.iter().all(Value::is_table) =>
            {
                let mut good = Vec::new();
                for (at, value) in values.into_iter().enumerate() {
                    path.push(Step::At(at));
                    good.extend(self.value(each, None, value, path));
                    path.pop();
                }
                Some(Value::Array(good))
            }
            (Kind::Table(_) | Kind::Map(_), _) => self.wrong(path, "it has to be a table".into()),
            (_, value) => match form.check(&value, range) {
                Ok(()) => Some(value),
                Err(error) => self.wrong(path, error),
            },
        }
    }

    /// Tells of a mistake, and returns what was there before.
    fn wrong(&mut self, path: &[Step], error: String) -> Option<Value> {
        let names = path.iter().map(|step| match step {
            Step::Name(name) => Some(name.clone()),
            Step::At(_) => None,
        });
        let line = line(self.text, path);
        // Which one of a list was which before is not known, so a value in it was nothing.
        let was = names.clone().collect::<Option<Vec<_>>>().and_then(|names| get(self.before?, &names).cloned());
        let key = record::key(&names.flatten().collect::<Vec<_>>());
        self.mistakes.push(Mistake { origin: self.origin.clone(), key, line, error });
        was
    }
}

fn line_of(text: &str, at: usize) -> usize {
    text.bytes().take(at).filter(|byte| *byte == b'\n').count() + 1
}

/// The line where the last name of a path is.
fn line(text: &str, path: &[Step]) -> Option<usize> {
    let file = toml_edit::Document::parse(text).ok()?;
    let [tables @ .., Step::Name(last)] = path else { return None };
    let table = crate::edit::table(file.as_item(), tables)?;
    Some(line_of(text, table.get_key_value(last)?.0.span()?.start))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::{Setting, table};

    table! {
        /// A file.
        pub struct File {
            /// Its rules.
            pub rule: Vec<Rule> = Vec::new() => Windows / Shown: "Rules",
        }

        /// A rule.
        pub struct Rule {
            /// Whose windows.
            pub app: Option<String> = None => Windows / Shown: "App",
            /// Where they go.
            pub space: Option<u32> = None => Windows / Shown: "Workspace" { range: Some((1., 36.)) },
        }
    }

    #[test]
    fn a_mistake_in_a_list_of_tables_costs_one_value_of_one_of_them() {
        for text in [
            "[[rule]]\napp = 'a'\nspace = 1\n[[rule]]\napp = 'b'\nspace = 99\n[[rule]]\napp = 3\nother = 1\nspace = 3",
            "rule = [{ app = 'a', space = 1 },\n\n\n\n\n{ app = 'b', space = 99 },\n\n{ app = 3,\nother = 1, space = 3 }]",
        ] {
            let mut mistakes = Vec::new();
            let mut check = Check { origin: &Origin::User, text, before: None, mistakes: &mut mistakes };
            let good = check.table(&File::kind(), text.parse().unwrap(), &mut Vec::new());
            let file: File = good.try_into().unwrap();
            let rules: Vec<_> = file.rule.iter().map(|rule| (rule.app.as_deref(), rule.space)).collect();
            assert_eq!(rules, [(Some("a"), Some(1)), (Some("b"), None), (None, Some(3))]);
            let mut told: Vec<_> = mistakes.iter().map(|mistake| (mistake.line, &*mistake.key)).collect();
            told.sort();
            assert_eq!(told, [(Some(6), "rule.space"), (Some(8), "rule.app"), (Some(9), "rule.other")]);
        }
    }
}
