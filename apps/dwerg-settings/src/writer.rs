//! The thread that writes the file, so that the one that draws never waits for a disk.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    thread::{self, JoinHandle},
};

use async_channel::Sender;
use dwerg_settings::{NotWritten, write};
use toml::Value;

use crate::News;

/// A change that is not in the file yet. Without a value the key goes from it.
struct Change {
    key: String,
    number: u64,
    value: Option<Value>,
}

#[derive(Default)]
struct Queue {
    changes: Vec<Change>,
    done: bool,
}

struct Shared {
    queue: Mutex<Queue>,
    wake: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The next change, or nothing at the end.
    fn next(&self) -> Option<Change> {
        let mut queue = self.lock();
        while queue.changes.is_empty() && !queue.done {
            queue = self.wake.wait(queue).unwrap_or_else(PoisonError::into_inner);
        }
        (!queue.changes.is_empty()).then(|| queue.changes.remove(0))
    }
}

pub struct Writer {
    shared: Arc<Shared>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl Writer {
    pub fn start(file: &Path, news: Sender<News>) -> Self {
        let shared = Arc::new(Shared { queue: Mutex::default(), wake: Condvar::new() });
        let (file, of) = (PathBuf::from(file), shared.clone());
        let run = move || {
            while let Some(Change { key, number, value }) = of.next() {
                let result = write(&file, &key, |_| value.clone()).map(drop);
                if let Err(error) = &result {
                    tracing::warn!("{key} is not written: {error}");
                }
                let read_only = matches!(result, Err(NotWritten::ReadOnly(_)));
                let error = result.err().map(|error| error.to_string());
                news.send_blocking(News::Written { key, number, error, read_only }).ok();
            }
        };
        let thread = thread::Builder::new().name("writer".into()).spawn(run);
        let thread = thread.inspect_err(|error| tracing::error!("nothing can be written: {error}")).ok();
        Self { shared, thread: Mutex::new(thread) }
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

    /// Waits until all of them are written, and takes no more.
    pub fn finish(&self) {
        self.shared.lock().done = true;
        self.shared.wake.notify_one();
        let thread = self.thread.lock().unwrap_or_else(PoisonError::into_inner).take();
        if thread.is_some_and(|thread| thread.join().is_err()) {
            tracing::error!("the last change may not be written");
        }
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        self.finish();
    }
}
