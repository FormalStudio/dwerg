//! What is found outside of the shell: the user's files, and what apps say they have. It comes after the rows that are there
//! at once, and whoever takes longer only adds to the end, so nothing moves under the pointer.

use std::{collections::HashMap, path::PathBuf, time::Duration};

use dwerg_services::{
    files::{self, File, Wait},
    search::{self, Answers, Found, Provider, Question, Search as Asks},
};
use dwerg_settings::{FILES, Settings, providers};
use dwerg_ui::gpui::{App, AppContext, ClipboardItem, Context, Global, Task};

use super::{
    Results,
    index::{Words, fold},
    more::{Action, Row},
};
use crate::{model::Overview, search::Search, words};

/// The user's files are as patient as the providers, so that a word that is typed at once is one walk.
const PAUSE: Duration = Duration::from_millis(50);
/// How many files are shown.
const MOST: usize = 5;
/// How long an app has to open a window of its own before the one it had comes to the front.
const OPENS: Duration = Duration::from_millis(300);

/// `overview.providers`.
#[derive(Default)]
struct Wanted(Vec<String>);

impl Global for Wanted {}

/// How long a test has the providers take at most.
struct Limit(Duration);

impl Global for Limit {}

/// Has the providers take longer than they may, for a test on a machine that is slower than they are. Before the shell
/// starts.
pub fn wait_for_providers(limit: Duration, cx: &mut App) {
    cx.set_global(Limit(limit));
}

/// The settings are these now.
pub(crate) fn set(settings: &Settings, cx: &mut App) {
    cx.set_global(Wanted(settings.overview.providers.clone()));
}

/// How far the question is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Stage {
    /// Nobody is asked, or all have said what they have.
    #[default]
    Done,
    /// The first answers are not there yet.
    Asked,
    /// Some are slow.
    Slow,
}

#[derive(Default)]
pub(super) struct Outside {
    asks: Asks,
    there: Vec<Provider>,
    reading: Option<Task<()>>,
    asking: Option<Task<()>>,
    pub(super) stage: Stage,
}

enum Answer {
    Files(Vec<File>),
    Of(Provider, Found),
}

impl Outside {
    pub(super) fn new(cx: &App) -> Self {
        let mut asks = Asks::default();
        if let Some(Limit(limit)) = cx.try_global() {
            asks.limit = *limit;
        }
        Self { asks, ..Self::default() }
    }

    /// Those who are asked, in the user's order. Nothing stands for the user's files.
    fn wanted(&self, cx: &App) -> Vec<Option<Provider>> {
        let said = cx.try_global::<Wanted>().map(|wanted| &*wanted.0).unwrap_or_default();
        let there: HashMap<_, _> = self.there.iter().map(|provider| (&*provider.app, provider)).collect();
        let all = providers(said, self.there.iter().map(|provider| (&*provider.app, provider.on)));
        let on = all.into_iter().filter(|(_, is_on)| *is_on);
        on.filter_map(|(id, _)| if id == FILES { Some(None) } else { there.get(&*id).map(|of| Some((*of).clone())) })
            .collect()
    }
}

/// Whether others than the shell are asked for this text. A path is no name of anything.
pub(super) fn is_question(text: &str, query: &str) -> bool {
    query.chars().nth(1).is_some() && !text.starts_with(['/', '~'])
}

impl Results {
    /// The overview opens: who can be asked is read again, and nothing is known of an earlier search.
    pub fn meet(&mut self, cx: &mut Context<Search>) {
        self.outside.asks.forget();
        let read = cx.background_spawn(async { search::read(&search::folders(|name| std::env::var(name).ok())) });
        self.outside.reading = Some(cx.spawn(async move |search, cx| {
            let there = read.await;
            let _ = search.update(cx, |search, cx| {
                if search.results.outside.there != there {
                    search.results.outside.there = there;
                    search.ask(cx);
                }
            });
        }));
    }

    /// Takes back what is asked.
    pub fn leave(&mut self) {
        self.outside.asking = None;
        self.outside.stage = Stage::Done;
    }

    /// Asks everybody for the text, and nobody any longer for the one before.
    pub fn ask(&mut self, cx: &mut Context<Search>) {
        self.leave();
        if !self.asks {
            return;
        }
        let text = self.text.clone();
        let questions: Vec<_> =
            self.outside.wanted(cx).into_iter().filter_map(|of| self.question(of, &text, cx)).collect();
        if questions.is_empty() {
            self.more.truncate(self.local);
            return;
        }
        self.outside.stage = Stage::Asked;
        self.outside.asking = Some(cx.spawn(async move |search, cx| {
            let mut answers = Answers::new(questions);
            while let Some(some) = answers.next().await {
                let is_open = answers.is_open();
                if search.update(cx, |search, cx| search.results.arrive(some, is_open, cx)).is_err() {
                    return;
                }
            }
            let _ = search.update(cx, |search, cx| search.results.arrive(Vec::new(), false, cx));
        }));
    }

    fn question(&self, of: Option<Provider>, text: &str, cx: &Context<Search>) -> Option<Question<Answer>> {
        let Some(of) = of else {
            let home = std::env::var_os("HOME").map(PathBuf::from).filter(|home| home.is_absolute())?;
            let (wait, query) = (Wait::default(), fold(text));
            let (ends, timer) = (wait.ends(), cx.background_executor().timer(PAUSE));
            let walk = cx.background_spawn(async move {
                timer.await;
                files::find(&home, MOST, |name| Words::new(name, "").score(&query), &ends)
            });
            return Some(Box::pin(async move {
                let _wait = wait;
                Some(walk.await).filter(|files| !files.is_empty()).map(Answer::Files)
            }));
        };
        // What an app leaves behind when it is removed finds nothing.
        self.apps.read(cx).installed()?.get(&of.app)?;
        let answer = self.outside.asks.ask(&of, text);
        Some(Box::pin(async move { Some(Answer::Of(of, answer.await?)) }))
    }

    fn arrive(&mut self, answers: Vec<Answer>, is_open: bool, cx: &mut Context<Search>) {
        let (before, stage) = (self.more.len(), if is_open { Stage::Slow } else { Stage::Done });
        let is_first = std::mem::replace(&mut self.outside.stage, stage) == Stage::Asked;
        if is_first {
            // Until now those of the text before stood here.
            self.more.truncate(self.local);
        }
        for answer in answers {
            match answer {
                Answer::Files(files) => self.more.extend(files.into_iter().map(|file| Row::from_file(file.path))),
                Answer::Of(of, found) => {
                    let rows = self.rows_of(&of, found, cx);
                    self.more.extend(rows);
                }
            }
        }
        self.selected = self.selected.min((self.found.len() + self.more.len()).saturating_sub(1));
        if is_first || self.more.len() != before || self.found.is_empty() && self.more.is_empty() {
            cx.notify();
        }
    }

    fn rows_of(&self, of: &Provider, found: Found, cx: &App) -> Vec<Row> {
        let apps = self.apps.read(cx);
        let Some(app) = apps.installed().and_then(|apps| apps.get(&of.app)) else { return Vec::new() };
        let more = (found.others > 0)
            .then(|| Row::of_app(app, &words::more_results(found.others), "", Action::All(of.clone())));
        let hits = found.hits.into_iter().map(|hit| {
            let action = Action::Hit { of: of.clone(), id: hit.id, copies: hit.copies };
            Row::of_app(app, &hit.name, &hit.description, action)
        });
        hits.chain(more).collect()
    }

    /// Has the app show a result, or all of them without one.
    pub(super) fn show(&self, of: &Provider, hit: Option<(String, Option<String>)>, cx: &mut App) {
        let (asks, text, provider) = (self.outside.asks.clone(), self.text.clone(), of.clone());
        let is_copied = hit.as_ref().is_some_and(|(_, copies)| copies.is_some());
        let id = hit.map(|(id, copies)| {
            if let Some(copies) = copies {
                cx.write_to_clipboard(ClipboardItem::new_string(copies));
            }
            id
        });
        self.desktop.read(cx).show(Overview::Closed);
        let windows = self.apps.read(cx).windows_of(&of.app);
        let shown = cx.background_spawn(async move {
            let shown = match id {
                Some(id) => asks.activate(&provider, &id, &text).await,
                None => asks.launch(&provider, &text).await,
            };
            shown.inspect_err(|error| tracing::warn!("{} does not show its result: {error}", provider.app)).is_ok()
        });
        let (apps, desktop, app) = (self.apps.clone(), self.desktop.clone(), of.app.clone());
        let turns = desktop.read(cx).turns();
        cx.spawn(async move |cx| {
            if !shown.await || is_copied || windows.is_empty() {
                return;
            }
            // Whoever has gone elsewhere since stays there.
            if cx.update(|cx| desktop.read(cx).turns() != turns) {
                return;
            }
            // The protocol has no activation token, so an app that has a window can not bring it to the front itself.
            cx.background_executor().timer(OPENS).await;
            cx.update(|cx| {
                if desktop.read(cx).turns() != turns {
                    return;
                }
                let now = apps.read(cx).windows_of(&app);
                if let Some(window) = now.first().filter(|_| now.iter().all(|window| windows.contains(window))) {
                    desktop.read(cx).activate(*window);
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_letter_a_path_and_nothing_ask_nobody() {
        for (text, is) in
            [("", false), ("a", false), ("ab", true), ("/usr", false), ("~/no", false), ("é", false), ("- -", false)]
        {
            assert_eq!(is_question(text, &fold(text)), is, "{text}");
        }
    }
}
