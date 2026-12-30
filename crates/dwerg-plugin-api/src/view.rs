//! What a script answers with. The shell draws it, so it says what something is and never how it looks.

use serde::Deserialize;

use super::is_line;

/// The most rows of a section.
pub const MOST_ROWS: usize = 16;
/// The most reminders of one answer.
pub const MOST_REMINDERS: usize = 200;

/// The answer of `view(input)`.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct View {
    /// Something for the bar.
    pub bar: Option<BarItem>,
    /// A list in the calendar menu, under the world clocks.
    pub section: Option<Section>,
    /// Shows the user's events in the calendar menu. It needs the permission `events`.
    pub agenda: bool,
}

/// An icon and a few letters in the bar.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BarItem {
    /// The name of a symbolic icon that the shell knows.
    #[serde(default)]
    pub icon: Option<String>,
    /// The letters.
    pub text: String,
    /// What a screen reader says for both.
    pub label: String,
}

/// Rows under a heading.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Section {
    /// The heading.
    pub title: String,
    /// The rows.
    pub rows: Vec<Row>,
}

/// A row of a [`Section`].
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Row {
    /// The name of a symbolic icon that the shell knows.
    #[serde(default)]
    pub icon: Option<String>,
    /// Where a line begins.
    pub title: String,
    /// Smaller, before the value.
    #[serde(default)]
    pub detail: String,
    /// Where a line ends.
    #[serde(default)]
    pub value: String,
    /// Belongs to the row above it.
    #[serde(default)]
    pub minor: bool,
}

/// One of the answers of `reminders(input)`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Reminder {
    /// The number of the event in the input.
    pub event: usize,
    /// When to say it, in seconds of the Unix time.
    pub at: i64,
}

impl View {
    /// Whether all of it can be drawn.
    pub fn is_drawable(&self) -> bool {
        let short = |text: &str| text.is_empty() || is_line(text, 128);
        let icon = |icon: &Option<String>| icon.as_ref().is_none_or(|name| is_line(name, 64));
        self.bar.as_ref().is_none_or(|bar| icon(&bar.icon) && is_line(&bar.text, 32) && is_line(&bar.label, 128))
            && self.section.as_ref().is_none_or(|section| {
                let row =
                    |row: &Row| icon(&row.icon) && is_line(&row.title, 128) && short(&row.detail) && short(&row.value);
                is_line(&section.title, 64) && section.rows.len() <= MOST_ROWS && section.rows.iter().all(row)
            })
    }
}
