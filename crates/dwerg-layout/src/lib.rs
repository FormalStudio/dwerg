//! Outputs, workspaces, windows, focus, stacking and tiling: where everything belongs. Must never know Wayland, a GPU,
//! a picture, a file or the time of day.
//!
//! [`Desktop::apply`] is the only way to change anything. It takes a [`Command`], never fails, ignores what names
//! something that is gone, and returns the [`Change`]s. The compositor and the tests are two callers of it.
//!
//! [`Desktop::placement`] says where things are in each [`View`] at rest. What is between two views, and every motion,
//! is the scene's: it goes from one placement to the next by one progress value.
//!
//! Guaranteed after every command, whatever it was:
//!
//! * Every window that was added and not removed is on exactly one workspace, and that workspace on one output. While no
//!   output is connected, windows wait on one that nobody sees and come back with the next.
//! * Each output shows one of its workspaces, and has them as [`Rules`] say.
//! * The focus is on a window that can be seen and used, or on none. A dialog is over its parent.
//! * A window has one leaf at most, in the [`Arrangement`] of its workspace. Windows that a [`Layout`] arranges do not
//!   overlap, and none is smaller than it can be. One without room floats.
//! * The [`Change`]s name everything that is different, once, and nothing that is not.
#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod arrangement;
pub mod dash;
mod desktop;
mod drop;
mod dwindle;
mod free;
mod geometry;
mod homes;
mod laid;
mod layout;
mod memory;
mod model;
mod open;
mod overview;
mod resolve;
mod rules;
mod scrolling;
mod stacking;
mod tiles;
mod together;
mod workspaces;

pub use arrangement::{Arrangement, Axis, Column, Node, Side};
pub use desktop::{Change, Command, Desktop, Spot};
pub use dwindle::Dwindle;
pub use free::Free;
pub use geometry::{Insets, Point, Rect, Size};
pub use layout::{Ask, Event, Field, Follow, Layout, Occupant, Place, Step, Tiling};
pub use memory::Memory;
pub use model::{
    Edges, Given, Level, NewWindow, Output, OutputId, Over, Standing, Tile, Window, WindowId, WindowState, Workspace,
    WorkspaceId,
};
pub use overview::{Picker, Placement, Strip, View};
pub use resolve::{Extent, Resolved, Scroll};
pub use rules::{Count, Displays, Pin, Rules};
pub use scrolling::Scrolling;
pub use together::Together;
