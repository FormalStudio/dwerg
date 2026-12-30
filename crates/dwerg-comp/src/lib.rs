//! The compositor as a library: the one [`State`], the protocols, input, and the backends that need no display. Must
//! never know GPUI, D-Bus, or how the shell looks; it knows roles and pictures. DRM is `dwerg-tty`'s.
//!
//! [`State`] has one field for each module, and each module has its own state, handlers and tests in its own
//! directory. `state.rs`, `frame.rs`, `time.rs` and this file belong to the compositor core owner (`docs/ROADMAP.md`).
//!
//! | Module | What it does | Package |
//! | --- | --- | --- |
//! | [`access`] | Which client may see which global | 1H |
//! | [`a11y`] | Zoom, what a screen reader hears of the keys | 4D |
//! | [`surface`] | `wl_surface` trees as pictures and nodes | 1C |
//! | [`shell`] | The compositor's side of the role protocol | 1C |
//! | [`xdg`] | Windows and their popups | 1C |
//! | [`input`] | Key bindings, gestures, the corner, layouts | 2B |
//! | [`seat`] | Keyboard, pointer, focus, the caret | 1C |
//! | [`sync`] | Commits that wait for their buffer | 1H |
//! | [`fifo`] | Commits that wait for their turn | 1H |
//! | [`layers`] | Layer-shell, for every app | 1H |
//! | [`output`] | Displays as clients see them | 1C, then 2C |
//! | `drag` | What a hand carries, for the shell and between apps | 2Q |
//! | [`desktop`] | The layout as scene nodes, the overview, workspace motions | 1F |
//! | [`shell_process`] | Starting the shell and starting it again | 1F |
//! | [`latch`] | When each output's next frame is begun | the core owner, then 2A |
//! | [`backend`] | What draws and shows frames | the core owner; `headless` 1C, `nested` 1H |
//! | [`bus`] | What the thread that talks to D-Bus brings and hears | 2K |
//! | [`color`] | Night light, white and profiles of the displays | 3E |
//! | [`idle`] | What happens while nobody does anything, and what puts it off | 2K |
//! | [`lock`] | The lock, and the process that shows it | 2K |
//! | [`protocols`] | The clipboard, activation, the list of windows | 2D |
//! | [`x11`] | Xwayland and its window manager | 2O |
//! | `paste` | Text for an app without a text field | 2I |
//! | `frames` | Corners, shadows and hairlines of windows | 2N |
//! | [`strip`] | Windows that are laid out, and the strip that goes past an output | 2S |
//! | `restore` | The windows of the last session, back in their places | 4E |
//! | `ring` | Where the time of the last frames went | 2A |
//! | `ready` | Telling systemd that the desktop is there | 2E |
//! | `control` | The test control socket, with the `test-control` feature | 1E |

#[cfg(all(feature = "test-control", not(debug_assertions)))]
compile_error!("test-control lets any client inject input, so no release build may have it");

pub mod a11y;
mod accent;
pub mod access;
pub mod backend;
mod bar;
pub mod bus;
pub mod color;
#[cfg(feature = "test-control")]
pub mod control;
pub mod desktop;
mod drag;
pub mod fifo;
mod frame;
mod frames;
mod game_panel;
pub mod idle;
pub mod input;
pub mod latch;
pub mod layers;
pub mod lock;
mod memory;
pub mod output;
mod paste;
mod preview;
mod private;
pub mod process;
pub mod protocols;
mod ready;
mod restore;
mod ring;
pub mod scanout;
pub mod seat;
mod settings;
pub mod shell;
pub mod shell_process;
mod state;
pub mod strip;
pub mod surface;
pub mod sync;
mod time;
pub mod wm;
pub mod x11;
pub mod xdg;

pub use frame::{FrameRecord, Presented};
pub use restore::renumbered;
pub use ring::{Gap, Spread, Timings};
pub use state::{Compositor, Error, Options, State};
pub use time::{ClockKind, TimerId};
