//! What the C library takes of the machine's memory for this process, and what it gives back.

use std::{ffi::c_int, io};

/// What is at least this large has pages of its own, in bytes. A picture from a notification or of an album is, and nothing
/// that a frame needs.
const LARGE: c_int = 1 << 20;

/// Has pages of 4 KB only, and gives those of a large piece back when that is freed. By itself the C library keeps what it
/// got back once a piece of that size was freed, up to 32 MB in each of its arenas, and there is one for nearly every thread.
pub fn keep_small() -> io::Result<()> {
    // SAFETY: both only set a number, and no other thread is there yet.
    let set = unsafe {
        // It is twice the other one as long as nobody sets either.
        libc::mallopt(libc::M_MMAP_THRESHOLD, LARGE) & libc::mallopt(libc::M_TRIM_THRESHOLD, 2 * LARGE)
    };
    if set == 0 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    dwerg_services::use_small_pages()
}
