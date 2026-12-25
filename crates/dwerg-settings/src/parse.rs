//! A settings file as it is written: each value with its place, and what of it is no TOML.

use serde::{Deserialize, de::IntoDeserializer};
use toml::{
    Spanned, Value,
    de::{DeTable, DeValue},
};

/// A place in a text where it is no TOML. The place is missing where the parser gave up.
pub(crate) struct Broken {
    pub at: Option<usize>,
    error: toml::de::Error,
}

impl Broken {
    /// Why it is none.
    pub(crate) fn why(&self) -> String {
        self.error.message().into()
    }
}

/// What a text says. All of it that could be understood is there, with values that stand for the broken ones.
pub(crate) struct Parsed<'a> {
    pub root: DeTable<'a>,
    /// In the order of the text.
    pub broken: Vec<Broken>,
}

#[cfg(test)]
thread_local! {
    /// How many texts this thread has parsed.
    pub(crate) static PARSED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(crate) fn parse(text: &str) -> Parsed<'_> {
    #[cfg(test)]
    PARSED.set(PARSED.get() + 1);
    let (root, errors) = DeTable::parse_recoverable(text);
    let broken = |error: toml::de::Error| Broken { at: error.span().map(|at| at.start), error };
    let mut broken: Vec<_> = errors.into_iter().map(broken).collect();
    broken.sort_by_key(|broken| broken.at);
    Parsed { root: root.into_inner(), broken }
}

/// A value by itself. Nothing for a number that is too large for any setting.
pub(crate) fn plain(value: Spanned<DeValue<'_>>) -> Result<Value, String> {
    Value::deserialize(value.into_deserializer()).map_err(|error: toml::de::Error| error.message().to_owned())
}

/// Whether it is written as `{ a = 1 }`, and not in headers or in the keys.
pub(crate) fn is_inline(text: &str, value: &Spanned<DeValue<'_>>) -> bool {
    value.get_ref().is_table() && text[value.span().start..].starts_with('{')
}

/// Whether it is written under headers of its own: `[[rule]]`.
pub(crate) fn is_sections(text: &str, value: &Spanned<DeValue<'_>>) -> bool {
    let first = value.get_ref().as_array().and_then(|all| all.iter().next());
    first.is_some_and(|first| first.get_ref().is_table() && text[first.span().start..].starts_with('['))
}

/// Whether it is written in other statements than one of its own.
pub(crate) fn is_spread(text: &str, value: &Spanned<DeValue<'_>>) -> bool {
    value.get_ref().is_table() && !is_inline(text, value) || is_sections(text, value)
}

/// The lines of a text, found once.
pub(crate) struct Lines(Vec<usize>);

impl Lines {
    pub(crate) fn of(text: &[u8]) -> Self {
        Self(text.iter().enumerate().filter(|(_, byte)| **byte == b'\n').map(|(at, _)| at).collect())
    }

    /// The number of the line that a place is on, from 1.
    pub(crate) fn number(&self, at: usize) -> usize {
        self.0.partition_point(|end| *end < at) + 1
    }

    /// Where the line that a place is on begins and ends, without its end.
    pub(crate) fn around(&self, at: usize) -> (usize, usize) {
        let next = self.0.partition_point(|end| *end < at);
        let start = next.checked_sub(1).map_or(0, |before| self.0[before] + 1);
        (start, self.0.get(next).copied().unwrap_or(usize::MAX))
    }
}
