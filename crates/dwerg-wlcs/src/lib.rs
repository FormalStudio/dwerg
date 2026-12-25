//! The compositor as wlcs, Mir's Wayland conformance suite, loads it: `just wlcs`. wlcs calls from its own thread, so each
//! call goes to the compositor's thread as a [`Call`] and is over when that has answered. A test takes a client's next round
//! trip to be after it.

use std::{
    io,
    os::{
        fd::{AsRawFd, OwnedFd},
        unix::net::UnixStream,
    },
    sync::{
        atomic::{AtomicU32, Ordering},
        mpsc,
    },
    thread::JoinHandle,
};

use dwerg_comp::{
    ClockKind, Compositor, Error, Options, State,
    access::{Kind, Program},
    backend::headless::Headless,
    input::HandEvent,
};
use dwerg_layout::Point;
use dwerg_settings::{Origin, Settings};
use smithay::reexports::calloop::channel::{self, Channel, Event, Sender};
use wayland_sys::{
    // Which of its names `ffi_dispatch` needs depends on how the workspace links libwayland.
    client::*,
    common::{wl_fixed_t, wl_fixed_to_double},
    ffi_dispatch,
};
use wlcs::{
    Wlcs, extension_list,
    ffi_display_server_api::{WlcsExtensionDescriptor, WlcsIntegrationDescriptor, WlcsServerIntegration},
    ffi_wrappers::wlcs_server,
    wlcs_server_integration,
};

wlcs_server_integration!(Server);

/// The globals wlcs has tests for. It skips the tests of all others.
static EXTENSIONS: &[WlcsExtensionDescriptor] = extension_list!(
    ("wl_compositor", 6),
    ("wl_subcompositor", 1),
    ("wl_seat", 9),
    ("wl_output", 4),
    ("xdg_wm_base", 6),
    ("zxdg_decoration_manager_v1", 1),
    ("zxdg_output_manager_v1", 3),
    ("wp_viewporter", 1),
    ("wp_fractional_scale_manager_v1", 1),
    ("zwp_text_input_manager_v3", 1),
);

static DESCRIPTOR: WlcsIntegrationDescriptor = WlcsIntegrationDescriptor {
    version: 1,
    num_extensions: EXTENSIONS.len(),
    supported_extensions: EXTENSIONS.as_ptr(),
};

enum Call {
    Connect { stream: UnixStream, client: i32 },
    Place { client: i32, surface: u32, at: Point },
    Move(Point),
    MoveBy(Point),
    Button { code: u32, pressed: bool },
    TouchDown { finger: u32, at: Point },
    TouchMove { finger: u32, to: Point },
    TouchUp { finger: u32 },
    Stop,
}

/// A call, and what is dropped when it has been answered.
type Waiting = (Call, mpsc::Sender<()>);

/// What its clients are taken for: a program that sees all windows, since the tests of their list want that.
const PROGRAM: &str = "/opt/wlcs/wlcs";

/// wlcs has a client's end of the connection only, so that descriptor's number tells its clients apart.
fn kind(client: i32) -> Kind {
    Kind::App(Program { executable: Some(PROGRAM.into()), unit: Some(client.to_string()), ..Default::default() })
}

fn answer(state: &mut State, call: Call) {
    match call {
        Call::Connect { stream, client } => state.insert_client(stream, kind(client)),
        Call::Place { client, surface, at } => state.put_window(&kind(client), surface, at),
        Call::Move(to) => state.hands_did(HandEvent::PointerTo(to)),
        Call::MoveBy(by) => state.hands_did(HandEvent::PointerBy { by, raw: by }),
        Call::Button { code, pressed } => state.hands_did(HandEvent::Button { button: code, pressed }),
        Call::TouchDown { finger, at } => state.hands_did(HandEvent::TouchDown { finger, at }),
        Call::TouchMove { finger, to } => state.hands_did(HandEvent::TouchMoved { finger, to }),
        Call::TouchUp { finger } => state.hands_did(HandEvent::TouchUp { finger }),
        Call::Stop => state.stop(),
    }
}

fn run(calls: Channel<Waiting>) -> Result<(), Error> {
    let output = "1280x1024@60".parse().map_err(Error::Loop)?;
    let mut compositor = Compositor::new(Options::default(), |_| Headless::open(&[output], ClockKind::Real))?;
    let allowed = (Origin::User, format!("privacy.allowed-programs = [{PROGRAM:?}]"));
    let (settings, _) = Settings::from_layers([allowed], &Settings::default());
    compositor.state().set_settings(settings);
    let source = compositor.state().handle().insert_source(calls, |event, _, state| match event {
        Event::Msg((call, answered)) => {
            answer(state, call);
            drop(answered);
        }
        Event::Closed => state.stop(),
    });
    source.map_err(|e| Error::Loop(e.to_string()))?;
    compositor.run()
}

#[derive(Default)]
struct Server {
    running: Option<(Sender<Waiting>, JoinHandle<()>)>,
}

impl Server {
    fn send(&self, call: Call) {
        if let Some((calls, _)) = &self.running {
            send(calls, call);
        }
    }
}

/// Returns when the call is answered. A compositor that is gone has already failed the test: its clients are disconnected.
fn send(calls: &Sender<Waiting>, call: Call) {
    let (answered, answer) = mpsc::channel();
    if calls.send((call, answered)).is_ok() {
        let _ = answer.recv();
    }
}

impl Wlcs for Server {
    type Pointer = Pointer;
    type Touch = Finger;

    fn new() -> Self {
        // Only the first server of the process sets it.
        drop(
            tracing_subscriber::fmt()
                .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
                .with_writer(io::stderr)
                .try_init(),
        );
        Self::default()
    }

    fn start(&mut self) {
        let (calls, received) = channel::channel();
        let thread = std::thread::spawn(|| {
            if let Err(error) = run(received) {
                eprintln!("the compositor ended: {error}");
            }
        });
        self.running = Some((calls, thread));
    }

    fn stop(&mut self) {
        self.send(Call::Stop);
        if let Some((_, thread)) = self.running.take()
            && thread.join().is_err()
        {
            // wlcs has no way to hear of it, and a test must not pass over a panic.
            std::process::abort();
        }
    }

    fn create_client_socket(&self) -> io::Result<OwnedFd> {
        let (ours, stream) = UnixStream::pair()?;
        self.send(Call::Connect { stream, client: ours.as_raw_fd() });
        Ok(ours.into())
    }

    fn position_window_absolute(&self, display: *mut wl_display, surface: *mut wl_proxy, x: i32, y: i32) {
        // SAFETY: wlcs passes a display and a surface of it that are both alive for the call.
        let (client, surface) = unsafe {
            (
                ffi_dispatch!(wayland_client_handle(), wl_display_get_fd, display),
                ffi_dispatch!(wayland_client_handle(), wl_proxy_get_id, surface),
            )
        };
        self.send(Call::Place { client, surface, at: Point::new(x.into(), y.into()) });
    }

    fn create_pointer(&mut self) -> Option<Pointer> {
        self.running.as_ref().map(|(calls, _)| Pointer(calls.clone()))
    }

    fn create_touch(&mut self) -> Option<Finger> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let finger = NEXT.fetch_add(1, Ordering::Relaxed);
        self.running.as_ref().map(|(calls, _)| Finger { calls: calls.clone(), finger })
    }

    fn get_descriptor(&self) -> &WlcsIntegrationDescriptor {
        &DESCRIPTOR
    }
}

fn point(x: wl_fixed_t, y: wl_fixed_t) -> Point {
    Point::new(wl_fixed_to_double(x), wl_fixed_to_double(y))
}

struct Pointer(Sender<Waiting>);

impl wlcs::Pointer for Pointer {
    fn move_absolute(&mut self, x: wl_fixed_t, y: wl_fixed_t) {
        send(&self.0, Call::Move(point(x, y)));
    }

    fn move_relative(&mut self, dx: wl_fixed_t, dy: wl_fixed_t) {
        send(&self.0, Call::MoveBy(point(dx, dy)));
    }

    fn button_up(&mut self, button: i32) {
        send(&self.0, Call::Button { code: button as u32, pressed: false });
    }

    fn button_down(&mut self, button: i32) {
        send(&self.0, Call::Button { code: button as u32, pressed: true });
    }
}

/// Each of wlcs's touch devices has one finger. Its places come in whole pixels, though their type is `wl_fixed_t`.
struct Finger {
    calls: Sender<Waiting>,
    finger: u32,
}

impl wlcs::Touch for Finger {
    fn touch_down(&mut self, x: wl_fixed_t, y: wl_fixed_t) {
        send(&self.calls, Call::TouchDown { finger: self.finger, at: Point::new(x.into(), y.into()) });
    }

    fn touch_move(&mut self, x: wl_fixed_t, y: wl_fixed_t) {
        send(&self.calls, Call::TouchMove { finger: self.finger, to: Point::new(x.into(), y.into()) });
    }

    fn touch_up(&mut self) {
        send(&self.calls, Call::TouchUp { finger: self.finger });
    }
}
