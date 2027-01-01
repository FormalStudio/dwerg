//! The thread that writes the file, so that the one that draws never waits for a disk. It is also the one that takes
//! displays back to what they were when nobody says that they can be seen: a window on a dark display draws nothing, and may
//! not be asked to look at a clock.

use std::{
    cmp::Reverse,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use async_channel::Sender;
use dwerg_settings::{Monitor, NotWritten, SaidOf, Trial, take_back, write, write_displays};
use toml::Value;

use crate::{News, workspaces::NAMES};

/// How long displays that nobody says can be seen stay as they are.
pub const TIME: Duration = Duration::from_secs(15);

/// How long it is until they are taken back once more when that has failed.
const AGAIN: Duration = Duration::from_secs(2);

/// A change that is not in the file yet. Without a value the key goes from it.
struct Change {
    key: String,
    number: u64,
    /// What whoever made it knew to be there.
    was: Option<Value>,
    value: Option<Value>,
}

impl Change {
    /// What is written where `now` is in the file. Of a list of tables or of names that somebody else has changed meanwhile,
    /// only what the user has changed becomes theirs. The names of workspaces go by their places, so there the last counts.
    fn over(&self, now: Option<Value>) -> Option<Value> {
        let names = |value: &Option<Value>| value.clone()?.try_into::<Vec<String>>().ok();
        if self.key != NAMES
            && now != self.was
            && let (Some(was), Some(mine), Some(now)) = (names(&self.was), names(&self.value), names(&now))
        {
            let places = mine.iter().filter_map(|name| was.iter().position(|old| old == name));
            // The order is theirs, unless the user has changed it.
            let (first, last) = if places.is_sorted() { (&now, &mine) } else { (&mine, &now) };
            let stays = |name: &&String| match was.contains(name) {
                true => mine.contains(name) && now.contains(name),
                false => true,
            };
            let mut all: Vec<String> = first.iter().filter(stays).cloned().collect();
            // What is only in the other stands before the same name as there.
            for (at, name) in last.iter().enumerate().rev().filter(|(_, name)| stays(name)) {
                if !all.contains(name) {
                    let next = last[at + 1..].iter().find_map(|next| all.iter().position(|one| one == next));
                    all.insert(next.unwrap_or(all.len()), name.clone());
                }
            }
            return Some(all.into());
        }
        let is_list = |value: &Option<Value>| match value {
            Some(Value::Array(all)) => all.iter().all(Value::is_table),
            Some(_) => false,
            None => true,
        };
        let is_emptied = self.value.as_ref().and_then(Value::as_array).is_some_and(Vec::is_empty);
        if now == self.was || is_emptied || ![&now, &self.was, &self.value].into_iter().all(is_list) {
            return self.value.clone();
        }
        let list = |value: &Option<Value>| value.as_ref().and_then(Value::as_array).cloned().unwrap_or_default();
        let all = merged(&list(&self.was), &list(&self.value), list(&now));
        (!all.is_empty()).then_some(Value::Array(all))
    }
}

/// A list of tables that was `was` with what the user did to it, which is `mine`, and what somebody else did, which is
/// `now`. Where both have changed the same, the user's counts. The order is somebody else's unless the user has changed
/// it, and then what is only in theirs comes last.
fn merged(was: &[Value], mine: &[Value], now: Vec<Value>) -> Vec<Value> {
    let (to_mine, to_now) = (pairs(was, mine), pairs(was, &now));
    let mut all = Vec::new();
    for (at, one) in mine.iter().enumerate() {
        let Some(old) = to_mine.iter().position(|to| *to == Some(at)) else {
            // Both can have added the same.
            if !now.contains(one) || was.contains(one) {
                all.push((None, one.clone()));
            }
            continue;
        };
        match to_now[old] {
            Some(there) => all.push((Some(there), with_changes(&was[old], one, now[there].clone()))),
            None if *one != was[old] => all.push((None, one.clone())),
            None => {}
        }
    }
    let theirs = now.into_iter().enumerate().filter(|(at, _)| !to_now.contains(&Some(*at)));
    all.extend(theirs.map(|(at, one)| (Some(at), one)));
    if to_mine.iter().flatten().is_sorted() {
        all.sort_by_key(|(at, _)| at.unwrap_or(usize::MAX));
    }
    all.into_iter().map(|(_, one)| one).collect()
}

/// Which of the new tables each of the old ones has become, where two of the same app and title belong together, and then
/// the two that have the most in common.
fn pairs(old: &[Value], new: &[Value]) -> Vec<Option<usize>> {
    let same = |old: &Value, new: &Value| {
        let (Some(old), Some(new)) = (old.as_table(), new.as_table()) else { return 0 };
        old.iter().filter(|(name, value)| new.get(*name) == Some(*value)).count()
    };
    let is_about = |old: &Value, new: &Value| ["app", "title"].map(|name| old.get(name) == new.get(name));
    let each = old.iter().enumerate().flat_map(|old| new.iter().enumerate().map(move |new| (old, new)));
    let mut all: Vec<_> = each
        .map(|((at, old), (to, new))| {
            ((old != new, Reverse((is_about(old, new), same(old, new))), at.abs_diff(to)), at, to)
        })
        .filter(|((differ, Reverse((_, same)), _), ..)| !differ || *same > 0)
        .collect();
    all.sort();
    let mut pairs = vec![None; old.len()];
    for (_, at, to) in all {
        if pairs[at].is_none() && !pairs.contains(&Some(to)) {
            pairs[at] = Some(to);
        }
    }
    pairs
}

/// A table with what differs between two others.
fn with_changes(was: &Value, mine: &Value, mut now: Value) -> Value {
    if let (Some(was), Some(mine), Some(now)) = (was.as_table(), mine.as_table(), now.as_table_mut()) {
        for name in was.keys().chain(mine.keys()).filter(|name| was.get(*name) != mine.get(*name)) {
            match mine.get(name) {
                Some(value) => _ = now.insert(name.clone(), value.clone()),
                None => _ = now.remove(name),
            }
        }
    }
    now
}

/// What displays are to have of their own from now on.
pub struct Arranged {
    pub monitors: Vec<Monitor>,
    pub values: SaidOf,
    /// Whether they go back to what they had unless somebody says that they can be seen.
    pub asks: bool,
}

/// Displays that wait for somebody to say that they can be seen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asked {
    /// Which question it is, for the answer.
    pub id: u64,
    /// How many seconds they still wait.
    pub seconds: u64,
    /// Why they could not go back when those were over. That is tried again and again.
    pub trouble: Option<String>,
}

/// Displays that go back to what they had at a time.
struct Question {
    trial: Arc<Trial>,
    until: Instant,
    /// Whether it is time to look for what somebody else has changed.
    looks: bool,
    /// What was last told of it.
    asked: Asked,
}

#[derive(Default)]
struct Queue {
    changes: Vec<Change>,
    arranged: Vec<Arranged>,
    displays_written: Option<Instant>,
    question: Option<Question>,
    /// What somebody has said can be seen.
    kept: Option<Arc<Trial>>,
    last: u64,
    done: bool,
}

/// What there is to do next.
enum Next {
    Write(Change),
    Arrange(Arranged),
    Keep(Arc<Trial>),
    /// Somebody may have changed the file while a question with this number waits.
    Look(u64, Arc<Trial>),
    /// The time is over.
    Back(Question),
}

struct Shared {
    queue: Mutex<Queue>,
    wake: Condvar,
    news: Sender<News>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Says how a question stands. Whoever says so has the lock, so that nothing comes after the end of it.
    fn tell(&self, asked: Option<Asked>) {
        self.news.try_send(News::Asks(asked)).ok();
    }

    /// Begins to wait for an answer.
    fn ask(&self, queue: &mut Queue, trial: Arc<Trial>, wait: Duration, trouble: Option<String>) {
        queue.last += 1;
        let asked = Asked { id: queue.last, seconds: seconds(wait), trouble };
        self.tell(Some(asked.clone()));
        queue.question = Some(Question { trial, until: Instant::now() + wait, looks: false, asked });
    }

    /// What is next, or nothing at the end.
    fn next(&self) -> Option<Next> {
        let mut queue = self.lock();
        loop {
            if let Some(trial) = queue.kept.take() {
                return Some(Next::Keep(trial));
            }
            let is_over = queue.done || !queue.arranged.is_empty();
            let is_over = |question: &mut Question| is_over || question.until <= Instant::now();
            if let Some(question) = queue.question.take_if(is_over) {
                return Some(Next::Back(question));
            }
            if let Some(question) = queue.question.as_mut().filter(|question| question.looks) {
                question.looks = false;
                return Some(Next::Look(question.asked.id, question.trial.clone()));
            }
            if !queue.changes.is_empty() {
                return Some(Next::Write(queue.changes.remove(0)));
            }
            if !queue.arranged.is_empty() {
                return Some(Next::Arrange(queue.arranged.remove(0)));
            }
            if queue.done {
                return None;
            }
            let Some(Question { until, looks, asked, .. }) = &mut queue.question else {
                queue = self.wake.wait(queue).unwrap_or_else(PoisonError::into_inner);
                continue;
            };
            let left = until.saturating_duration_since(Instant::now());
            let seconds = seconds(left);
            if seconds != asked.seconds && seconds > 0 {
                asked.seconds = seconds;
                *looks = true;
                self.tell(Some(asked.clone()));
                continue;
            }
            let to_the_next = left.saturating_sub(Duration::from_secs(seconds.saturating_sub(1)));
            queue = self.wake.wait_timeout(queue, to_the_next).unwrap_or_else(PoisonError::into_inner).0;
        }
    }
}

/// How many seconds that is, where one that has begun counts.
fn seconds(left: Duration) -> u64 {
    left.as_secs() + u64::from(left.subsec_nanos() > 0)
}

/// The thread, for whoever has something to write.
pub struct Writer {
    shared: Arc<Shared>,
    news: Sender<News>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl Writer {
    /// Starts it. `time` is how long displays wait for an answer, and `kept` is the file of
    /// [`kept_file`](dwerg_settings::kept_file).
    pub fn start(file: &Path, kept: Option<PathBuf>, news: Sender<News>, time: Duration) -> Self {
        let shared = Arc::new(Shared { queue: Mutex::default(), wake: Condvar::new(), news: news.clone() });
        let (file, of, to) = (PathBuf::from(file), shared.clone(), news.clone());
        let run = move || {
            if let Err(error) = take_back(&file, kept.as_deref()) {
                tracing::error!("the displays do not go back: {error}");
            }
            let tell = |news| _ = to.send_blocking(news);
            // Another editor can save between the rename and the directory sync. The watcher may already
            // have sent its only notification while the change still covered that edit.
            let read_back = || {
                let started = Instant::now();
                let (settings, mistakes) = dwerg_settings::read_settings(&file, kept.as_deref());
                let read_only = dwerg_settings::is_read_only(&file);
                tell(News::Read { started, settings: Box::new(settings), mistakes, read_only });
            };
            while let Some(next) = of.next() {
                match next {
                    Next::Write(change) => {
                        let result = write(&file, &change.key, |now| change.over(now));
                        let Change { key, number, .. } = change;
                        if let Err(error) = &result {
                            tracing::warn!("{key} is not written: {error}");
                        }
                        let read_only = matches!(result, Err(NotWritten::ReadOnly(_)));
                        let result = result.map(|_| read_back()).map_err(|error| error.to_string());
                        tell(News::Written { key, number, result, read_only });
                    }
                    Next::Arrange(arranged) => {
                        let result = arrange(&file, kept.as_deref(), &arranged, &of, time);
                        let mut queue = of.lock();
                        if queue.arranged.is_empty() {
                            queue.displays_written = Some(Instant::now());
                        }
                        drop(queue);
                        if result.is_ok() {
                            read_back();
                        }
                        let result =
                            result.inspect_err(|error| tracing::warn!("the displays are not written: {error}"));
                        tell(News::Arranged(result.err().map(|error| error.to_string())));
                    }
                    Next::Keep(trial) => trial.end(),
                    Next::Look(id, trial) => {
                        // Where somebody has changed it, theirs stays and there is nothing to wait for.
                        if is_changed(&trial)
                            && let Some(question) =
                                of.lock().question.as_mut().filter(|question| question.asked.id == id)
                        {
                            question.until = Instant::now();
                        }
                    }
                    Next::Back(question) => back(question, &of, read_back),
                }
            }
        };
        let thread = thread::Builder::new().name("writer".into()).spawn(run);
        let thread = thread.inspect_err(|error| tracing::error!("nothing can be written: {error}")).ok();
        Self { shared, news, thread: Mutex::new(thread) }
    }

    /// For other threads that have something to say.
    pub fn news(&self) -> Sender<News> {
        self.news.clone()
    }

    /// Writes a change, and leaves out one of the same key that has not been written yet.
    pub fn send(&self, key: &str, number: u64, was: Option<Value>, value: Option<Value>) {
        let mut queue = self.shared.lock();
        match queue.changes.iter_mut().find(|change| change.key == key) {
            Some(change) => (change.number, change.value) = (number, value),
            None => queue.changes.push(Change { key: key.to_owned(), number, was, value }),
        }
        self.shared.wake.notify_one();
    }

    /// Writes what displays have of their own.
    pub fn arrange(&self, arranged: Arranged) {
        let mut queue = self.shared.lock();
        queue.displays_written = None;
        queue.arranged.push(arranged);
        self.shared.wake.notify_one();
    }

    pub fn displays_written_before(&self, read: Instant) -> bool {
        self.shared.lock().displays_written.is_some_and(|written| written <= read)
    }

    /// Keeps the displays that wait for an answer, or takes them back now. An answer to a question that is over is none.
    pub fn answer(&self, id: u64, keeps: bool) {
        let mut queue = self.shared.lock();
        let Some(mut question) = queue.question.take_if(|question| question.asked.id == id) else { return };
        if keeps {
            queue.kept = Some(question.trial);
        } else {
            question.until = Instant::now();
            queue.question = Some(question);
        }
        self.shared.wake.notify_one();
    }

    /// Waits until all is written, and takes no more. Displays that wait for an answer go back.
    pub fn finish(&self) {
        self.shared.lock().done = true;
        self.shared.wake.notify_one();
        let thread = self.thread.lock().unwrap_or_else(PoisonError::into_inner).take();
        if thread.is_some_and(|thread| thread.join().is_err()) {
            tracing::error!("the last change may not be written");
        }
    }
}

/// Writes what displays have of their own, and begins to wait for an answer.
fn arrange(
    file: &Path,
    kept: Option<&Path>,
    Arranged { monitors, values, asks }: &Arranged,
    of: &Shared,
    time: Duration,
) -> Result<(), NotWritten> {
    if !asks {
        return write_displays(file, monitors, values).map(drop);
    }
    let trial = Arc::new(Trial::start(file, kept, monitors, values)?);
    of.ask(&mut of.lock(), trial, time, None);
    Ok(())
}

/// Whether somebody has changed what is tried. A file that is being written says less for a moment.
fn is_changed(trial: &Trial) -> bool {
    !trial.is_in() && {
        thread::sleep(Duration::from_millis(100));
        !trial.is_in()
    }
}

/// Takes displays back. Where that can not be done they wait on, and nothing else is done with them meanwhile.
fn back(question: Question, of: &Shared, read_back: impl FnOnce()) {
    let mut result = question.trial.undo();
    if of.lock().done {
        for _ in 0..3 {
            if result.is_ok() {
                break;
            }
            thread::sleep(Duration::from_millis(100));
            result = question.trial.undo();
        }
    }
    let Err(error) = result else {
        question.trial.end();
        // The watcher may never have seen the trial, so restoring the original file need not wake the page.
        read_back();
        return of.tell(None);
    };
    tracing::error!("the displays do not go back: {error}");
    let mut queue = of.lock();
    if queue.done {
        // The note of it stays for the next start.
        return;
    }
    let trouble = error.to_string();
    if !queue.arranged.is_empty() {
        queue.arranged.clear();
        of.news.try_send(News::Arranged(Some(trouble.clone()))).ok();
    }
    of.ask(&mut queue, question.trial, AGAIN, Some(trouble));
}

impl Drop for Writer {
    fn drop(&mut self) {
        self.finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_somebody_else_does_to_a_list_meanwhile_stays() {
        let list = |names: &[&str]| {
            let one = |name: &&str| Value::Table([("app".to_owned(), Value::from(*name))].into_iter().collect());
            (!names.is_empty()).then(|| Value::Array(names.iter().map(one).collect()))
        };
        for (was, mine, theirs, after) in [
            (&["a", "b"][..], &["b", "a"][..], &["a", "b"][..], &["b", "a"][..]),
            (&["a", "b"], &["b", "a"], &["a", "b", "c"], &["b", "a", "c"]),
            (&["a", "b"], &["a", "x"], &["b"], &["x"]),
            (&["a"], &[], &["a", "c"], &["c"]),
            (&[], &["x"], &["c"], &["c", "x"]),
            (&[], &["x"], &["x"], &["x"]),
        ] {
            let change = Change { key: String::new(), number: 0, was: list(was), value: list(mine) };
            assert_eq!(change.over(list(theirs)), list(after), "{was:?} {mine:?} {theirs:?}");
        }
        let names = |names: &[&str]| Some(Value::from(names.to_vec()));
        for (key, after) in [("dock.pinned", &["c", "a", "x"][..]), (NAMES, &["c", "b", "a"])] {
            let change = Change { key: key.into(), number: 0, was: names(&["a", "b"]), value: names(&["c", "b", "a"]) };
            assert_eq!(change.over(names(&["a", "x"])), names(after), "{key}");
        }
        let less = Change { key: String::new(), number: 0, was: names(&["a", "b"]), value: names(&["a", "y"]) };
        assert_eq!(less.over(names(&["x", "a", "b"])), names(&["x", "a", "y"]), "the order is theirs");
        let more =
            Change { key: String::new(), number: 0, was: names(&["a", "b"]), value: names(&["a", "m", "n", "b"]) };
        assert_eq!(
            more.over(names(&["x", "a", "b"])),
            names(&["x", "a", "m", "n", "b"]),
            "it is where the user put it"
        );
        let plain = Change { key: String::new(), number: 0, was: Some(1.into()), value: Some(2.into()) };
        assert_eq!(plain.over(Some(3.into())), Some(2.into()), "the last one counts");
    }

    #[test]
    fn a_table_that_two_change_has_the_changes_of_both() {
        let list = |text: &str| toml::from_str::<toml::Table>(text).unwrap().remove("r");
        for (was, mine, theirs, after) in [
            // The same value: the last one counts.
            (
                "r = [{ app = 'a', width = 700 }]",
                "r = [{ app = 'a', width = 900 }]",
                "r = [{ app = 'a', width = 800 }]",
                "r = [{ app = 'a', width = 900 }]",
            ),
            (
                "r = [{ app = 'a', width = 700 }]",
                "r = [{ app = 'a' }]",
                "r = [{ app = 'c' }, { app = 'a', width = 700, height = 5 }]",
                "r = [{ app = 'c' }, { app = 'a', height = 5 }]",
            ),
            (
                "r = [{ app = 'a', workspace = 1, display = 'x' }]",
                "r = [{ app = 'a', workspace = 1, display = 'x', width = 9 }]",
                "r = [{ app = 'b', workspace = 1, display = 'x' }, { app = 'a', workspace = 2, display = 'y' }]",
                "r = [{ app = 'b', workspace = 1, display = 'x' }, { app = 'a', workspace = 2, display = 'y', width = 9 }]",
            ),
            ("r = []", "r = [{ app = 'a' }]", "r = [{ app = 'b' }]", "r = [{ app = 'b' }, { app = 'a' }]"),
            // One that only looks like another is not taken for it.
            (
                "r = [{ app = 'b', float = true }, { app = 'a', float = true }]",
                "r = [{ app = 'b', float = true }, { app = 'a', float = true, width = 1 }]",
                "r = [{ app = 'a', float = true, height = 2 }]",
                "r = [{ app = 'a', float = true, height = 2, width = 1 }]",
            ),
            (
                "r = [{ app = 'a' }, { app = 'b' }]",
                "r = [{ app = 'a' }, { app = 'b', width = 1 }]",
                "r = [{ app = 'b' }, { app = 'a' }]",
                "r = [{ app = 'b', width = 1 }, { app = 'a' }]",
            ),
        ] {
            let change = Change { key: String::new(), number: 0, was: list(was), value: list(mine) };
            assert_eq!(change.over(list(theirs)), list(after), "{was} {mine} {theirs}");
        }
    }
}
