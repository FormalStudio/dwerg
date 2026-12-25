//! What draws frames and shows them. The trait is all the rest of the compositor knows of a display.

pub mod headless;
pub mod nested;

use dwerg_anim::Time;
use dwerg_layout::{OutputId, Rect};
use dwerg_render::{Counters, DeviceId, Image, Renderer};
use dwerg_scene::{Frame, NodeId};
use rustix::fs::Dev;
use smithay::{
    backend::{allocator::format::FormatSet, drm::DrmDeviceFd},
    wayland::presentation::Refresh,
};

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

/// A GPU that clients can draw with, as the backend found it. Knowing it does not open it.
#[derive(Clone, Debug)]
pub struct Gpu {
    /// What the compositor draws with on it. One that is not open is opened when [`Backend::renderer`] is asked for it.
    pub device: DeviceId,
    /// The number of its render node.
    pub node: Dev,
    /// Whether it is part of the processor, and not a card of its own.
    pub integrated: bool,
    /// What it can read, from its renderer or from a table that was made once and kept.
    pub formats: FormatSet,
}

/// What the lowest plane of an output shows without anything being drawn.
#[derive(Clone, Debug)]
pub struct Plane {
    /// The number of the card's node.
    pub node: Dev,
    /// What the plane takes.
    pub formats: FormatSet,
}

/// An output with something new to show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Wanted {
    /// Where.
    pub output: OutputId,
    /// What moves in its next frame.
    pub motion: Motion,
}

/// Whether a frame belongs to a motion that only the clock drives. Such a frame shows the same however early it is begun.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Motion {
    /// It does not, or the hand carries something in it too, which is where the hand was when the frame was begun.
    #[default]
    None,
    /// It does not, and nobody touched anything for a while: a video for example. Nobody can feel how old it is.
    Watched {
        /// When it would be seen as long after it came as the last one was. None when that one was not watched.
        due: Option<Time>,
    },
    /// It is the first one.
    Starts,
    /// It is a later one.
    Runs,
}

impl Motion {
    /// Whether a hand carries nothing in it, so that it may begin as soon as it can.
    pub fn runs_by_the_clock(self) -> bool {
        matches!(self, Self::Starts | Self::Runs)
    }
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

/// How a frame came to the screen. All but the first two are of an output with a fullscreen window, and say why it is not
/// that window's own buffer that is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    /// It was drawn, and there is no such window.
    Drawn,
    /// A buffer of a client is what the display shows, and nothing was drawn for it.
    Scanout,
    /// This node is in front, and found no plane.
    Over(NodeId),
    /// The window does not have the place and size of the output.
    Place,
    /// The window is more than one picture.
    Several,
    /// The display cannot scale its buffer.
    Size,
    /// The display does not take its buffer: it is ordinary memory, can be seen through, or has the wrong format.
    Buffer,
    /// No plane could be tried, because another display was given a mode.
    Busy,
}

impl Way {
    /// On a display that has none.
    pub fn without_planes(frame: &Frame) -> Self {
        if frame.fullscreen.is_some() { Self::Buffer } else { Self::Drawn }
    }
}

/// What came of a frame.
#[derive(Clone, Copy, Debug)]
pub struct Submitted {
    /// What happened to it.
    pub submission: Submission,
    /// What it cost.
    pub counters: Counters,
    /// How it came to the screen.
    pub way: Way,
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

    /// Whether large pictures in ordinary memory are read in a thread, so that a commit with one counts a little later.
    fn uploads_apart(&self) -> bool {
        false
    }

    /// When the next frames of these outputs are made and seen, planned together ([`latch::plan`](crate::latch::plan)).
    /// All that have something new to show are named, also one whose last frame was not seen yet: that one gets no answer
    /// now, but room is left for it. An earlier answer for a frame that has not begun is void. One without an answer waits
    /// until the backend calls [`State::replan`](crate::State::replan).
    fn plan(&mut self, wanted: &[Wanted], now: Time) -> Vec<Schedule>;

    /// Draws a frame and hands it to the display.
    fn submit(&mut self, frame: &Frame) -> Result<Submitted, BackendError>;

    /// The GPUs clients can draw with, or none when there is only software. When that changes the backend calls
    /// [`State::set_outputs`](crate::State::set_outputs).
    fn gpus(&self) -> Vec<Gpu> {
        Vec::new()
    }

    /// What an output shows without drawing, for a window that fills it. The same until the outputs change.
    fn plane(&self, _output: OutputId) -> Option<Plane> {
        None
    }

    /// The session is locked. A frame that was drawn before and still waits is dropped. One that is on its way into the kernel
    /// can be seen once more, so nobody is told that the session is locked before each display has presented a frame that
    /// was drawn after this.
    fn lock(&mut self) {}

    /// What an output shows, read back. For tests and screenshots.
    fn capture(&mut self, output: OutputId) -> Result<Image, BackendError>;

    /// The time between two frames of an output, or the shortest one, as `wp_presentation` tells it.
    fn refresh(&self, output: OutputId) -> Refresh;
}
