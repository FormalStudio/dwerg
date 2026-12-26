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
use dwerg_settings::{Monitor, NotWritten, SaidOf, Trial, take_back, write, write_displays};
use toml::Value;

use crate::News;

/// How long displays that nobody says can be seen stay as they are.
pub const TIME: Duration = Duration::from_secs(15);

/// How long it is until they are taken back once more when that has failed.
const AGAIN: Duration = Duration::from_secs(2);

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
                    Next::Arrange(arranged) => {
                        let result = arrange(&file, kept.as_deref(), &arranged, &of, time);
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
                    Next::Back(question) => back(question, &of),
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
fn back(question: Question, of: &Shared) {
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
