//! What of a layer can be used.

use serde::Deserialize;
use toml::{Table, Value};

use crate::{Origin, Values};

/// Something in a layer that does not count.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{origin:?}: {}{key}: {error}", line.map(|line| format!("line {line}: ")).unwrap_or_default())]
pub struct Mistake {
    /// In which one.
    pub origin: Origin,
    /// Which key it costs, written as in the file: `appearance.dark`. Nothing when it costs the whole layer.
    pub key: String,
    /// Where it is, as far as `error` does not say it.
    pub line: Option<usize>,
    /// What is wrong.
    pub error: String,
}

/// The keys of a layer that are right, and what the others were `before`.
pub(crate) fn layer(origin: &Origin, text: &str, before: Option<&Table>, mistakes: &mut Vec<Mistake>) -> Table {
    match text.parse() {
        Ok(table) => Check { origin, text, before, mistakes }.sift(table, &mut Vec::new()),
        Err(error) => {
            let error: toml::de::Error = error;
            mistakes.push(Mistake { origin: origin.clone(), key: String::new(), line: None, error: error.to_string() });
            before.cloned().unwrap_or_default()
        }
    }
}

struct Check<'a> {
    origin: &'a Origin,
    text: &'a str,
    before: Option<&'a Table>,
    mistakes: &'a mut Vec<Mistake>,
}

impl Check<'_> {
    fn sift(&mut self, table: Table, path: &mut Vec<String>) -> Table {
        let mut good = Table::new();
        for (key, value) in table {
            path.push(key.clone());
            let kept = match (fits(path, &value), value) {
                (Ok(()), value) => Some(value),
                (Err(_), Value::Table(below)) if fits(path, &Value::Table(Table::new())).is_ok() => {
                    Some(Value::Table(self.sift(below, path)))
                }
                (Err(error), _) => {
                    self.mistakes.push(Mistake {
                        origin: self.origin.clone(),
                        key: path.join("."),
                        line: line(self.text, path),
                        error: error.message().to_owned(),
                    });
                    self.was(path).cloned()
                }
            };
            path.pop();
            good.extend(kept.map(|value| (key, value)));
        }
        good
    }

    fn was(&self, path: &[String]) -> Option<&Value> {
        let (first, rest) = path.split_first()?;
        rest.iter().try_fold(self.before?.get(first)?, |value, key| value.get(key))
    }
}

/// Whether the settings can have this at this place.
fn fits(path: &[String], value: &Value) -> Result<(), toml::de::Error> {
    let all =
        path.iter().rev().fold(value.clone(), |value, key| Value::Table(Table::from_iter([(key.clone(), value)])));
    Values::deserialize(all).map(drop)
}

fn line(text: &str, path: &[String]) -> Option<usize> {
    let file = toml_edit::Document::parse(text).ok()?;
    let (last, tables) = path.split_last()?;
    let table = tables
        .iter()
        .try_fold(file.as_table() as &dyn toml_edit::TableLike, |table, key| table.get(key)?.as_table_like())?;
    let at = table.get_key_value(last)?.0.span()?.start;
    Some(text[..at].matches('\n').count() + 1)
}
