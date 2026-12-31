//! Giving memory back that nobody has any more.

use std::time::Duration;

use crate::{State, TimerId};

const WAIT: Duration = Duration::from_millis(300);
/// How often it waits again for what still moves. A display that draws nothing now never comes to the end of a motion.
const PATIENCE: u32 = 10;

/// When memory is given back next.
#[derive(Debug, Default)]
pub(crate) struct Memory(Option<TimerId>);

impl State {
    /// For when something is drawn that may never have been. A driver compiles a shader at the first draw that needs it, the
    /// last frame of a motion included. What that took lies between pieces that stay, so the C library keeps it, about 4 MB,
    /// whatever its thresholds are.
    pub(crate) fn give_memory_back_soon(&mut self) {
        self.give_memory_back_after(PATIENCE);
    }

    fn give_memory_back_after(&mut self, waits: u32) {
        if let Some(waiting) = self.memory.0.take() {
            self.cancel(waiting);
        }
        self.memory.0 = Some(self.after(WAIT, move |state| {
            state.memory.0 = None;
            if waits > 0 && state.is_moving() {
                return state.give_memory_back_after(waits - 1);
            }
            // SAFETY: it takes nothing from anybody, and any thread may call it.
            unsafe { libc::malloc_trim(0) };
        }));
    }
}
