//! The thread "work", for what takes longer than a frame may wait: decoding a picture, laying out text.

use std::sync::mpsc::{Sender, channel};

use smithay::reexports::calloop;

use crate::State;

type Done = Box<dyn FnOnce(&mut State) + Send>;
type Job = Box<dyn FnOnce() -> Done + Send>;

/// Started with the first thing to do. It sleeps until there is another one.
#[derive(Debug, Default)]
pub(super) struct Worker(Option<Sender<Job>>);

impl State {
    /// Does something on the worker, and then something with what came of it here.
    pub(crate) fn work<T: Send + 'static>(
        &mut self,
        job: impl FnOnce() -> T + Send + 'static,
        done: impl FnOnce(&mut Self, T) + Send + 'static,
    ) {
        if self.desktop.worker.0.is_none() {
            self.desktop.worker.0 = self.start_worker();
        }
        let job: Job = Box::new(move || {
            let result = job();
            Box::new(move |state| done(state, result))
        });
        if let Some(worker) = &self.desktop.worker.0
            && worker.send(job).is_err()
        {
            tracing::error!("the worker has ended");
        }
    }

    fn start_worker(&self) -> Option<Sender<Job>> {
        let (jobs, todo) = channel::<Job>();
        let (answers, results) = calloop::channel::channel::<Done>();
        let source = self.handle.insert_source(results, |event, (), state| {
            if let calloop::channel::Event::Msg(done) = event {
                done(state);
            }
        });
        if let Err(error) = source {
            tracing::error!(%error, "nothing hears of the worker");
            return None;
        }
        let run = move || {
            while let Ok(job) = todo.recv() {
                // A decoder that panics takes its picture with it and not the thread.
                let Ok(done) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job)) else {
                    tracing::error!("something on the worker panicked");
                    continue;
                };
                if answers.send(done).is_err() {
                    return;
                }
            }
        };
        match std::thread::Builder::new().name("work".into()).spawn(run) {
            Ok(_) => Some(jobs),
            Err(error) => {
                tracing::error!(%error, "there is no worker");
                None
            }
        }
    }
}
