//! What tests of the whole desktop are written with: a compositor with a clock they move by hand, scripted Wayland
//! clients, golden images and budgets. Must never be a dependency of anything but tests.
//!
//! ```no_run
//! use std::time::Duration;
//!
//! use dwerg_test::{Client, Desk, Role, budget, golden};
//!
//! let desk = Desk::start(&["1920x1080@120", "2560x1600@120*2"]);
//! let mut shell = desk.connect_as(Client::Shell);
//! let panel = shell.surface(Role::Panel, "", Some(0), (0, 32));
//! let cost = desk.cost(|| {
//!     shell.fill(&panel, 0xff00_0000);
//!     desk.advance(Duration::from_millis(100));
//! });
//! golden!("core", "panel", desk.capture(1));
//! budget!("core", "passes", cost.passes());
//! ```
//!
//! The first argument of both macros is the work package: its pictures are in `tests/golden/<package>/<architecture>/`,
//! its limits in `budgets/<package>.toml`.
#![warn(missing_docs)]
#![allow(clippy::unwrap_used, clippy::expect_used, reason = "a test ends at the first thing that is wrong")]

pub mod budget;
mod client;
mod desk;
pub mod gnome;
pub mod golden;
pub mod probe;
mod program;

use std::path::Path;

pub use client::{RoleSurface, ScriptedClient, Window};
pub use desk::{Cost, Desk, DeskOptions, Image, Motion, patience};
pub use dwerg_comp::control::{Client, Report, Swipe, Touch};
pub use dwerg_protocol::client::dwerg_shell_v1::Role;
pub use program::program;

/// The root of the repository.
pub fn root() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
}

/// Compares an [`Image`] with the golden one of this package and name, and ends the test when a single byte is
/// different. `artifacts/golden/` gets the new picture, and one that marks what is different. `just bless` with the name of
/// the test takes the new one instead, once the whole test has passed.
#[macro_export]
macro_rules! golden {
    ($package:expr, $name:expr, $image:expr $(,)?) => {
        if let Err(what) = $crate::golden::check($package, $name, &$image) {
            panic!("{what}");
        }
    };
}

/// Holds a measured number against the limit of this package and name, and ends the test when it is over. What was
/// measured is written to `artifacts/budgets/`, from which `just budgets` makes a table.
#[macro_export]
macro_rules! budget {
    ($package:expr, $name:expr, $measured:expr $(,)?) => {
        if let Err(what) = $crate::budget::check($package, $name, f64::from($measured)) {
            panic!("{what}");
        }
    };
}
