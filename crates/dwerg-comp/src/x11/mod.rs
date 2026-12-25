//! X11 apps: Xwayland, and Smithay's window manager for it.
//!
//! The compositor holds the display from its start ([`display`]) and starts Xwayland when the first client connects. Xwayland
//! ends by itself a while after its last client, and the next one starts it again under the same number.
//!
//! The window manager can panic in some 190 places and waits for answers of Xwayland. So nothing outside this module keeps a
//! handle into it: the layout and the scene know a window by its [`WindowId`](dwerg_layout::WindowId), and [`Said`] is what
//! one says of itself, copied. Everything that touches the window manager goes through [`State::in_x11`], where a panic ends
//! and a clock runs ([`watch`]). Both cost the X11 apps, and nothing else.

mod display;
mod manager;
mod place;
mod said;
mod screen;
mod watch;

use std::{
    io,
    os::{fd::OwnedFd, unix::net::UnixStream},
    panic::{AssertUnwindSafe, catch_unwind},
    process::{Command, Stdio},
    time::Duration,
};

use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    net::accept,
    process::{Signal, pidfd_send_signal},
};
use smithay::{
    reexports::{
        calloop::{
            Interest, Mode, PostAction, RegistrationToken,
            generic::Generic,
            timer::{TimeoutAction, Timer},
        },
        wayland_server::{Client, DisplayHandle, backend::ClientId},
    },
    wayland::xwayland_shell::XWaylandShellState,
    xwayland::{XWayland, XWaylandClientData, XWaylandEvent, xwm::X11Wm},
};

pub(crate) use said::Said;

use crate::{State, process};
use display::Display;
use manager::Manager;
use watch::Watch;

/// How long Xwayland stays after its last client, in seconds. Many a script starts one small program after the other.
const LINGERS: &str = "10";
/// How long it has to start.
const STARTS: Duration = Duration::from_secs(10);
/// A client that connects is taken at once. After this many looks, this far apart, at one that is not, Xwayland hangs.
const LOOKS: u32 = 3;
const LOOK: Duration = Duration::from_millis(500);

/// X11 as the compositor has it.
pub struct X11 {
    /// None where no display could be had, and then there are no X11 apps.
    display: Option<Display>,
    /// The sources of its sockets, and whether they are looked at.
    sources: Vec<RegistrationToken>,
    listens: bool,
    server: Option<Server>,
    starts: u64,
    /// How many calls into the module are under way.
    depth: u32,
    /// One of them panicked or lost the connection, so what the module holds is not used any more.
    lost: bool,
    pub(crate) shell: XWaylandShellState,
}

/// An Xwayland that runs.
struct Server {
    number: u64,
    process: OwnedFd,
    client: Client,
    watch: Watch,
    source: RegistrationToken,
    /// None until it is ready.
    manager: Option<Manager>,
}

impl X11 {
    pub(crate) fn new(display: &DisplayHandle) -> Self {
        Self {
            display: None,
            sources: Vec::new(),
            listens: false,
            server: None,
            starts: 0,
            depth: 0,
            lost: false,
            shell: XWaylandShellState::new::<State>(display),
        }
    }

    /// What belongs into `DISPLAY`.
    pub(crate) fn name(&self) -> Option<String> {
        self.display.as_ref().map(|display| format!(":{}", display.number()))
    }

    /// Has a program that is started find this display, and never the one of a session around this one.
    pub(crate) fn give_display(&self, command: &mut Command) {
        match self.name() {
            Some(name) => command.env("DISPLAY", name),
            None => command.env_remove("DISPLAY"),
        };
    }

    /// Whether this is the Xwayland that runs.
    pub(crate) fn is_server(&self, client: &ClientId) -> bool {
        self.server.as_ref().is_some_and(|server| server.client.id() == *client)
    }

    fn manager(&mut self) -> Option<&mut Manager> {
        self.server.as_mut().filter(|_| !self.lost)?.manager.as_mut()
    }
}

/// Whether a client waits to be taken.
fn is_awaited(display: &Display) -> bool {
    let sockets = display.sockets();
    let mut sockets = sockets.each_ref().map(|socket| PollFd::new(socket, PollFlags::IN));
    poll(&mut sockets, Some(&Timespec { tv_sec: 0, tv_nsec: 0 })).is_ok_and(|ready| ready > 0)
}

impl State {
    /// Takes a display. Without one the desktop is there all the same.
    pub(crate) fn open_x11(&mut self) {
        let display = match Display::take() {
            Ok(display) => display,
            Err(error) => return tracing::error!(%error, "there is no X11 display, so X11 apps do not start"),
        };
        for socket in display.sockets() {
            let source = socket.try_clone_to_owned().map(|socket| Generic::new(socket, Interest::READ, Mode::Level));
            let watched = source.map(|source| {
                self.handle.insert_source(source, |_, _, state| {
                    state.x11_client_waits();
                    Ok(PostAction::Continue)
                })
            });
            match watched {
                Ok(Ok(token)) => self.x11.sources.push(token),
                Ok(Err(error)) => tracing::error!(%error, "an X11 socket cannot be watched"),
                Err(error) => tracing::error!(%error, "an X11 socket cannot be watched"),
            }
        }
        self.x11.listens = true;
        self.x11.display = Some(display);
        if self.ready.is_session()
            && let Some(name) = self.x11.name()
            && let Err(error) = screen::write_name(&name)
        {
            tracing::error!(%error, "the session does not hear of the X11 display");
        }
    }

    fn listen_for_x11(&mut self, on: bool) {
        if std::mem::replace(&mut self.x11.listens, on) == on {
            return;
        }
        for source in &self.x11.sources {
            let done = if on { self.handle.enable(source) } else { self.handle.disable(source) };
            if let Err(error) = done {
                tracing::error!(%error, "an X11 socket cannot be watched");
            }
        }
    }

    fn x11_client_waits(&mut self) {
        self.listen_for_x11(false);
        if let Some(server) = &self.x11.server {
            let number = server.number;
            return self.look_at_x11_clients(number, LOOKS);
        }
        if let Err(error) = self.start_xwayland() {
            tracing::error!(%error, "Xwayland does not start");
            self.end_x11();
        }
    }

    /// Xwayland takes a client by itself. One that is left standing says that it hangs.
    fn look_at_x11_clients(&mut self, number: u64, looks: u32) {
        let look = move |state: &mut Self| {
            if state.x11.server.as_ref().is_none_or(|server| server.number != number) {
                return;
            }
            match (state.x11.display.as_ref().is_some_and(is_awaited), looks) {
                (false, _) => state.listen_for_x11(true),
                (true, 2..) => state.look_at_x11_clients(number, looks - 1),
                (true, _) => {
                    tracing::error!("Xwayland takes no clients, so it is ended with all X11 apps");
                    state.end_x11();
                }
            }
        };
        self.in_real_time(LOOK, look);
    }

    /// Xwayland is another process, whose time is not that of a test.
    fn in_real_time(&self, wait: Duration, then: impl FnOnce(&mut Self) + 'static) {
        let mut then = Some(then);
        let timer = self.handle.insert_source(Timer::from_duration(wait), move |_, (), state| {
            if let Some(then) = then.take() {
                then(state);
            }
            TimeoutAction::Drop
        });
        if let Err(error) = timer {
            tracing::error!(%error, "nobody looks after Xwayland");
        }
    }

    #[allow(clippy::disallowed_methods, reason = "it is called where the process has the system's pages")]
    fn start_xwayland(&mut self) -> io::Result<()> {
        let display = self.x11.display.as_ref().ok_or_else(|| io::Error::other("there is no display"))?;
        let none: [(&str, &str); 0] = [];
        let (xwayland, client) = process::as_the_system_has_it(|| {
            XWayland::spawn_with_sockets(
                &self.display,
                display.number(),
                &display.sockets(),
                none,
                ["-terminate", LINGERS],
                Stdio::null(),
                Stdio::null(),
                |_| (),
            )
        })?;
        let process = client.get_data::<XWaylandClientData>().and_then(XWaylandClientData::pidfd);
        let process = process.ok_or_else(|| io::Error::other("the kernel does not hand out its process"))?;
        let process = process.try_clone_to_owned()?;
        let failed = |error: &dyn std::fmt::Display| io::Error::other(error.to_string());
        self.x11.starts += 1;
        let number = self.x11.starts;
        let is_it = move |state: &Self| state.x11.server.as_ref().is_some_and(|server| server.number == number);
        let end = Generic::new(process.try_clone()?, Interest::READ, Mode::Level);
        let ended = move |state: &mut Self| {
            if is_it(state) {
                state.end_x11();
            }
        };
        let watched = self.handle.insert_source(end, move |_, _, state| {
            ended(state);
            Ok(PostAction::Remove)
        });
        watched.map_err(|error| failed(&error))?;
        let source = self.handle.insert_source(xwayland, move |event, (), state| match event {
            XWaylandEvent::Ready { x11_socket, .. } if is_it(state) => state.xwayland_is_ready(x11_socket),
            XWaylandEvent::Ready { .. } => {}
            XWaylandEvent::Error => ended(state),
        });
        let source = source.map_err(|error| failed(&error))?;
        let watch = Watch::new(process.try_clone()?).inspect_err(|_| self.handle.remove(source))?;
        self.x11.server = Some(Server { number, process, client, watch, source, manager: None });
        self.in_real_time(STARTS, move |state| {
            if state.x11.server.as_ref().is_some_and(|server| server.number == number && server.manager.is_none()) {
                tracing::error!("Xwayland was not ready after {STARTS:?}");
                state.end_x11();
            }
        });
        Ok(())
    }

    fn xwayland_is_ready(&mut self, socket: UnixStream) {
        let started = self.in_x11(|state| {
            let client = state.x11.server.as_ref().ok_or("it has ended")?.client.clone();
            let manager = Manager::new(X11Wm::start_wm(state.handle(), &state.display, socket, client)?)?;
            if let Some(server) = &mut state.x11.server {
                server.manager = Some(manager);
            }
            Ok::<_, Box<dyn std::error::Error>>(())
        });
        match started {
            Some(Ok(())) => {
                self.listen_for_x11(true);
                self.tell_x11_screen();
            }
            Some(Err(error)) => {
                tracing::error!(%error, "Xwayland has no window manager, so it is ended");
                self.end_x11();
            }
            None => {}
        }
    }

    /// Does something that touches the window manager or a window of it. None when that panicked, and then the X11 apps are
    /// gone once the outermost of these calls is over.
    ///
    /// The inner ones stop a panic as well, so that a change to the layout which came through here and goes on through here is
    /// made to its end.
    pub(crate) fn in_x11<T>(&mut self, work: impl FnOnce(&mut Self) -> T) -> Option<T> {
        let outermost = self.x11.depth == 0;
        if outermost && let Some(server) = &self.x11.server {
            server.watch.begin();
        }
        self.x11.depth += 1;
        let done = catch_unwind(AssertUnwindSafe(|| work(self)));
        self.x11.depth -= 1;
        if done.is_err() {
            tracing::error!("the window manager for X11 panicked, so Xwayland is ended with all X11 apps");
            self.x11.lost = true;
        }
        if outermost {
            if let Some(server) = &self.x11.server {
                server.watch.end();
            }
            if self.x11.lost {
                self.end_x11();
            }
        }
        done.ok()
    }

    /// Ends Xwayland if it runs, and lets go of all that is of it.
    fn end_x11(&mut self) {
        let server = self.x11.server.take();
        let was_ready = server.as_ref().is_some_and(|server| server.manager.is_some());
        if let Some(Server { process, source, manager, .. }) = server {
            // It may have ended by itself.
            let _ = pidfd_send_signal(&process, Signal::KILL);
            // Its client goes with this, which must not be in the middle of one of its requests.
            self.handle.insert_idle(move |state| state.handle.remove(source));
            // A lock that was held at a panic is poisoned, and it is taken once more here.
            if catch_unwind(AssertUnwindSafe(|| drop(manager))).is_err() {
                tracing::debug!("the window manager for X11 panicked once more when it was dropped");
            }
        }
        self.x11.lost = false;
        for id in self.xdg.x11_windows() {
            self.remove_x11_window(id);
        }
        if !was_ready {
            // They would start it again and again.
            self.refuse_x11_clients();
        }
        self.listen_for_x11(true);
    }

    /// Hangs up on the clients that wait.
    fn refuse_x11_clients(&self) {
        let Some(display) = &self.x11.display else { return };
        while is_awaited(display) {
            for socket in display.sockets() {
                let ready = &mut [PollFd::new(&socket, PollFlags::IN)];
                if poll(ready, Some(&Timespec { tv_sec: 0, tv_nsec: 0 })).is_ok_and(|ready| ready > 0)
                    && let Err(error) = accept(socket)
                {
                    return tracing::error!(%error, "an X11 client could not be refused");
                }
            }
        }
    }
}
