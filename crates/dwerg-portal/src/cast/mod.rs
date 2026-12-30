//! Screens and windows as streams of PipeWire. The compositor has the user asked what to share, gives the sources of that,
//! and makes the pictures, which go straight into the buffers that the reader has. Nothing is copied here. The buffers are
//! the GPU's where the reader takes them, and memory that both sides have otherwise.
//!
//! Each cast has a thread and two connections of its own, to the compositor and to PipeWire, and is over when they are.

mod format;
mod gpu;
mod pointer;
mod pool;
mod state;
mod stream;

use std::{
    cell::RefCell,
    collections::VecDeque,
    io,
    os::fd::AsRawFd,
    rc::Rc,
    thread::{self, JoinHandle},
};

use pipewire::{
    channel::{Receiver, Sender, channel},
    context::ContextRc,
    core::PW_ID_CORE,
    main_loop::MainLoopRc,
    spa::support::system::IoFlags,
};
use rustix::time::{TimerfdClockId, TimerfdFlags, timerfd_create};
use wayland_client::{Connection, EventQueue, backend::WaylandError};

use dwerg_protocol::share::client::dwerg_control_v1::DwergControlV1;
pub use dwerg_protocol::share::client::dwerg_share_v1::{Device, Yes};
use state::{Heard, State};

/// What an app wants to see.
#[derive(Clone, Debug)]
pub struct Wish {
    /// The app.
    pub app_id: String,
    /// Whether it takes displays.
    pub displays: bool,
    /// Whether it takes windows.
    pub windows: bool,
    /// Whether it takes more than one of them.
    pub several: bool,
    /// How it wants the pointer.
    pub pointer: Pointer,
    /// Whether it wants to be remembered after its end, which is up to the user.
    pub lasts: bool,
    /// What it was allowed before. When all of it is there the user is not asked.
    pub known: Vec<Known>,
    /// What it wants to do beside that in place of the user's hands. With any of it, it can go without pictures.
    pub devices: Device,
    /// What it was allowed of that before.
    pub known_devices: Device,
}

impl Default for Wish {
    fn default() -> Self {
        Self {
            app_id: String::new(),
            displays: false,
            windows: false,
            several: false,
            pointer: Pointer::default(),
            lasts: false,
            known: Vec::new(),
            devices: Device::empty(),
            known_devices: Device::empty(),
        }
    }
}

/// Something that was shared, as it can be found again.
#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(missing_docs, reason = "the names say it")]
pub enum Known {
    /// A display, by its monitor.
    Display { make: String, model: String, serial: String, connector: String },
    /// A window, for as long as it is open.
    Window { identifier: String, app_id: String },
}

/// How the pointer is in it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Pointer {
    /// Not at all.
    #[default]
    Hidden,
    /// Drawn into the pictures.
    Drawn,
    /// Told beside them, for a reader that draws it.
    Told,
}

/// A stream that an app can read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    /// Its number in PipeWire.
    pub id: u32,
    /// The size of its pictures in the beginning.
    pub size: (u32, u32),
    /// The size of what it is of on the desktop.
    pub logical: (i32, i32),
    /// Where a display is on the desktop.
    pub at: Option<(i32, i32)>,
    /// What it is of.
    pub known: Known,
}

/// What becomes of a cast.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// It can be read, with a stream for each source in their order.
    Started(Vec<Node>, Yes),
    /// The same for one that also does what hands do, which comes before it.
    Controls(Control),
    /// The user said no.
    Refused,
    /// It is over, or did not begin.
    Ended,
}

/// The way in for an app that does what hands do. It works for as long as the cast lasts.
#[derive(Clone, Debug)]
pub struct Control {
    connection: Connection,
    object: DwergControlV1,
    /// The displays: left, top, width and height.
    pub zones: Vec<[i32; 4]>,
}

impl PartialEq for Control {
    fn eq(&self, other: &Self) -> bool {
        self.object == other.object
    }
}

impl Eq for Control {}

impl Control {
    /// Does something, now.
    pub fn does(&self, what: impl FnOnce(&DwergControlV1)) {
        what(&self.object);
        // What the socket has no room for goes with the next one.
        self.connection.flush().ok();
    }
}

/// Something that is cast until this is dropped.
pub struct Cast {
    end: Sender<()>,
    thread: Option<JoinHandle<()>>,
}

impl Cast {
    /// Begins one. What becomes of it is told on its thread, `Ended` once and as the last thing.
    pub fn start(connection: Connection, wish: Wish, tell: impl Fn(Event) + Send + 'static) -> io::Result<Self> {
        let (end, ends) = channel();
        let thread = thread::Builder::new().name("cast".into()).spawn(move || {
            let tell = Rc::new(tell);
            let told = tell.clone();
            if let Err(error) = run(&connection, &wish, Box::new(move |event| told(event)), ends) {
                tracing::error!("a cast ended: {error}");
            }
            tell(Event::Ended);
        })?;
        Ok(Self { end, thread: Some(thread) })
    }
}

impl Drop for Cast {
    fn drop(&mut self) {
        // It fails when the thread has ended by itself.
        self.end.send(()).ok();
        // Once this returns nothing goes out any more. Its own thread can not wait for itself.
        if let Some(thread) = self.thread.take().filter(|thread| thread.thread().id() != thread::current().id()) {
            thread.join().ok();
        }
    }
}

/// The turn of everything that happens on the thread. What PipeWire calls can call back before it returns, so nothing is
/// done in a callback but to note it here.
struct Turn {
    queue: RefCell<EventQueue<State>>,
    state: RefCell<State>,
    heard: Inbox,
    main: MainLoopRc,
}

/// What was heard and not looked at yet.
type Inbox = Rc<RefCell<VecDeque<Heard>>>;

impl Turn {
    /// Does what there is to do. One that is under way does it as well.
    fn turn(&self) {
        let Ok(mut state) = self.state.try_borrow_mut() else { return };
        let mut queue = self.queue.borrow_mut();
        loop {
            let told = queue.dispatch_pending(&mut state).unwrap_or_else(|error| {
                tracing::error!("the compositor is gone: {error}");
                state.is_over = true;
                0
            });
            while let Some(heard) = self.next() {
                state.hear(heard);
            }
            state.go_on();
            // A buffer that was tried meanwhile can have brought more from the compositor.
            if told == 0 && self.heard.borrow().is_empty() {
                break;
            }
        }
        // One that does not take it now is written to again after the next turn.
        queue.flush().ok();
        if state.is_over {
            self.main.quit();
        }
    }

    fn next(&self) -> Option<Heard> {
        self.heard.borrow_mut().pop_front()
    }

    fn read(&self) {
        if let Ok(queue) = self.queue.try_borrow()
            && let Some(guard) = queue.prepare_read()
            && let Err(error) = guard.read()
            && !matches!(&error, WaylandError::Io(error) if error.kind() == io::ErrorKind::WouldBlock)
        {
            tracing::error!("the compositor is gone: {error}");
            self.main.quit();
        }
    }
}

fn run(
    connection: &Connection,
    wish: &Wish,
    tell: state::Tell,
    ends: Receiver<()>,
) -> Result<(), Box<dyn std::error::Error>> {
    let main = MainLoopRc::new(None)?;
    // An app that is to have the hands and no pictures has them where PipeWire is not running as well.
    let sees = wish.displays || wish.windows;
    let core = sees.then(|| ContextRc::new(&main, None)?.connect_rc(None)).transpose()?;
    let timer = Rc::new(timerfd_create(TimerfdClockId::Monotonic, TimerfdFlags::CLOEXEC | TimerfdFlags::NONBLOCK)?);
    let heard = Inbox::default();
    let (queue, share) = State::ask(connection, wish)?;
    let turn = Rc::<Turn>::new_cyclic(|turn| {
        let hears = stream::Hears { inbox: heard.clone(), turn: turn.clone() };
        let state = State::new(share, wish.pointer, tell, timer.clone(), core.clone(), hears);
        Turn { queue: RefCell::new(queue), state: RefCell::new(state), heard, main: main.clone() }
    });

    let quits = main.downgrade();
    let _ends = ends.attach(main.loop_(), move |()| quits.upgrade().iter().for_each(|main| main.quit()));
    let quits = main.downgrade();
    let of_core = move |id, _, _, message: &str| {
        if id == PW_ID_CORE {
            tracing::error!("PipeWire is gone: {message}");
            quits.upgrade().iter().for_each(|main| main.quit());
        }
    };
    let _core = core.as_ref().map(|core| core.add_listener_local().error(of_core).register());
    let turns = turn.clone();
    let fd = connection.backend().poll_fd().as_raw_fd();
    let _wayland = main.loop_().add_io(fd, IoFlags::IN | IoFlags::ERR | IoFlags::HUP, move |_| {
        turns.read();
        turns.turn();
    });
    let turns = turn.clone();
    let _timer = main.loop_().add_io(timer.as_raw_fd(), IoFlags::IN, move |timer| {
        // SAFETY: the timer is open for as long as the state is, which this closure holds.
        let timer = unsafe { std::os::fd::BorrowedFd::borrow_raw(*timer) };
        rustix::io::read(timer, &mut [0; 8]).ok();
        turns.turn();
    });
    turn.turn();
    if !turn.state.borrow().is_over {
        main.run();
    }
    Ok(())
}
