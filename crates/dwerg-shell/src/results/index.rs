//! An index of the names and words that desktop files give, built when the files change.

use std::{
    collections::HashMap,
    fmt::Write,
    fs,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

use dwerg_services::apps::App as Installed;
use dwerg_ui::gpui::{App, AppContext, SharedString, Task};
use icu_normalizer::DecomposingNormalizerBorrowed;

use crate::apps::one_line;

#[derive(Clone)]
pub(crate) struct Item {
    pub id: SharedString,
    pub name: SharedString,
    pub icon: SharedString,
    /// Whether only its launcher knows of it.
    pub is_game: bool,
    pub(super) words: Words,
}

#[derive(Clone)]
pub(super) struct Words {
    name: String,
    other: String,
}

pub(super) fn fold(text: &str) -> String {
    let lower = text.to_lowercase();
    let plain = DecomposingNormalizerBorrowed::new_nfd().normalize(&lower);
    let plain = plain.replace(|c| matches!(c, '\u{300}'..='\u{36f}' | '\u{64b}'..='\u{65f}'), "");
    plain
        .split(|c: char| !c.is_alphanumeric() && c != '+')
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

impl Words {
    pub fn new(name: &str, other: &str) -> Self {
        Self { name: fold(name), other: fold(other) }
    }

    pub fn exact(&self, query: &str) -> bool {
        self.name == query
    }

    pub fn score(&self, query: &str) -> Option<i32> {
        self.score_with_help(query, "")
    }

    pub fn score_with_help(&self, query: &str, help: &str) -> Option<i32> {
        if query.is_empty() {
            return None;
        }
        if self.exact(query) {
            return Some(100);
        }
        let mut rank = 80;
        for term in query.split_whitespace() {
            let value = if self.name.split_whitespace().any(|word| word == term) {
                80
            } else if self.name.starts_with(term) {
                72
            } else if self.name.split_whitespace().any(|word| word.starts_with(term)) {
                68
            } else if self.other.split_whitespace().any(|word| word.starts_with(term)) {
                54
            } else if self.name.contains(term) {
                45
            } else if self.other.contains(term) {
                34
            } else if !help.is_empty()
                && term.chars().nth(3).is_some()
                && help.split_whitespace().any(|word| word.starts_with(term))
            {
                20
            } else {
                return None;
            };
            rank = rank.min(value);
        }
        Some(rank)
    }
}

pub(super) fn catalog<'a>(apps: impl Iterator<Item = &'a Installed>) -> Vec<Item> {
    let mut items: Vec<_> = apps
        .map(|app| {
            let other = format!("{} {}", app.generic_name, app.keywords.join(" "));
            Item {
                id: app.id.clone().into(),
                name: one_line(&app.name),
                icon: app.icon.clone().into(),
                is_game: app.game,
                words: Words::new(&app.name, &other),
            }
        })
        .collect();
    items.sort_by(|a, b| (a.is_game, &a.words.name).cmp(&(b.is_game, &b.words.name)));
    for i in 0..items.len() {
        let same = |other: &Item| items[i].words.name == other.words.name;
        if i > 0 && same(&items[i - 1]) || items.get(i + 1).is_some_and(same) {
            items[i].name = format!("{} ({})", items[i].name, one_line(&items[i].id)).into();
        }
    }
    items
}

/// Only app ids are kept. A use loses half its weight in thirty days.
#[derive(Default)]
pub(super) struct History {
    file: Option<PathBuf>,
    uses: HashMap<String, (f64, u64)>,
    saving: Option<Task<()>>,
}

pub(super) fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

impl History {
    pub fn load() -> Self {
        let file = dwerg_settings::kept_file(|name| std::env::var_os(name)).map(|file| file.with_file_name("apps"));
        let text = file.as_ref().and_then(|path| fs::read_to_string(path).ok()).unwrap_or_default();
        Self { file, uses: Self::read(&text), saving: None }
    }

    fn read(text: &str) -> HashMap<String, (f64, u64)> {
        text.lines()
            .filter_map(|line| {
                let mut fields = line.split('\t');
                let id = fields.next()?;
                let count: f64 = fields.next()?.parse().ok()?;
                let last = fields.next()?.parse().ok()?;
                (count.is_finite() && count > 0.).then(|| (id.to_owned(), (count, last)))
            })
            .collect()
    }

    fn count(&self, id: &str, time: u64) -> f64 {
        self.uses.get(id).map_or(0., |(count, last)| count * 0.5_f64.powf(time.saturating_sub(*last) as f64 / 2592000.))
    }

    pub fn bonus(&self, id: &str, time: u64) -> i32 {
        ((1. + self.count(id, time)).log2() * 6.).round().min(15.) as i32
    }

    pub fn choose(&mut self, id: &str, cx: &App) {
        if id.contains(['\n', '\t', '\r']) {
            return;
        }
        let time = now();
        self.uses.insert(id.to_owned(), (self.count(id, time) + 1., time));
        let Some(file) = self.file.clone() else { return };
        let mut text = String::new();
        for id in self.uses.keys() {
            let count = self.count(id, time);
            if count >= 0.1 {
                let _ = writeln!(text, "{id}\t{count:.3}\t{time}");
            }
        }
        let before = self.saving.take();
        self.saving = Some(cx.background_spawn(async move {
            if let Some(before) = before {
                before.await;
            }
            let write = || {
                if let Some(dir) = file.parent() {
                    fs::create_dir_all(dir)?;
                }
                let new = file.with_extension("new");
                fs::write(&new, text)?;
                fs::rename(new, &file)
            };
            if let Err(error) = write() {
                tracing::warn!("could not save app use: {error}");
            }
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_can_come_from_any_part_of_a_localized_entry() {
        let app = Installed {
            name: "Café Writer".into(),
            generic_name: "Éditeur de texte".into(),
            keywords: vec!["journal".into()],
            ..Installed::default()
        };
        let apps = catalog([&app].into_iter());
        let score = |query| apps[0].words.score(&fold(query));
        assert!(score("CAFE") > score("édit"));
        assert!(score("journal wr tex").is_some());
        assert!(score("café unrelated").is_none());
        assert!(score("  ").is_none());
        assert!(Words::new("المحرر", "").score("المحرر").is_some());
    }

    #[test]
    fn learning_can_break_a_tie_but_never_beats_the_exact_name() {
        let history = History { uses: History::read("a\t1000\t1\nb\tNaN\t0\n"), ..History::default() };
        assert!(history.bonus("a", 1) > history.bonus("b", 1));
        assert_eq!(history.bonus("a", 100000000), 0);
        let exact = Words::new("Paint", "").score("paint");
        assert!(exact > Words::new("Paint Studio", "").score("paint").map(|score| score + history.bonus("a", 1)));
    }
}
