//! Giving memory back that nobody has any more.

use std::{ffi::c_int, io, time::Duration};

use crate::{State, TimerId};

const WAIT: Duration = Duration::from_millis(300);
/// How often it waits again for what still moves. A display that draws nothing now never comes to the end of a motion.
const PATIENCE: u32 = 10;
/// Mesa requests 4,096,048 bytes for every 1280 by 800 readback. Let the next frame reuse those pages.
const LARGE: c_int = 8 << 20;

/// glibc raises its mmap threshold after a large free, up to 32 MiB. A worker can then keep a decoded wallpaper
/// in its arena long after the picture is gone. An explicit threshold already disables this adjustment.
pub(crate) fn give_large_pieces_back() -> io::Result<()> {
    if std::env::var_os("MALLOC_MMAP_THRESHOLD_").is_some() {
        return Ok(());
    }
    // SAFETY: both only set a number, under the C library's own lock.
    let set = unsafe {
        // Setting one of them ends the raising of both.
        libc::mallopt(libc::M_MMAP_THRESHOLD, LARGE) & libc::mallopt(libc::M_TRIM_THRESHOLD, 2 * LARGE)
    };
    if set == 0 { Err(io::ErrorKind::InvalidInput.into()) } else { Ok(()) }
}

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

#[cfg(test)]
mod tests {
    use super::*;

    /// What this process has that belongs to no file, in MiB.
    fn own() -> usize {
        let status = std::fs::read_to_string("/proc/self/status").unwrap();
        let line = status.lines().find_map(|line| line.strip_prefix("RssAnon:")).unwrap();
        line.trim().trim_end_matches(" kB").parse::<usize>().unwrap() / 1024
    }

    /// nextest runs each test in a process of its own, so nothing else takes memory meanwhile.
    #[test]
    fn a_large_piece_goes_back_from_a_thread_that_stays() {
        give_large_pieces_back().unwrap();
        let work = || {
            let before = own();
            // The first one raises the limit where nothing has set it, and the second is then below it.
            for megabytes in [24, 20] {
                drop(std::hint::black_box(vec![1_u8; megabytes << 20]));
            }
            (before, own())
        };
        let (before, after) = std::thread::spawn(work).join().unwrap();
        assert!(after <= before + 2, "{before} MiB before, and {after} after");
    }
}
