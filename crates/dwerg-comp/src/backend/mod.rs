//! What draws frames and shows them. The trait is all the rest of the compositor knows of a display.

pub mod headless;
pub mod nested;

use std::time::Duration;

use dwerg_anim::Time;
use dwerg_layout::{OutputId, Rect};
use dwerg_render::{Counters, Image, Renderer};
use dwerg_scene::Frame;

/// Why a backend cannot go on.
#[derive(Debug, thiserror::Error)]
pub enum BackendError {
    /// Drawing failed.
    #[error(transparent)]
    Render(#[from] dwerg_render::Error),
    /// The output is gone.
    #[error("there is no output {0:?}")]
    NoOutput(OutputId),
    /// This machine or build cannot do it.
    #[error("{0}")]
    Unavailable(String),
}

/// A display, as its backend found it. Its place and its scale are choices, not facts, so the settings may differ.
#[derive(Clone, Debug, PartialEq)]
pub struct OutputInfo {
    /// Given out by the backend, and not used twice in a session.
    pub id: OutputId,
    /// The connector, `eDP-1`.
    pub name: String,
    /// Maker and model, for people.
    pub description: String,
    /// Width and height in device pixels.
    pub size: (i32, i32),
    /// Width and height in millimetres, or zero.
    pub millimetres: (i32, i32),
    /// The scale that suits it.
    pub scale: f64,
    /// Frames in a thousand seconds.
    pub refresh: i32,
    /// Whether it is the laptop's own.
    pub builtin: bool,
    /// What of it cannot be seen, in device pixels.
    pub notch: Option<Rect>,
}

/// When the next frame of an output has to be made, and when it is seen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Schedule {
    /// The latest safe moment to begin with it. Everything that is committed before is in it.
    pub draw_at: Time,
    /// What the frame has to show: the scene at this time.
    pub shown_at: Time,
}

/// What happened to a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Submission {
    /// It looks like the last one, so it is not shown. The compositor goes on as if it had been.
    Unchanged,
    /// It is seen at the time it was drawn for, and the backend says nothing more.
    Timed,
    /// The backend calls [`State::presented`](crate::State::presented) when it is seen.
    Queued,
}

/// Draws and shows frames. Made before the [`State`](crate::State) and given a handle of the event loop, in which it
/// puts its own sources; those reach it through [`State::backend`](crate::State::backend) and tell the compositor
/// with [`State::add_output`](crate::State::add_output), [`State::remove_output`](crate::State::remove_output) and
/// [`State::presented`](crate::State::presented).
pub trait Backend: std::any::Any {
    /// The displays there are when the compositor starts.
    fn outputs(&self) -> Vec<OutputInfo>;

    /// What draws, and holds the clients' pictures.
    fn renderer(&mut self) -> &mut Renderer;

    /// When the next frame of an output is made and seen.
    fn schedule(&self, output: OutputId, now: Time) -> Schedule;

    /// Draws a frame and hands it to the display.
    fn submit(&mut self, frame: &Frame) -> Result<(Submission, Counters), BackendError>;

    /// What an output shows, read back. For tests and screenshots.
    fn capture(&mut self, output: OutputId) -> Result<Image, BackendError>;

    /// The time between two frames of an output.
    fn period(&self, output: OutputId) -> Duration;
}
