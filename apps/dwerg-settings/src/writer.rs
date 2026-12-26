//! The thread that writes the file, so that the one that draws never waits for a disk. It is also the one that takes
//! displays back to what they were when nobody says that they can be seen: a window on a dark display draws nothing, and may
//! not be asked to look at a clock.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use async_channel::Sender;
use dwerg_settings::{Display, Monitor, NotWritten, SaidOf, Settings, of_monitors, write, write_displays};
use toml::{Table, Value};

use crate::News;

/// How long displays that nobody says can be seen stay as they are.
pub const TIME: Duration = Duration::from_secs(15);

/// A change that is not in the file yet. Without a value the key goes from it.
struct Change {
    key: String,
    number: u64,
    value: Option<Value>,
}

/// What displays are to have of their own from now on.
pub struct Arranged {
    pub monitors: Vec<Monitor>,
    pub values: SaidOf,
    /// Whether they go back to what they had unless somebody says that they can be seen.
    pub asks: bool,
}

/// Displays that go back to what they had at a time.
struct Question {
    arranged: Arranged,
    /// What the file said before. Nothing while it is about to be written.
    back: SaidOf,
    until: Option<Instant>,
    /// Whether the settings have been read since, with what was written.
    is_read: bool,
    /// How many seconds were left when that was last told.
    told: u64,
}

impl Question {
    /// Whether the settings still have what was written.
    fn is_in(&self, settings: &Settings) -> bool {
        let said = of_monitors(&settings.display, &self.arranged.monitors);
        self.arranged.values.iter().all(|(at, values)| {
            let display = said[*at].map(|one| &settings.display[one]);
            let table = display.and_then(|display: &Display| Table::try_from(display).ok()).unwrap_or_default();
            values.iter().all(|(name, value)| table.get(*name) == value.as_ref())
        })
    }
}

#[derive(Default)]
struct Queue {
    changes: Vec<Change>,
    arranged: Vec<Arranged>,
    question: Option<Question>,
    done: bool,
}

/// What there is to do next.
enum Next {
    Write(Change),
    Arrange(Arranged),
    /// So many seconds are left.
    Tell(u64),
    /// They are over.
    Back(Question),
}

struct Shared {
    queue: Mutex<Queue>,
    wake: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What is next, or nothing at the end.
    fn next(&self) -> Option<Next> {
        let mut queue = self.lock();
        loop {
            let left =
                |question: &Question| question.until.map(|until| until.saturating_duration_since(Instant::now()));
            let left = queue.question.as_ref().and_then(left);
            let is_over = queue.done || !queue.arranged.is_empty() || left == Some(Duration::ZERO);
            if let Some(question) = queue.question.take_if(|_| is_over) {
                return Some(Next::Back(question));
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
            let Some(left) = left else {
                queue = self.wake.wait(queue).unwrap_or_else(PoisonError::into_inner);
                continue;
            };
            let seconds = left.as_millis().div_ceil(1000) as u64;
            if let Some(question) = queue.question.as_mut().filter(|question| question.told != seconds) {
                question.told = seconds;
                return Some(Next::Tell(seconds));
            }
            let to_the_next = left.saturating_sub(Duration::from_secs(seconds - 1));
            queue = self.wake.wait_timeout(queue, to_the_next).unwrap_or_else(PoisonError::into_inner).0;
        }
    }
}

/// The thread, for whoever has something to write.
pub struct Writer {
    shared: Arc<Shared>,
    news: Sender<News>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl Writer {
    /// Starts it. `time` is how long displays wait for an answer.
    pub fn start(file: &Path, news: Sender<News>, time: Duration) -> Self {
        let shared = Arc::new(Shared { queue: Mutex::default(), wake: Condvar::new() });
        let (file, of, to) = (PathBuf::from(file), shared.clone(), news.clone());
        let run = move || {
            let tell = |news| _ = to.send_blocking(news);
            while let Some(next) = of.next() {
                match next {
                    Next::Write(Change { key, number, value }) => {
                        let result = write(&file, &key, |_| value.clone()).map(drop);
                        if let Err(error) = &result {
                            tracing::warn!("{key} is not written: {error}");
                        }
                        let read_only = matches!(result, Err(NotWritten::ReadOnly(_)));
                        let error = result.err().map(|error| error.to_string());
                        tell(News::Written { key, number, error, read_only });
                    }
                    Next::Arrange(arranged) => tell(News::Arranged(arrange(&file, arranged, &of, time))),
                    Next::Tell(seconds) => tell(News::Asks(Some(seconds))),
                    Next::Back(Question { arranged, back, .. }) => {
                        let result = write_displays(&file, &arranged.monitors, &back);
                        tell(News::Asks(None));
                        if let Err(error) = result {
                            tracing::error!("the displays do not go back: {error}");
                            tell(News::Arranged(Some(error.to_string())));
                        }
                    }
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
    pub fn send(&self, key: &str, number: u64, value: Option<Value>) {
        let mut queue = self.shared.lock();
        match queue.changes.iter_mut().find(|change| change.key == key) {
            Some(change) => (change.number, change.value) = (number, value),
            None => queue.changes.push(Change { key: key.to_owned(), number, value }),
        }
        self.shared.wake.notify_one();
    }

    /// Writes what displays have of their own.
    pub fn arrange(&self, arranged: Arranged) {
        self.shared.lock().arranged.push(arranged);
        self.shared.wake.notify_one();
    }

    /// Keeps the displays that wait for an answer, or takes them back now.
    pub fn answer(&self, keeps: bool) {
        let mut queue = self.shared.lock();
        if keeps {
            queue.question = None;
            self.news.try_send(News::Asks(None)).ok();
        } else if let Some(question) = &mut queue.question {
            question.until = Some(Instant::now());
        }
        self.shared.wake.notify_one();
    }

    /// Hears what the file says now. Where somebody has changed what waits for an answer, theirs stays.
    pub fn read(&self, settings: &Settings) {
        let mut queue = self.shared.lock();
        let Some(question) = &mut queue.question else { return };
        let is_in = question.is_in(settings);
        if !is_in && question.is_read {
            queue.question = None;
            self.news.try_send(News::Asks(None)).ok();
            self.shared.wake.notify_one();
        } else {
            question.is_read |= is_in;
        }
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

/// Writes what displays have of their own, and begins to wait for an answer. Says why it is not written.
fn arrange(file: &Path, arranged: Arranged, of: &Shared, time: Duration) -> Option<String> {
    let (monitors, values, asks) = (arranged.monitors.clone(), arranged.values.clone(), arranged.asks);
    if asks {
        // It is there before the file is changed, so that whoever reads the file in between finds it.
        of.lock().question = Some(Question { arranged, back: Vec::new(), until: None, is_read: false, told: 0 });
    }
    let result = write_displays(file, &monitors, &values);
    let mut queue = of.lock();
    match result {
        Ok(back) => {
            if let Some(question) = queue.question.as_mut().filter(|_| asks) {
                (question.back, question.until) = (back, Some(Instant::now() + time));
            }
            None
        }
        Err(error) => {
            if asks {
                queue.question = None;
            }
            tracing::warn!("the displays are not written: {error}");
            Some(error.to_string())
        }
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        self.finish();
    }
}
