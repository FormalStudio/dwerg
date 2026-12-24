//! Tests of the whole desktop: the compositor in a process of its own with scripted clients or the real shell. Each package
//! has its own file here, and this list belongs to the core owner.
//!
//! | File | Package |
//! | --- | --- |
//! | `access`, `guests` | 1H |
//! | `bench` | 1E |
//! | `binary`, `frames`, `latch`, `shell` | the core owner |
//! | `memory` | 1G |
//! | `overview` | 1F |
//! | `panel` | 1D |
//! | `protocols` | 2D |
//! | `roles`, `windows` | 1C |

#![allow(clippy::unwrap_used, clippy::expect_used, reason = "a test ends at the first thing that is wrong")]

mod access;
mod bench;
mod binary;
mod frames;
mod guests;
mod latch;
mod memory;
mod overview;
mod panel;
mod protocols;
mod roles;
mod shell;
mod uploads;
mod windows;
