//! When the GPU was done with a frame. The kernel notes it with the fence, so it is right also when the main thread hears of
//! it late.

use std::{
    ffi::{c_char, c_int},
    os::fd::{AsRawFd, BorrowedFd},
    time::Duration,
};

use dwerg_render::Time;

/// `struct sync_fence_info` of `linux/sync_file.h`.
#[repr(C)]
struct Fence {
    timeline: [c_char; 32],
    driver: [c_char; 32],
    status: i32,
    flags: u32,
    nanoseconds: u64,
}

/// `struct sync_file_info`.
#[repr(C)]
struct File {
    name: [c_char; 32],
    status: i32,
    flags: u32,
    fences: u32,
    padding: u32,
    list: u64,
}

/// `SYNC_IOC_FILE_INFO`: reads and writes a [`File`], the fourth of the kind `>`.
const FILE_INFO: libc::c_ulong =
    3 << 30 | (size_of::<File>() as libc::c_ulong) << 16 | (b'>' as libc::c_ulong) << 8 | 4;

/// When the fence was reached, or `None` if it was not or is made of several.
pub fn reached(fence: BorrowedFd<'_>) -> Option<Time> {
    // SAFETY: zeroes are a value of both, which are numbers only.
    let (mut one, mut file): (Fence, File) = unsafe { (std::mem::zeroed(), std::mem::zeroed()) };
    file.fences = 1;
    file.list = &raw mut one as u64;
    // SAFETY: the kernel writes a `File`, and as many fences as it says there is room for, which is one.
    let answer: c_int = unsafe { libc::ioctl(fence.as_raw_fd(), FILE_INFO as _, &raw mut file) };
    (answer == 0 && file.status == 1 && one.nanoseconds > 0)
        .then(|| Time::from_start(Duration::from_nanos(one.nanoseconds)))
}
