//! The test control socket: one JSON command a line, one JSON reply a line. Only with the `test-control` feature.
//! `dwerg-test` is the other end.

use std::{
    io::{BufRead, BufReader, Write},
    os::{
        fd::OwnedFd,
        unix::net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    time::Duration,
};

use dwerg_layout::{OutputId, Point, View};
use dwerg_protocol::server::dwerg_surface_v1::Reason;
use dwerg_render::DeviceId;
use dwerg_settings::{Origin, Settings};
use rustix::fs::{Mode as FsMode, OFlags};
use serde::{Deserialize, Serialize};
use smithay::{
    backend::{
        allocator::{Format, Fourcc, format::FormatSet},
        input::{AxisSource, TabletToolCapabilities, TabletToolDescriptor, TabletToolType},
    },
    input::tablet::{TabletDescriptor, tool::AxisFrame},
    reexports::{
        calloop::{Interest, Mode, PostAction, generic::Generic},
        wayland_server::protocol::wl_surface::WlSurface,
    },
};

use crate::{
    Error, FrameRecord, State, Timings,
    a11y::keys::Wants,
    access::{Kind, Program},
    backend::{self, headless::Headless},
    desktop::Uploads,
    fifo::may_tear,
    frame::Log,
    input::{HandEvent, Scroll, ToolDid, ToolEvent},
    lock::Why,
    scanout::Scanout,
    surface::Found,
    xdg::Wish,
};

/// How the window manager for X11 breaks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum X11Fault {
    /// While the state of a window is held.
    Panic,
    /// In the next request of Xwayland.
    NextRequest,
    /// It waits for ever.
    Hang,
}

/// What a test can ask for.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Command {
    /// Move a virtual clock on, but only to the next moment something is due at, and answer with what is left.
    Advance {
        /// By how much.
        nanoseconds: u64,
    },
    /// Write what an output shows to a file: red, green, blue and alpha, the upper row first.
    Capture {
        /// Its number.
        output: u32,
        /// The file.
        path: PathBuf,
    },
    /// Show a picture behind the windows, or none.
    Wallpaper {
        /// The file.
        path: Option<PathBuf>,
    },
    /// Listen on another socket, whose clients are of a kind that is otherwise recognised by how it was started.
    Listen {
        /// The socket's path.
        path: PathBuf,
        /// Who connects there.
        client: Client,
    },
    /// Move the pointer to a place on the desktop.
    Pointer {
        /// Logical pixels.
        x: f64,
        /// Logical pixels.
        y: f64,
    },
    /// Move the pointer by this much, as a mouse does that went twice as far.
    PointerBy {
        /// Logical pixels.
        x: f64,
        /// Logical pixels.
        y: f64,
    },
    /// The same command so many times, each of them sent by itself.
    Repeat {
        /// How many.
        times: u32,
        /// One that answers nothing.
        command: Box<Command>,
    },
    /// Several in one go, before anything looks at what they have changed.
    Together(Vec<Command>),
    /// Have a key come up that nobody lets go of, as when its keyboard is pulled out.
    KeyLost {
        /// Its number from `linux/input-event-codes.h`.
        code: u32,
    },
    /// The same with a button.
    ButtonLost {
        /// Its number from `linux/input-event-codes.h`.
        code: u32,
    },
    /// Draw the pointer from now on, which is otherwise left out so that pictures are easy to compare.
    ShowPointer,
    /// Lock the session without starting a process for it, or unlock it as only that can otherwise.
    Lock(bool),
    /// Lock the session as a key does.
    AskLock,
    /// Hold off what comes of nobody being there, as an inhibitor of logind's does.
    HoldIdle(bool),
    /// Hear that the machine is about to sleep, or that it is awake.
    Sleeps(bool),
    /// Hear that logind lets nobody end the session.
    EndRefused,
    /// What a SIGTERM does.
    Terminate,
    /// Close or open the lid.
    Lid(bool),
    /// The session begins with the lid closed or open.
    LidBegan(bool),
    /// Have this program show the lock from now on.
    LockProgram(Vec<String>),
    /// Have the GPU not finish the pictures that programs ask for, or finish them.
    HoldCopies(bool),
    /// Have the GPU read the corners of windows whose pictures are in memory as well.
    CornersByGpu {
        /// Whether it answers.
        answers: bool,
    },
    /// Use little power, or as much as there is again.
    SavePower(bool),
    /// Switch a display on or off.
    Power {
        /// Its number.
        output: u32,
        /// Whether it is to be lit.
        on: bool,
    },
    /// Light displays that come from now on, or leave them dark.
    PowerNew(bool),
    /// Press or let go of a button of the pointer.
    Button {
        /// From `linux/input-event-codes.h`.
        code: u32,
        /// Whether it goes down.
        pressed: bool,
    },
    /// Turn the wheel. Both ways at once are two events, as from libinput.
    Wheel {
        /// To the right, in 120ths of a click.
        x: i32,
        /// Down, in 120ths of a click.
        y: i32,
    },
    /// Scroll with two fingers on the touchpad, or lift them with 0 and 0.
    Fingers {
        /// Logical pixels to the right.
        x: f64,
        /// Logical pixels down.
        y: f64,
    },
    /// Listen to the keyboards, mice and touchpads of this machine, which has to be one for tests.
    Devices,
    /// Have the devices closed, as when another session gets the seat.
    CloseDevices,
    /// Do something with a finger on a screen.
    Touch(Touch),
    /// Do something with a pen on a drawing tablet.
    Pen(Pen),
    /// Do something with three or more fingers on the touchpad.
    Swipe(Swipe),
    /// Pinch with fingers on the touchpad.
    Pinch(Pinch),
    /// Rest fingers on the touchpad.
    Rest {
        /// How many.
        fingers: u32,
        /// They were there, and are lifted.
        lifted: bool,
    },
    /// Press or let go of a key.
    Key {
        /// From `linux/input-event-codes.h`.
        code: u32,
        /// Whether it goes down.
        pressed: bool,
    },
    /// Write into the text field in use, as an input method does.
    Compose {
        /// What it is done with.
        done: Option<String>,
        /// What it is not done with. It takes the place of what that was before.
        open: Option<String>,
    },
    /// A screen reader wants this of the keys, in place of what it wanted before.
    WatchKeys {
        /// To hear of each of them.
        all: bool,
        /// To have each of them.
        grabs: bool,
        /// The keysyms of its own.
        modifiers: Vec<u32>,
        /// Keysyms with the modifiers of XKB.
        strokes: Vec<(u32, u32)>,
    },
    /// Open or close the shell's surface of this name, as its key does.
    Toggle {
        /// The name.
        name: String,
    },
    /// Open or close the overview.
    Overview {
        /// 0 closed, 1 windows, 2 apps.
        view: u32,
    },
    /// Hold what the shell's parts follow between two places of rest, until the desktop changes again. Nothing else moves.
    Hold {
        /// Between closed at 0, windows at 1 and apps at 2.
        overview: Option<f64>,
        /// An output, and between which of its workspaces.
        workspace: Option<(u32, f64)>,
    },
    /// Say what the next window of an app asks for, as a window of X11 does by itself.
    Wish {
        /// Its app id.
        app: String,
        /// Where on the desktop its upper left corner goes.
        place: Option<(f64, f64)>,
        /// Which windows it is over.
        level: Level,
        /// Whether the dash, the switcher and the overview have it.
        listed: bool,
        /// Whether it may take the focus.
        focus: bool,
    },
    /// Have every buffer of a size not ready from now on, as if its client's GPU still drew into it, or ready again.
    Ready {
        /// Width and height in pixels.
        size: (i32, i32),
        /// Whether they are.
        ready: bool,
    },
    /// Put other settings in place of the ones in use.
    Settings {
        /// As in the user's file. What it leaves out is at its default.
        toml: String,
    },
    /// Try a set of displays in place of what the settings say of them. The report says what came of it.
    TryDisplays {
        /// The displays, as in the user's file.
        toml: String,
        /// Only ask whether that can be.
        test: bool,
    },
    /// Connect another display.
    Connect {
        /// Like those the compositor starts with, `1920x1080@120*2`.
        output: String,
    },
    /// Take a display away.
    Disconnect {
        /// Its number.
        output: u32,
    },
    /// Drop the link of a display, for no reason that anybody knows.
    Lose {
        /// Its number.
        output: u32,
    },
    /// Connect another display that is lit only with [`Lit`](Self::Lit).
    Come {
        /// Like those the compositor starts with, `1920x1080@120*2`.
        output: String,
    },
    /// The same with one that was lost.
    ComeBack {
        /// Its number.
        output: u32,
    },
    /// Have a display that comes refuse its mode, and name another one.
    Refuse {
        /// Its number.
        output: u32,
        /// Width and height of the other one in device pixels.
        size: (i32, i32),
    },
    /// Have a display that was to come not do so.
    StayAway {
        /// Its number.
        output: u32,
    },
    /// Light a display that comes. It fails while the compositor has not said with what.
    Lit {
        /// Its number.
        output: u32,
    },
    /// Have everything that waits for a display that comes or goes do so this many times shorter.
    Hasten {
        /// How many times.
        times: u32,
    },
    /// Give a display that was lost its link back.
    Return {
        /// Its number.
        output: u32,
    },
    /// Take a display away and connect another one at the same moment.
    Swap {
        /// The number of the one that goes.
        output: u32,
        /// The one that comes, as in `Connect`.
        by: String,
    },
    /// Speak of GPUs that are not there, the one that all displays hang on first.
    Gpus {
        /// What each is.
        gpus: Vec<Gpu>,
        /// The layouts of `ARGB8888` that the display shows without drawing.
        plane: Option<Vec<u64>>,
    },
    /// Break the window manager for X11 in the middle of its work.
    BreakX11(X11Fault),
    /// Read large pictures in a thread, as with a real display.
    Apart,
    /// That thread ends in the middle of the next one, as by a fault of a driver.
    BreakUploads,
    /// Have it wait for this GPU for ever when it comes to it, or no longer.
    HangUploads(Option<u32>),
    /// Have a GPU read no buffer of a client from now on, by its number.
    Unread(u32),
    /// Have a GPU have no more memory than so many bytes for what is blurred, by its number.
    LimitBlurs(u32, u64),
    /// Have a GPU read buffers wrongly whose pitch is no multiple of so many bytes, by its number.
    Misread(u32, u32),
    /// Have a GPU draw nothing into a buffer for another one, by its number.
    Undrawn(u32),
    /// Have a GPU take the clients' buffers as textures only, from which no pixels can be read, by its number.
    Sampled(u32),
    /// Have the Vulkan of a GPU not list the layout of a client's buffers, by its number.
    Unlisted(u32),
    /// Have a GPU wait for copies by Vulkan by a fence of the driver's, by its number, so that the thread does not.
    Fenced(u32),
    /// Have the Vulkan of a GPU be lost with each copy, by its number.
    Lost(u32),
    /// Have a GPU have no memory for another buffer, by its number.
    Full(u32),
    /// Have it count as torn what the displays show.
    Tears(bool),
    /// Close a GPU by its number, as when it is taken out of the machine. Its displays are to be lost before.
    CloseGpu(u32),
    /// Have another session take the displays, or give them back.
    Away(bool),
    /// Have the next frame drawn from the clients' pictures alone, as if nothing had been drawn before it.
    DrawAfresh,
    /// Say how many outputs there are. For somebody who waits for one: a [`Report`](Self::Report) keeps the thread that draws
    /// from its work for milliseconds.
    Outputs,
    /// Say what there is and what it has cost.
    Report,
    /// Forget the frames so far, so that the next report has only what follows.
    Reset,
    /// End the compositor.
    Quit,
}

/// Which windows a window is over.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Level {
    /// The ones behind it.
    Normal,
    /// All normal ones.
    Above,
    /// Fullscreen ones as well.
    OverFullscreen,
}

impl From<Level> for dwerg_layout::Level {
    fn from(level: Level) -> Self {
        match level {
            Level::Normal => Self::Normal,
            Level::Above => Self::Above,
            Level::OverFullscreen => Self::OverFullscreen,
        }
    }
}

/// A GPU for [`Command::Gpus`].
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Gpu {
    /// The number of its node.
    pub node: u64,
    /// Whether it is part of the processor.
    pub integrated: bool,
    /// The kinds of pixels it reads, by their fourcc.
    pub codes: Vec<u32>,
    /// The modifiers it reads each of them in.
    pub modifiers: Vec<u64>,
    /// Those of them that it draws into.
    pub drawn: Vec<u64>,
}

/// What a finger on a screen does. Fingers have a number each, and places are on the desktop, in logical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[allow(missing_docs, reason = "the fields are what the line above says")]
pub enum Touch {
    /// It is put down.
    Down { finger: u32, x: f64, y: f64 },
    /// It moves to another place.
    Move { finger: u32, x: f64, y: f64 },
    /// It is lifted.
    Up { finger: u32 },
    /// What all fingers did so far was not meant for a surface.
    Cancel,
}

/// What a pen on a drawing tablet does. Places are on the desktop, in logical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[allow(missing_docs, reason = "the fields are what the line above says")]
pub enum Pen {
    /// It comes near the tablet.
    Near { x: f64, y: f64 },
    /// It moves to another place, pressed this hard, up to 1.
    Move { x: f64, y: f64, pressure: f64 },
    /// Its tip goes down or up.
    Tip { down: bool },
    /// One of its buttons does, by the number from `linux/input-event-codes.h`.
    Button { code: u32, pressed: bool },
    /// It is taken away.
    Gone,
}

/// What three or more fingers do together on the touchpad.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[allow(missing_docs, reason = "the fields are what the line above says")]
pub enum Swipe {
    /// They begin to move, this many.
    Begin { fingers: u32 },
    /// They move on by this much, in logical pixels.
    Move { x: f64, y: f64 },
    /// They are lifted. A cancelled swipe is one that turned into something else.
    End { cancelled: bool },
}

/// What two or more fingers do on the touchpad around their middle.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[allow(missing_docs, reason = "the fields are what the line above says")]
pub enum Pinch {
    /// They begin, this many.
    Begin { fingers: u32 },
    /// They are at this distance from each other, from 1 at the start.
    Move { scale: f64 },
    /// They are lifted.
    End { cancelled: bool },
}

/// Who connects to a socket of [`Command::Listen`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Client {
    /// The shell.
    Shell,
    /// The lock.
    Lock,
    /// A sandboxed app.
    Sandboxed,
    /// The portal.
    Portal,
    /// An app in the unit [`APP_UNIT`].
    App,
    /// The program at [`PROGRAM`], which is allowed what the settings say.
    Program,
}

/// The unit of a [`Client::App`].
pub const APP_UNIT: &str = "app-dwerg-org.example.Notes@1.service";

/// Where a test's program is said to be.
pub const PROGRAM: &str = "/usr/bin/dwerg-test-program";

/// The answer to a command.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Reply {
    /// Done.
    Done,
    /// The answer to [`Command::Advance`].
    Advanced {
        /// By how much the clock has yet to move, in nanoseconds.
        left: u64,
    },
    /// The size of the picture that was written.
    Captured {
        /// Pixels in a row.
        width: u32,
        /// Rows.
        height: u32,
    },
    /// The answer to [`Command::Outputs`].
    Outputs(usize),
    /// The answer to [`Command::Report`].
    Report(Box<Report>),
    /// It could not be done, and why.
    Failed(String),
}

/// What there is and what it has cost.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Report {
    /// The clock, in nanoseconds.
    pub now: u64,
    /// The shell's process.
    pub shell: Option<u32>,
    /// The lock's process.
    pub lock: Option<u32>,
    /// Whether the session is locked, and whether every output has shown that.
    pub locked: (bool, bool),
    /// Whether the last picture has been shown and the session is waiting to stop.
    pub holding_session: bool,
    /// Whether the machine is about to sleep, or sleeps.
    pub asleep: bool,
    /// When the machine was asked to sleep last, in milliseconds.
    pub fell_asleep: u128,
    /// Whether logind has the machine sleep when the lid is closed, and not the compositor.
    pub lid_is_loginds: bool,
    /// Where the pointer is on the desktop.
    pub pointer: (f64, f64),
    /// The outputs.
    pub outputs: Vec<Output>,
    /// The monitors that are connected.
    pub offers: Vec<Offer>,
    /// What became of each set of displays that was tried.
    pub decided: Vec<Result<(), String>>,
    /// The answers there were for displays that come: the number of the display, and whether it was a picture.
    pub first_pictures: Vec<(u32, bool)>,
    /// The shell's surfaces.
    pub surfaces: Vec<Surface>,
    /// The windows the layout knows, the one in use last at the end: number, app id, title.
    pub windows: Vec<(u32, String, String)>,
    /// The sizes the layout lets each of them have: number, then the least width and height and the most, 0 for no limit.
    pub limits: Vec<(u32, [f64; 4])>,
    /// Where each of them is at rest, without its shadow: number, then left, top, width and height on the desktop.
    pub places: Vec<(u32, [f64; 4])>,
    /// On which workspace of which output each of them is: the numbers of the window, the workspace and the output.
    pub on: Vec<(u32, u32, u32)>,
    /// How long each answer to a size took while a border was pulled, in nanoseconds: number of the window, then that.
    pub answers: Vec<(u32, u64)>,
    /// Commits that wait for their buffer.
    pub waiting: usize,
    /// The windows that are taken for games.
    pub games: Vec<u32>,
    /// The windows that are fullscreen, whether or not they asked.
    pub fullscreen: Vec<u32>,
    /// The windows that asked for frames that may tear.
    pub tearing: Vec<u32>,
    /// The caret of the text field in use, on the desktop: left, top, width and height.
    pub caret: Option<[f64; 4]>,
    /// The layout of each workspace, by its name in the settings.
    pub layouts: Vec<(u32, String)>,
    /// What belongs into `DISPLAY`.
    pub x11: Option<String>,
    /// How many nodes and how many progresses the scene has.
    pub scene: (usize, usize),
    /// The frames since the last reset.
    pub frames: Vec<Frame>,
    /// Where the time of the last ones went, by the number of the output, as the report of the session has it.
    pub timings: Vec<(u32, Timings)>,
    /// Each commit of a surface of the shell since the last reset, also of one that is gone: role, name and output.
    pub commits: Vec<(u32, String, u32)>,
    /// Commits of the game popup's graph since the last reset.
    pub game_graph_commits: u32,
    /// Game panel timer callbacks since the last reset, including ones after close.
    pub game_wakeups: u32,
    /// Index in commits and time in nanoseconds when a shell surface gets its first buffer.
    pub first_buffers: Vec<(usize, u64)>,
    /// Each picture of a surface of the shell since the last reset, at its commit and when it opens with it: the surface's
    /// name, the pixels, and whether it is open.
    pub drawn: Vec<(String, (u32, u32), bool)>,
    /// How many updates the shell was sent since the last reset.
    pub updates: u32,
    /// How many rectangles were gone through since the last reset in the regions that apps want blurred.
    pub rectangles: usize,
    /// How often the corners of a window were read since the start.
    pub corners: u64,
    /// How many bytes of the compositor's own pictures went to GPUs since the last reset: the most in one turn of the event
    /// loop, and all.
    pub sent: [usize; 2],
    /// What the compositor's own pictures cost since the start.
    pub uploads: Uploads,
    /// How many pictures of wallpapers are kept for the displays.
    pub wallpapers: usize,
    /// How many pictures each GPU has that is open, by its number.
    pub pictures: Vec<(u32, usize)>,
    /// How many bytes of its memory each of them has given for pictures and for what can be made again.
    pub memory: Vec<(u32, [u64; 2])>,
    /// How pictures went from one GPU to another.
    pub copies: Vec<Found>,
    /// What keys, gestures and the corner had the desktop do since the last reset.
    pub actions: Vec<String>,
    /// The keysyms a screen reader heard of since the last reset, and whether each went up.
    pub heard_keys: Vec<(u32, bool)>,
    /// What the bus was told last of the apps: the unit of each, whether it needs every core, and whether it is a game.
    pub needs: Vec<(String, bool, bool)>,
}

/// One output.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct Output {
    /// Its number.
    pub number: u32,
    /// Its scale.
    pub scale: f64,
    /// From one frame to the next at its highest rate, in nanoseconds.
    pub period: u64,
    /// How many buffers of clients its last frame was drawn from.
    pub pictures: usize,
    /// Whether its pipe is on.
    pub on: bool,
}

/// What a monitor offers.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Offer {
    /// The number of its output.
    pub number: u32,
    /// Width, height and frames in a thousand seconds of each mode.
    pub modes: Vec<(i32, i32, i32)>,
    /// The place of the one it has.
    pub mode: Option<usize>,
    /// Whether its rate can vary, if that is known.
    pub can_vary: Option<bool>,
    /// Whether it is an output.
    pub shown: bool,
}

/// One of the shell's surfaces.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Surface {
    /// Its role, by its number in the protocol.
    pub role: u32,
    /// Its name.
    pub name: String,
    /// The output it is on.
    pub output: u32,
    /// The pixels of its picture, once it has one.
    pub picture: Option<(u32, u32)>,
    /// Where it is on its output at rest, once it has a picture: left, top, width and height in logical pixels.
    pub rect: Option<[f64; 4]>,
    /// Whether it is open.
    pub open: bool,
    /// Commits since it was made.
    pub commits: u64,
    /// Size requests since it was made, including those for the size it has.
    pub size_requests: u64,
}

/// One frame.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Frame {
    /// Its output.
    pub output: u32,
    /// When it was begun, in nanoseconds.
    pub drawn_at: u64,
    /// The time it shows, in nanoseconds.
    pub shown_at: u64,
    /// When it was seen, in nanoseconds. Later than that when it was late.
    pub seen_at: u64,
    /// Whether it was different from the one before.
    pub changed: bool,
    /// Times a framebuffer was drawn into.
    pub passes: u64,
    /// Quads drawn.
    pub draws: u64,
    /// Pixels in the damage.
    pub damaged: u64,
    /// Whether it is a window's own buffer that is shown, and what kept it from that.
    pub scanout: Scanout,
    /// Times a framebuffer was drawn into for programs that capture.
    pub captured: u64,
    /// The shell's surfaces in it whose picture is older than an update they were sent.
    pub stale: u32,
    /// The surfaces in it that committed since the frame before: role and name of one of the shell's, no role and the app
    /// id of a window, neither of anything else.
    pub commits: Vec<(Option<u32>, String)>,
    /// Where each window is drawn in it, by its number, in logical pixels of the output.
    pub places: Vec<(u32, [f64; 4])>,
}

impl From<&FrameRecord> for Frame {
    fn from(record: &FrameRecord) -> Self {
        Self {
            output: record.output.raw(),
            drawn_at: record.drawn_at.since_start().as_nanos() as u64,
            shown_at: record.shown_at.since_start().as_nanos() as u64,
            seen_at: record.seen_at.since_start().as_nanos() as u64,
            changed: record.changed,
            passes: record.counters.passes,
            draws: record.counters.draws,
            damaged: record.counters.damaged,
            scanout: record.scanout,
            captured: record.captured.passes,
            stale: record.stale,
            commits: record.commits.clone(),
            places: record.places.iter().map(|(id, r)| (id.raw(), [r.x, r.y, r.width, r.height])).collect(),
        }
    }
}

/// The settings in the text of a user's file.
fn settings_of(toml: String) -> Result<Settings, Box<dyn std::error::Error>> {
    let (settings, mistakes) = Settings::from_layers([(Origin::User, toml)], &Settings::default());
    mistakes.into_iter().next().map_or(Ok(settings), |mistake| Err(mistake.into()))
}

impl State {
    fn layouts_of_workspaces(&self) -> Vec<(u32, String)> {
        let layout = self.desktop.layout();
        let all = layout.outputs().flat_map(|output| layout.workspaces(output.id));
        all.filter_map(|of| Some((of.id.raw(), layout.layout(of.id)?.name().to_owned()))).collect()
    }

    pub(crate) fn open_control(&mut self, path: &Path) -> Result<(), Error> {
        self.frames.log = Some(Log::default());
        self.listen(path, |state, stream| {
            let mut reader = BufReader::new(stream.try_clone()?);
            let source = Generic::new(stream, Interest::READ, Mode::Level);
            let inserted = state.handle.insert_source(source, move |_, stream, state| {
                let mut line = String::new();
                if reader.read_line(&mut line)? == 0 {
                    return Ok(PostAction::Remove);
                }
                let reply = match serde_json::from_str(&line) {
                    Ok(command) => state.command(command).unwrap_or_else(|e| Reply::Failed(e.to_string())),
                    Err(error) => Reply::Failed(error.to_string()),
                };
                let mut out: &UnixStream = stream;
                writeln!(out, "{}", serde_json::to_string(&reply)?)?;
                Ok(PostAction::Continue)
            });
            inserted.map(drop).map_err(|e| std::io::Error::other(e.to_string()))
        })
    }

    fn listen(
        &mut self,
        path: &Path,
        accept: impl Fn(&mut Self, UnixStream) -> std::io::Result<()> + 'static,
    ) -> Result<(), Error> {
        let listener = UnixListener::bind(path)?;
        let source = Generic::new(listener, Interest::READ, Mode::Level);
        self.handle
            .insert_source(source, move |_, listener, state| {
                let (stream, _) = listener.accept()?;
                accept(state, stream)?;
                Ok(PostAction::Continue)
            })
            .map_err(|e| Error::Loop(e.to_string()))?;
        Ok(())
    }

    fn command(&mut self, command: Command) -> Result<Reply, Box<dyn std::error::Error>> {
        match command {
            Command::Advance { nanoseconds } => {
                let left = self.advance(Duration::from_nanos(nanoseconds));
                return Ok(Reply::Advanced { left: left.as_nanos() as u64 });
            }
            Command::Capture { output, path } => {
                let output = OutputId::new(output).ok_or("0 is no output")?;
                let image = self.backend.capture(output)?;
                std::fs::write(path, &image.pixels)?;
                return Ok(Reply::Captured { width: image.width, height: image.height });
            }
            Command::Listen { path, client } => {
                let kind = match client {
                    Client::Shell => Kind::Shell,
                    Client::Portal => Kind::portal(),
                    Client::App => Kind::App(Program { unit: Some(APP_UNIT.into()), ..Program::default() }),
                    Client::Lock => Kind::Lock,
                    Client::Program => Kind::App(Program { executable: Some(PROGRAM.into()), ..Program::default() }),
                    Client::Sandboxed => Kind::Sandboxed {
                        engine: None,
                        app_id: Some("org.example.Sandboxed".into()),
                        maker: Program { unit: Some("sandbox.scope".into()), ..Program::default() },
                    },
                };
                self.listen(&path, move |state, stream| {
                    state.insert_client(stream, kind.clone());
                    Ok(())
                })?;
            }
            Command::Pointer { x, y } => self.hands_did(HandEvent::PointerTo(Point::new(x, y))),
            Command::PointerBy { x, y } => {
                self.hands_did(HandEvent::PointerBy { by: Point::new(x, y), raw: Point::new(x * 2., y * 2.) });
            }
            Command::Repeat { times, command } => {
                for _ in 0..times {
                    self.command(Command::clone(&command))?;
                    self.display.flush_clients().map_err(|error| error.to_string())?;
                }
            }
            Command::Together(commands) => {
                for command in commands {
                    self.command(command)?;
                }
            }
            Command::KeyLost { code } => self.hands_did(HandEvent::KeyLost { key: code }),
            Command::ButtonLost { code } => self.hands_did(HandEvent::ButtonLost { button: code }),
            Command::Button { code, pressed } => self.hands_did(HandEvent::Button { button: code, pressed }),
            Command::Wheel { x, y } => {
                let (speed, natural) = (self.settings.mouse.scroll_speed, self.settings.mouse.natural_scroll);
                let scroll = |turned| Scroll { source: AxisSource::Wheel, by: [None; 2], turned, speed, natural };
                for turned in [[f64::from(x), 0.], [0., f64::from(y)]].into_iter().filter(|way| *way != [0.; 2]) {
                    self.hands_did(HandEvent::Scroll(scroll(turned)));
                }
            }
            Command::Fingers { x, y } => {
                let pad = &self.settings.touchpad;
                let (source, by) = (AxisSource::Finger, [Some(x), Some(y)]);
                let (speed, natural) = (pad.scroll_speed, pad.natural_scroll);
                self.hands_did(HandEvent::Scroll(Scroll { source, by, turned: [0.; 2], speed, natural }));
            }
            Command::Devices => {
                self.open_devices("seat0", Files, |_| ()).map_err(|error| error.to_string())?;
            }
            Command::CloseDevices => self.close_devices(),
            Command::Touch(touch) => self.hands_did(match touch {
                Touch::Down { finger, x, y } => HandEvent::TouchDown { finger, at: Point::new(x, y) },
                Touch::Move { finger, x, y } => HandEvent::TouchMoved { finger, to: Point::new(x, y) },
                Touch::Up { finger } => HandEvent::TouchUp { finger },
                Touch::Cancel => HandEvent::TouchCancelled,
            }),
            Command::Pen(pen) => {
                let tool = TabletToolDescriptor {
                    tool_type: TabletToolType::Pen,
                    hardware_serial: 7,
                    hardware_id_wacom: 0,
                    capabilities: TabletToolCapabilities::PRESSURE,
                };
                let tablet = || TabletDescriptor { name: "Tablet".into(), usb_id: Some((1, 2)), syspath: None };
                let (at, axes) = match pen {
                    Pen::Near { x, y } => (Point::new(x, y), AxisFrame::new().pressure(0.)),
                    Pen::Move { x, y, pressure } => (Point::new(x, y), AxisFrame::new().pressure(pressure)),
                    _ => (self.pointer(), AxisFrame::new()),
                };
                let did = match pen {
                    Pen::Near { .. } => ToolDid::Near(tablet()),
                    Pen::Move { .. } => ToolDid::Moved,
                    Pen::Tip { down } => ToolDid::Tip(down),
                    Pen::Button { code, pressed } => ToolDid::Button { button: code, pressed },
                    Pen::Gone => ToolDid::Gone,
                };
                self.hands_did(HandEvent::Tool(ToolEvent { tool, at, axes, did }));
            }
            Command::Swipe(swipe) => self.hands_did(match swipe {
                Swipe::Begin { fingers } => HandEvent::SwipeBegun { fingers, for_app: false },
                Swipe::Move { x, y } => HandEvent::SwipeMoved(Point::new(x, y)),
                Swipe::End { cancelled } => HandEvent::SwipeEnded { cancelled },
            }),
            Command::Pinch(pinch) => self.hands_did(match pinch {
                Pinch::Begin { fingers } => HandEvent::PinchBegun(fingers),
                Pinch::Move { scale } => HandEvent::PinchMoved { by: Point::default(), scale, rotation: 0. },
                Pinch::End { cancelled } => HandEvent::PinchEnded { cancelled },
            }),
            Command::Rest { fingers, lifted: true } => {
                self.hands_did(HandEvent::HoldEnded { fingers, cancelled: false });
            }
            Command::Rest { fingers, lifted: false } => self.hands_did(HandEvent::HoldBegun(fingers)),
            Command::ShowPointer => self.show_cursor(true),
            Command::AskLock => self.lock(Why::Key),
            Command::HoldIdle(held) => self.held_by_logind(held),
            Command::EndRefused => self.end_refused(),
            Command::Terminate => self.terminate(),
            Command::Lid(closed) => self.lid_moved(closed),
            Command::LidBegan(closed) => self.lid_began(closed),
            Command::Sleeps(true) => self.goes_to_sleep(0),
            Command::Sleeps(false) => self.woke(),
            Command::Lock(true) => _ = self.begin_lock(),
            Command::Lock(false) => self.end_lock(),
            Command::LockProgram(command) => {
                self.set_lock_program(command.into_iter().map(Into::into).collect());
            }
            Command::HoldCopies(hold) => self.hold_copies(hold),
            Command::CornersByGpu { answers } => self.framing.by_gpu = Some(answers),
            Command::SavePower(saving) => self.save_power(saving),
            Command::Power { output, on } => self.power(OutputId::new(output).ok_or("0 is no output")?, on),
            Command::PowerNew(on) => self.power_new(on),
            Command::Wallpaper { path } => self.set_wallpaper(path),
            Command::Key { code, pressed } => self.hands_did(HandEvent::Key { key: code, pressed }),
            Command::Compose { done, open } => {
                if !self.compose(done, open) {
                    return Err("no text field is in use".into());
                }
            }
            Command::WatchKeys { all, grabs, modifiers, strokes } => {
                for wants in [Wants::All(all), Wants::Grab(grabs), Wants::Some { modifiers, strokes }] {
                    self.wants_keys("reader".into(), wants);
                }
            }
            Command::Toggle { name } => self.toggle_surface(&name, Reason::Key),
            Command::Overview { view } => self.show(match view {
                0 => View::Desktop,
                1 => View::Windows,
                _ => View::Apps,
            }),
            Command::Hold { overview, workspace } => {
                if let Some(at) = overview {
                    self.hold_overview(at);
                }
                if let Some((output, at)) = workspace {
                    let output = OutputId::new(output).ok_or("0 is no output")?;
                    self.hold_switch(output, at);
                }
            }
            Command::Wish { app, place, level, listed, focus } => {
                let place = place.map(|(x, y)| Point::new(x, y));
                self.wish(app, Wish { place, level: level.into(), listed, focus });
            }
            Command::Ready { size, ready } => self.set_ready(size, ready),
            Command::Settings { toml } => self.set_settings(settings_of(toml)?),
            Command::TryDisplays { toml, test } => {
                let wanted = settings_of(toml)?.display.clone();
                self.try_displays(wanted, test, |state, result| state.outputs.decided.push(result));
            }
            Command::Connect { output } => {
                let output = output.parse()?;
                self.backend::<Headless>().ok_or("not a headless compositor")?.connect(&output)?;
                self.set_outputs(self.backend.outputs());
            }
            Command::Disconnect { output } => {
                let output = OutputId::new(output).ok_or("0 is no output")?;
                self.backend::<Headless>().ok_or("not a headless compositor")?.disconnect(output);
                self.set_outputs(self.backend.outputs());
                self.give_up_lost();
            }
            Command::Lose { output } => {
                let output = OutputId::new(output).ok_or("0 is no output")?;
                self.backend::<Headless>().ok_or("not a headless compositor")?.lose(output);
                self.set_outputs(self.backend.outputs());
            }
            Command::Come { output } => {
                let output = output.parse()?;
                let info = self.backend::<Headless>().ok_or("not a headless compositor")?.come(&output);
                self.output_comes(info?);
            }
            Command::ComeBack { output } => {
                let output = OutputId::new(output).ok_or("0 is no output")?;
                let info = self.backend::<Headless>().ok_or("not a headless compositor")?.come_back(output);
                self.output_comes(info.ok_or("it was not lost")?);
            }
            Command::Refuse { output, size } => {
                let output = OutputId::new(output).ok_or("0 is no output")?;
                let info = self.backend::<Headless>().ok_or("not a headless compositor")?.refuse(output, size);
                self.output_comes(info?);
            }
            Command::StayAway { output } => {
                let output = OutputId::new(output).ok_or("0 is no output")?;
                self.backend::<Headless>().ok_or("not a headless compositor")?.stay_away(output);
                self.output_stays_away(output);
            }
            Command::Hasten { times } => self.hasten_displays(times),
            Command::Lit { output } => {
                let output = OutputId::new(output).ok_or("0 is no output")?;
                if !self.backend::<Headless>().ok_or("not a headless compositor")?.is_lit(output) {
                    return Err("it waits for its first picture".into());
                }
                self.set_outputs(self.backend.outputs());
            }
            Command::Return { output } => {
                let output = OutputId::new(output).ok_or("0 is no output")?;
                self.backend::<Headless>().ok_or("not a headless compositor")?.find(output);
                self.set_outputs(self.backend.outputs());
            }
            Command::Swap { output, by } => {
                let (output, by) = (OutputId::new(output).ok_or("0 is no output")?, by.parse()?);
                let backend = self.backend::<Headless>().ok_or("not a headless compositor")?;
                backend.disconnect(output);
                backend.connect(&by)?;
                self.set_outputs(self.backend.outputs());
                self.give_up_lost();
            }
            Command::Gpus { gpus, plane } => {
                let formats = |codes: &[u32], modifiers: &[u64]| -> FormatSet {
                    let codes = codes.iter().filter_map(|code| Fourcc::try_from(*code).ok());
                    let of = |code| modifiers.iter().map(move |modifier| Format { code, modifier: (*modifier).into() });
                    codes.flat_map(of).collect()
                };
                let gpu = |(number, Gpu { node, integrated, codes, modifiers, drawn }): (u32, Gpu)| backend::Gpu {
                    device: DeviceId(number),
                    node,
                    integrated,
                    formats: formats(&codes, &modifiers),
                    drawn: formats(&codes, &drawn),
                };
                let gpus = (0..).zip(gpus).map(gpu).collect();
                let argb = [Fourcc::Argb8888 as u32];
                let plane = plane.map(|modifiers| backend::Plane { formats: formats(&argb, &modifiers) });
                self.backend::<Headless>().ok_or("not a headless compositor")?.pretend(gpus, plane);
                self.set_outputs(self.backend.outputs());
            }
            Command::BreakX11(how) => self.break_x11(how),
            Command::Apart => self.backend::<Headless>().ok_or("not a headless compositor")?.apart = true,
            Command::BreakUploads => self.surfaces.uploads.breaks = true,
            Command::HangUploads(gpu) => self.surfaces.uploads.hang(gpu.map(DeviceId)),
            Command::LimitBlurs(gpu, bytes) => {
                self.backend.renderer(DeviceId(gpu)).ok_or("there is no such GPU")?.limit_blurs(bytes);
            }
            Command::Unread(gpu) => self.surfaces.faults.unread = Some(DeviceId(gpu)),
            Command::Undrawn(gpu) => self.surfaces.faults.undrawn = Some(DeviceId(gpu)),
            Command::Sampled(gpu) => self.surfaces.faults.sampled = Some(DeviceId(gpu)),
            Command::Unlisted(gpu) => self.surfaces.faults.unlisted = Some(DeviceId(gpu)),
            Command::Fenced(gpu) => self.surfaces.faults.fenced = Some(DeviceId(gpu)),
            Command::Lost(gpu) => self.surfaces.faults.lost = Some(DeviceId(gpu)),
            Command::Full(gpu) => self.surfaces.faults.full = Some(DeviceId(gpu)),
            Command::Tears(tears) => self.surfaces.faults.tears = tears,
            Command::Misread(gpu, right) => self.surfaces.faults.misread = Some((DeviceId(gpu), right)),
            Command::CloseGpu(gpu) => {
                self.backend::<Headless>().ok_or("not a headless compositor")?.close(DeviceId(gpu));
                self.gpu_closed(DeviceId(gpu));
            }
            Command::Away(away) => {
                self.backend::<Headless>().ok_or("not a headless compositor")?.away = away;
                self.note_power();
                self.replan();
            }
            Command::DrawAfresh => {
                self.backend::<Headless>().ok_or("not a headless compositor")?.forget();
                self.redraw_all();
            }
            Command::Outputs => return Ok(Reply::Outputs(self.outputs.ids().len())),
            Command::Report => return Ok(Reply::Report(Box::new(self.report()))),
            Command::Reset => {
                self.frames.log = Some(Log::default());
                self.input.done.clear();
            }
            Command::Quit => self.stop(),
        }
        Ok(Reply::Done)
    }

    fn report(&mut self) -> Report {
        let first = self.backend::<Headless>().map(|headless| headless.answers.clone()).unwrap_or_default();
        let devices = self.backend.devices().into_iter();
        let pictures =
            devices.filter_map(|device| Some((device.0, self.backend.renderer(device)?.count_pictures()))).collect();
        let devices = self.backend.devices().into_iter();
        let memory = |device: DeviceId| {
            let memory = self.backend.renderer(device)?.memory();
            Some((device.0, [memory.pictures, memory.caches]))
        };
        let memory = devices.filter_map(memory).collect();
        let uploads = self.uploads();
        let log = self.frames.log.as_ref();
        let surface = |s: crate::shell::SurfaceInfo| Surface {
            role: s.role,
            name: s.name,
            output: s.output.raw(),
            picture: s.picture,
            rect: s.rect.map(|rect| [rect.x, rect.y, rect.width, rect.height]),
            open: s.open,
            commits: s.commits,
            size_requests: s.size_requests,
        };
        let output = |id: OutputId| {
            let info = self.outputs.info(id)?;
            let period = 1_000_000_000_000 / info.refresh.max(1) as u64;
            Some(Output {
                number: id.raw(),
                scale: info.scale,
                period,
                pictures: self.sync.pictures(id),
                on: self.backend.shows(id),
            })
        };
        let window = |id| {
            let info = self.xdg.info(id);
            (id.raw(), info.app_id, info.title)
        };
        let limits = |w: &dwerg_layout::Window| {
            let most = |side: f64| if side.is_finite() { side } else { 0. };
            let (width, height) = w.max_size.map_or((0., 0.), |max| (most(max.width), most(max.height)));
            (w.id.raw(), [w.min_size.width, w.min_size.height, width, height])
        };
        let place = |w: &dwerg_layout::Window| (w.id.raw(), [w.rect.x, w.rect.y, w.rect.width, w.rect.height]);
        let those = |so: &dyn Fn(&WlSurface) -> bool| {
            let windows = self.desktop.layout().all_windows().map(|window| window.id);
            windows.filter(|id| self.xdg.surface(*id).is_some_and(so)).map(|id| id.raw()).collect()
        };
        let offer = |(offer, shown): (crate::backend::Offer, Option<_>)| Offer {
            number: offer.id.raw(),
            modes: offer.modes.iter().map(|mode| (mode.size.0, mode.size.1, mode.refresh)).collect(),
            mode: offer.mode,
            can_vary: offer.can_vary,
            shown: shown.is_some(),
        };
        Report {
            offers: self.offers().into_iter().map(offer).collect(),
            decided: self.outputs.decided.clone(),
            now: self.now().since_start().as_nanos() as u64,
            shell: self.shell_process.pid(),
            lock: self.lock_pid(),
            locked: (self.is_locked(), self.shows_lock()),
            holding_session: self.holding_session(),
            asleep: self.sleep.is_some(),
            fell_asleep: self.fell_asleep(),
            lid_is_loginds: self.lid_is_loginds(),
            pointer: (self.pointer().x, self.pointer().y),
            outputs: self.outputs.ids().into_iter().filter_map(output).collect(),
            first_pictures: first.into_iter().map(|(id, picture)| (id.raw(), picture)).collect(),
            surfaces: self.shell_surfaces().into_iter().map(surface).collect(),
            windows: self.desktop.layout().windows().map(|w| window(w.id)).collect(),
            limits: self.desktop.layout().windows().map(limits).collect(),
            places: self.desktop.layout().all_windows().map(place).collect(),
            on: self
                .desktop
                .layout()
                .all_windows()
                .filter_map(|w| Some((w.id.raw(), w.workspace.raw(), self.output_with(w.workspace)?.raw())))
                .collect(),
            answers: self.wm.answers.iter().map(|(id, took)| (id.raw(), took.as_nanos() as u64)).collect(),
            waiting: self.sync.waiting(),
            games: those(&|surface| self.is_game(surface)),
            fullscreen: self.desktop.layout().windows().filter(|w| w.state.fullscreen).map(|w| w.id.raw()).collect(),
            tearing: those(&may_tear),
            caret: self.text_field().and_then(|field| field.caret).map(|c| [c.x, c.y, c.width, c.height]),
            timings: self.timings().map(|(output, timings)| (output.raw(), timings)).collect(),
            layouts: self.layouts_of_workspaces(),
            x11: self.x11.name(),
            scene: self.scene.size(),
            pictures,
            memory,
            copies: self.copies_found(),
            frames: log.iter().flat_map(|log| &log.frames).map(Frame::from).collect(),
            first_buffers: log
                .iter()
                .flat_map(|log| &log.first_buffers)
                .map(|(index, at)| (*index, at.since_start().as_nanos() as u64))
                .collect(),
            drawn: log.iter().flat_map(|log| &log.drawn).cloned().collect(),
            commits: log.iter().flat_map(|log| &log.commits).map(|c| (c.0, c.1.clone(), c.2.raw())).collect(),
            game_graph_commits: log.map_or(0, |log| log.game_graph_commits),
            game_wakeups: log.map_or(0, |log| log.game_wakeups),
            updates: log.map_or(0, |log| log.updates),
            rectangles: log.map_or(0, |log| log.rectangles.get()),
            corners: self.framing.reads,
            sent: log.map_or([0; 2], |log| [log.sent[1], log.sent[2]]),
            uploads,
            wallpapers: self.wallpapers(),
            actions: self.input.done.clone(),
            heard_keys: log.map_or_else(Vec::new, |log| log.heard_keys.clone()),
            needs: self.told_needs().iter().map(|app| (app.unit.clone(), app.every_core, app.game)).collect(),
        }
    }
}

/// Opens the files of devices without a session.
struct Files;

impl ::input::LibinputInterface for Files {
    fn open_restricted(&mut self, path: &Path, flags: i32) -> Result<OwnedFd, i32> {
        let flags = OFlags::from_bits_retain(flags as u32) | OFlags::CLOEXEC;
        rustix::fs::open(path, flags, FsMode::empty()).map_err(|error| -error.raw_os_error())
    }

    fn close_restricted(&mut self, file: OwnedFd) {
        drop(file);
    }
}
