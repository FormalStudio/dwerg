//! Outputs, workspaces, windows, focus, stacking and tiling: where everything belongs. Must never know Wayland, a GPU,
//! a picture, a file or the time of day.
//!
//! [`Desktop::apply`] is the only way to change anything. It takes a [`Command`], never fails, ignores what names
//! something that is gone, and returns the [`Change`]s. The compositor and the tests are two callers of it.
//!
//! [`Desktop::placement`] says where things are in each [`View`] at rest. What is between two views, and every motion,
//! is the scene's: it goes from one placement to the next by one progress value.
//!
//! Until WP 1A lands there is one workspace per output, windows open in the middle, and the overview places them as
//! on the desktop.
#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod desktop;
mod geometry;
mod model;

pub use desktop::{Change, Command, Desktop, Placement, View};
pub use geometry::{Insets, Point, Rect, Size};
pub use model::{Level, NewWindow, Output, OutputId, Tile, Window, WindowId, WindowState, Workspace, WorkspaceId};
