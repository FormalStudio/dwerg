//! A settings file as it is written: each value with its place.

use serde::{Deserialize, de::IntoDeserializer};
use toml::{
    Spanned, Value,
    de::{DeTable, DeValue},
};

/// The first place where a text is no TOML, if that is known, and why.
pub(crate) struct Broken {
    pub at: Option<usize>,
    pub error: String,
}

#[cfg(test)]
thread_local! {
    /// How many texts this thread has parsed.
    pub(crate) static PARSED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// What a text says, if all of it is TOML. The parser can go on after a mistake, but what it reads then is a guess.
pub(crate) fn parse(text: &str) -> Result<DeTable<'_>, Broken> {
    #[cfg(test)]
    PARSED.set(PARSED.get() + 1);
    let (root, errors) = DeTable::parse_recoverable(text);
    let place = |error: &toml::de::Error| error.span().map(|at| at.start);
    match errors.iter().min_by_key(|error| place(error).unwrap_or(usize::MAX)) {
        Some(first) => Err(Broken { at: place(first), error: first.message().into() }),
        None => Ok(root.into_inner()),
    }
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
}
