//! What draws frames and shows them. The trait is all the rest of the compositor knows of a display.

pub mod headless;
pub mod nested;

use dwerg_anim::Time;
use dwerg_layout::{OutputId, Rect};
use dwerg_render::{Counters, DeviceId, Image, Renderer};
use dwerg_scene::{Frame, NodeId};
use dwerg_settings::{Display, Use, Vary};
use rustix::fs::Dev;
use smithay::{
    backend::{allocator::format::FormatSet, drm::DrmDeviceFd},
    wayland::presentation::Refresh,
};

use crate::{
    Presented,
    latch::Kind,
    output::{Identity, NotTried},
};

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

impl OutputInfo {
    /// Whether everything on it has the same place and size as on the other one.
    pub(crate) fn is_like(&self, other: &Self) -> bool {
        (self.size, self.scale, self.refresh, self.notch) == (other.size, other.scale, other.refresh, other.notch)
    }
}

/// What a monitor lists that it can show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OfferedMode {
    /// Width and height in pixels.
    pub size: (i32, i32),
    /// Frames in a thousand seconds.
    pub refresh: i32,
    /// Whether the monitor prefers it.
    pub preferred: bool,
}

/// A monitor that is connected, whether or not it is used.
#[derive(Clone, Debug, PartialEq)]
pub struct Offer {
    /// The number of its display, also of one that was never lit.
    pub id: OutputId,
    /// The connector, `eDP-1`.
    pub name: String,
    /// Which monitor it is.
    pub identity: Identity,
    /// Whether it is the laptop's own.
    pub builtin: bool,
    /// Width and height in millimetres, or zero.
    pub millimetres: (i32, i32),
    /// Its modes, as it lists them.
    pub modes: Vec<OfferedMode>,
    /// The place of the one it has among them. None while it is not used, or not lit yet.
    pub mode: Option<usize>,
    /// Whether it can wait for a picture that is late, if that is known.
    pub can_vary: Option<bool>,
    /// When it is to do so.
    pub vary: Vary,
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
    /// How early its next frame may be begun.
    pub begins: Begins,
    /// What that one is. Whether it comes after a rest is for the backend to know.
    pub kind: Kind,
}

/// How early a frame may be begun, on a display with a variable rate. On one with a fixed rate it is always late.
///
/// The earlier it is, the more room there is for a kernel that leaves a thread waiting, and the older is what the frame shows
/// of the user's hands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Begins {
    /// As late as is safe. A hand waits for it, or may.
    #[default]
    Late,
    /// [Some time](crate::latch::ahead) before that, if there is as much. It is never seen later for it. No hand waits, and
    /// nobody can feel how old a video is.
    Ahead,
    /// As soon as there is a buffer for it. No hand waits, and what moves in it does so by the clock, so it shows the same.
    AtOnce,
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
    /// The output shows an older one for a while longer, and has to be drawn again when that is over.
    Held,
    /// It is seen then, and the backend says nothing more.
    Timed(Presented),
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
    /// was drawn after this. [`Submission::Unchanged`] and [`Submission::Held`] do not prove that. So the first frame of each
    /// output after this is shown even if it looks like the last one, or is answered with [`Submission::Held`].
    ///
    /// The same goes for the first picture of a display that comes. The compositor gives another one to [`light`](Self::light).
    fn lock(&mut self) {}

    /// Lights an output that [`State::output_comes`](crate::State::output_comes) named, with this as its first picture, in the
    /// commit that sets the mode. With none, or one that cannot be drawn, it is lit black: nobody waits for a second one.
    ///
    /// It is for the mode that was named last. The backend drops it when it names another one, when it takes the output back
    /// with [`State::output_stays_away`](crate::State::output_stays_away), and at [`lock`](Self::lock) if the kernel does not
    /// have it yet. It lights nothing then until it has another one, except black for a mode that it is just setting.
    fn light(&mut self, _output: OutputId, _first: Option<&Frame>) {}

    /// Whether an output is to be lit. The last wish counts, and what came of it is in
    /// [`take_powered`](Self::take_powered). One that is off has no pipe, and is given no frame. Through
    /// [`State::power`](crate::State::power).
    fn power(&mut self, _output: OutputId, _on: bool) {}

    /// Whether displays that come from now on are lit. One that is not is an output all the same, and has gone off. Through
    /// [`State::power_new`](crate::State::power_new).
    fn power_new(&mut self, _on: bool) {}

    /// What the settings say of displays. Those of `mode`, `rate`, `use` and `vrr` are the backend's to do, for displays that
    /// come and for those that are there. A mode that the display refuses is given up for its best one. Once before the first
    /// output is asked for, and whenever they change.
    fn set_displays(&mut self, _said: &[Display]) {}

    /// Each monitor that is connected, also one that is not used. When it says something else the backend calls
    /// [`State::displays_moved`](crate::State::displays_moved).
    fn offers(&self) -> Vec<Offer> {
        let mode = |info: &OutputInfo| OfferedMode { size: info.size, refresh: info.refresh, preferred: true };
        let offer = |info: OutputInfo| Offer {
            modes: vec![mode(&info)],
            mode: Some(0),
            id: info.id,
            name: info.name,
            identity: info.identity,
            builtin: info.builtin,
            millimetres: info.millimetres,
            can_vary: None,
            vary: Vary::Off,
        };
        self.outputs().into_iter().map(offer).collect()
    }

    /// Asks the driver whether all displays can have what is said of them, together, and lights nothing for it. The answer is
    /// here, or comes with [`State::displays_tested`](crate::State::displays_tested). That is the one to the last question.
    fn test_displays(&mut self, said: &[Display]) -> Option<Result<(), NotTried>> {
        let puts_out = said.iter().any(|said| said.r#use == Some(Use::Off));
        Some(if puts_out { Err("displays cannot be put out here".into()) } else { Ok(()) })
    }

    /// Whether each display has the mode and the use that the first of the records say, as many as this. None while that is still on its way, and the backend
    /// calls [`State::displays_moved`](crate::State::displays_moved) then when it may be decided.
    fn keeps_to(&self, _first: usize) -> Option<Result<(), NotTried>> {
        Some(Ok(()))
    }

    /// Whether something of this session can be seen on an output, if only an old picture: until its pipe is off, and again from
    /// the moment that its mode is set. Of one that is gone, or gets another mode, [`shows_gone`](Self::shows_gone) says so. It
    /// is false while another session has the displays: the last picture stays until that one shows its own, and nobody can say
    /// when.
    fn shows(&self, _output: OutputId) -> bool {
        true
    }

    /// Whether something of this session can be seen on a display that is not one of [`outputs`](Self::outputs): it is gone, or
    /// gets another mode, and its pipe is not off yet. When that ends the backend calls
    /// [`State::note_power`](crate::State::note_power).
    fn shows_gone(&self) -> bool {
        false
    }

    /// Whether a display is on its way, also one that [`State::output_comes`](crate::State::output_comes) did not name yet.
    fn brings_more(&self) -> bool {
        false
    }

    /// Whether another session has the displays. The first picture on one that comes back is a new one.
    fn is_away(&self) -> bool {
        false
    }

    /// The session ends, and its seat is given back after this.
    fn end(&mut self) {}

    /// The outputs that really went on or off since the last call. One that is new counts as on before. When there is news of
    /// this the backend calls [`State::note_power`](crate::State::note_power).
    fn take_powered(&mut self) -> Vec<(OutputId, bool)> {
        Vec::new()
    }

    /// What an output shows, read back. For tests and screenshots.
    fn capture(&mut self, output: OutputId) -> Result<Image, BackendError>;

    /// The time between two frames of an output, or the shortest one, as `wp_presentation` tells it.
    fn refresh(&self, output: OutputId) -> Refresh;
}
