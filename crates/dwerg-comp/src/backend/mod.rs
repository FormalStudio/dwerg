//! What draws frames and shows them. The trait is all the rest of the compositor knows of a display.

pub mod headless;
pub mod nested;

use dwerg_anim::Time;
use dwerg_layout::{OutputId, Rect};
use dwerg_render::{Counters, DeviceId, Image, Renderer};
use dwerg_scene::Frame;
use smithay::{backend::drm::DrmDeviceFd, wayland::presentation::Refresh};

use crate::output::Identity;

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
    /// Given out by the backend. A monitor has the same one for as long as the session lasts, also when it was gone
    /// ([`recognise`](crate::output::recognise)).
    pub id: OutputId,
    /// What it is drawn with: the GPU it is connected to.
    pub device: DeviceId,
    /// The connector, `eDP-1`.
    pub name: String,
    /// Which monitor it is.
    pub identity: Identity,
    /// Width and height in device pixels.
    pub size: (i32, i32),
    /// Width and height in millimetres, or zero.
    pub millimetres: (i32, i32),
    /// The scale that suits it.
    pub scale: f64,
    /// Frames in a thousand seconds, at most.
    pub refresh: i32,
    /// Whether it is the laptop's own.
    pub builtin: bool,
    /// What of it cannot be seen, in device pixels.
    pub notch: Option<Rect>,
}

/// When the next frame of an output has to be made, and when it is seen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Schedule {
    /// Where.
    pub output: OutputId,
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
/// with [`State::set_outputs`](crate::State::set_outputs) and [`State::presented`](crate::State::presented).
pub trait Backend: std::any::Any {
    /// The displays there are.
    fn outputs(&self) -> Vec<OutputInfo>;

    /// What outputs are drawn with. The first one is what clients are offered.
    fn devices(&self) -> Vec<DeviceId>;

    /// What draws on a device, and holds the pictures there.
    fn renderer(&mut self, device: DeviceId) -> Option<&mut Renderer>;

    /// What clients' sync points are waited for on: the GPU of the first of [`devices`](Self::devices). Without one clients
    /// are offered no explicit sync.
    fn sync_device(&self) -> Option<DrmDeviceFd> {
        None
    }

    /// When the next frames of these outputs are made and seen, planned together ([`latch::plan`](crate::latch::plan)).
    /// All that have something new to show are named, also one whose last frame was not seen yet: that one gets no answer
    /// now, but room is left for it. An earlier answer for a frame that has not begun is void. One without an answer waits
    /// until the backend calls [`State::replan`](crate::State::replan).
    fn plan(&mut self, wanted: &[OutputId], now: Time) -> Vec<Schedule>;

    /// Draws a frame and hands it to the display.
    fn submit(&mut self, frame: &Frame) -> Result<(Submission, Counters), BackendError>;

    /// What an output shows, read back. For tests and screenshots.
    fn capture(&mut self, output: OutputId) -> Result<Image, BackendError>;

    /// The time between two frames of an output, or the shortest one, as `wp_presentation` tells it.
    fn refresh(&self, output: OutputId) -> Refresh;
}
