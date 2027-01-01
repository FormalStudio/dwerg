use std::{
    ffi::OsString,
    os::{
        fd::{AsFd as _, OwnedFd},
        unix::net::UnixStream,
    },
    path::PathBuf,
    sync::{Arc, Mutex, atomic::AtomicBool},
    time::Duration,
};

use dwerg_scene::Scene;
use dwerg_settings::{Settings, Watch};
use smithay::{
    reexports::{
        calloop::{EventLoop, Interest, LoopHandle, LoopSignal, Mode, PostAction, generic::Generic},
        wayland_server::{
            Client, DataInit, Dispatch, Display, DisplayHandle, GlobalDispatch, New, Resource,
            backend::{ClientData, ClientId, DisconnectReason},
        },
    },
    wayland::{Dispatch2, GlobalDispatch2, compositor::CompositorClientState, socket::ListeningSocketSource},
};

use crate::{
    access::{self, Access, Kind, X11Games},
    backend::{Backend, BackendError},
    bar::Hiding,
    bus::{Bus, Buses, Teller},
    color::Colours,
    desktop::DesktopState,
    drag::Drags,
    fifo::Fifo,
    frame::{Frames, Log},
    frames::Framing,
    idle::Idle,
    input::Input,
    layers::Layers,
    lock::{LidSwitch, Lock, Night, displays_of_last},
    output::Outputs,
    process,
    protocols::Protocols,
    ready::Ready,
    restore::Restore,
    seat::Seats,
    settings,
    shell::Shell,
    shell_process::ShellProcess,
    strip::Strips,
    surface::Surfaces,
    sync::Sync,
    time::{ClockKind, Timers},
    wm::Wm,
    x11::X11,
    xdg::Xdg,
};

/// Why the compositor could not start, or had to stop.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The backend.
    #[error(transparent)]
    Backend(#[from] BackendError),
    /// The Wayland socket.
    #[error("no Wayland socket: {0}")]
    Socket(String),
    /// Everything else the system refused.
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// The event loop.
    #[error("the event loop: {0}")]
    Loop(String),
    /// A login screen that no program shows would let nobody in.
    #[error("the program of the login screen is not there")]
    Greeter,
    /// Nobody could see it.
    #[error("the displays were not given to it")]
    Unseen,
    /// The program of the login screen cannot show it.
    #[error("the program of the login screen ends each time")]
    NoGreeter,
}

/// How the compositor starts.
#[derive(Debug, Default)]
pub struct Options {
    /// The name of the Wayland socket in `XDG_RUNTIME_DIR`, or none for the next free one.
    pub socket: Option<String>,
    /// Where the time comes from.
    pub clock: ClockKind,
    /// The shell's program and its arguments, or empty for none.
    pub shell: Vec<OsString>,
    /// The program that shows the lock and can end it, with its arguments. Without one the session is never locked.
    pub lock: Vec<OsString>,
    /// Whether this is the login screen: locked from the start, with `lock` in front of it. There is no session behind it, so no
    /// app can connect, and the compositor ends once `lock` has let somebody in.
    pub greeter: bool,
    /// Whether to draw the pointer. A backend in a window of another compositor has that one's.
    pub pointer: bool,
    /// Where the installed wallpapers are. None for a plain background.
    pub backgrounds: Option<PathBuf>,
    /// A picture to use in their place while the settings name none.
    pub wallpaper: Option<PathBuf>,
    /// The user's settings file, which is followed, or none for the defaults.
    pub settings: Option<PathBuf>,
    /// Where what is in effect is kept, for a start at which that file has a mistake.
    pub kept: Option<PathBuf>,
    /// Where wallpapers are kept as large as a display, or none to make them each time.
    pub wallpapers: Option<PathBuf>,
    /// Where the curtain listens, which keeps what the login screen shows of a user. None to neither tell nor ask it.
    pub curtain: Option<PathBuf>,
    /// Where the windows of the session are kept for the next one, or none to keep them nowhere.
    pub session: Option<PathBuf>,
    /// The path of the test control socket.
    #[cfg(feature = "test-control")]
    pub control: Option<PathBuf>,
}

/// How many bytes are kept for a client that does not read. One that has more to read is ended, and what fills its socket
/// can be another one's doing: a clipboard, or the title of a window.
pub(crate) const MOST_UNREAD: usize = 1 << 20;

/// What the compositor keeps for each client.
pub(crate) struct ClientState {
    pub compositor: CompositorClientState,
    pub kind: Kind,
    /// It has had a window.
    pub had_window: AtomicBool,
    /// Our end of its connection, to ask the kernel about, until it goes.
    pub socket: Mutex<Option<OwnedFd>>,
    /// Its process, which keeps its number for us. None for the shell and the lock.
    pub process: Option<OwnedFd>,
}

impl ClientData for ClientState {
    fn initialized(&self, _: ClientId) {}

    fn disconnected(&self, client: ClientId, reason: DisconnectReason) {
        if let DisconnectReason::ProtocolError(error) = reason {
            tracing::warn!(?client, kind = ?self.kind, %error, "a client was disconnected");
        }
        // It hears that it was disconnected when the last end is closed.
        if let Ok(mut socket) = self.socket.lock() {
            socket.take();
        }
    }
}

/// Everything the compositor knows. One field for each module; what a module keeps is private to its directory, and other
/// modules use the methods it adds to this type.
pub struct State {
    pub(crate) display: DisplayHandle,
    pub(crate) handle: LoopHandle<'static, State>,
    pub(crate) signal: LoopSignal,
    pub(crate) backend: Box<dyn Backend>,
    /// The settings in use. Never changed in place: `State::set_settings` swaps the whole value.
    pub settings: Arc<Settings>,
    pub(crate) timers: Timers,
    pub(crate) frames: Frames,
    pub(crate) game_panel: crate::game_panel::Panel,
    pub(crate) scene: Scene,
    pub(crate) access: Access,
    pub(crate) x11_games: X11Games,
    pub(crate) surfaces: Surfaces,
    pub(crate) sync: Sync,
    pub(crate) fifo: Fifo,
    pub(crate) layers: Layers,
    pub(crate) outputs: Outputs,
    pub(crate) xdg: Xdg,
    pub(crate) x11: X11,
    pub(crate) framing: Framing,
    pub(crate) shell: Shell,
    pub(crate) bar: Hiding,
    pub(crate) shell_process: ShellProcess,
    pub(crate) lock: Lock,
    /// The sleep that has begun and is not over.
    pub(crate) sleep: Option<Night>,
    pub(crate) lid: LidSwitch,
    pub(crate) idle: Idle,
    pub(crate) buses: Buses,
    pub(crate) colours: Colours,
    pub(crate) seats: Seats,
    pub(crate) input: Input,
    pub(crate) desktop: DesktopState,
    pub(crate) drag: Drags,
    pub(crate) preview: crate::preview::Preview,
    pub(crate) wm: Wm,
    pub(crate) strips: Strips,
    pub(crate) protocols: Protocols,
    pub(crate) private: crate::private::Private,
    pub(crate) ready: Ready,
    pub(crate) restore: Restore,
    pub(crate) a11y: crate::a11y::A11y,
    pub(crate) memory: crate::memory::Memory,
}

impl State {
    /// The backend, as the type its own crate gave it.
    pub fn backend<B: Backend>(&mut self) -> Option<&mut B> {
        let backend: &mut dyn std::any::Any = self.backend.as_mut();
        backend.downcast_mut()
    }

    /// The event loop, for sources of a module's own. Timers go through [`State::after`] instead.
    pub fn handle(&self) -> LoopHandle<'static, Self> {
        self.handle.clone()
    }

    /// Takes a connection of a client whose kind is known.
    pub fn insert_client(&mut self, stream: UnixStream, kind: Kind) {
        // What the compositor starts has one of a pair of sockets, whose other end is the compositor's own by its credentials.
        let is_ours = matches!(kind, Kind::Shell | Kind::Lock);
        let socket = Mutex::new(stream.as_fd().try_clone_to_owned().ok());
        let data = Arc::new(ClientState {
            compositor: CompositorClientState::default(),
            kind,
            had_window: AtomicBool::new(false),
            socket,
            process: if is_ours { None } else { access::process(&stream) },
        });
        match self.display.insert_client(stream, data.clone()) {
            Ok(client) if data.kind == Kind::Lock => self.lock_connected(client.id()),
            Ok(client) => self.remember_client(client.id(), &data.kind),
            Err(error) => tracing::warn!(%error, "a client could not be added"),
        }
    }

    /// Puts other settings in place of the ones in use. A module that keeps something it made from them hears of it
    /// here.
    pub fn set_settings(&mut self, settings: Settings) {
        let themes = |settings: &Settings| (settings.appearance.cursor.clone(), settings.appearance.cursor_size);
        let same_theme = themes(&settings) == themes(&self.settings);
        let before = std::mem::replace(&mut self.settings, Arc::new(settings));
        if before.tiling.plugin != self.settings.tiling.plugin {
            self.reset_layout_provider();
        }
        self.grant();
        self.window_rules_changed();
        self.input_changed(Some(&before));
        if !same_theme {
            self.cursor_theme_changed();
        }
        self.share_lid();
        self.show_wallpaper();
        self.look_changed();
        self.blur_changed();
        self.look_at_idle();
        self.needs_changed();
        self.show_backdrops();
        self.rules_changed();
        if before.session != self.settings.session {
            self.restore_setting_changed();
        }
        if before.apps != self.settings.apps {
            self.reconsider_title_bars();
            self.apps_changed();
        }
        if before.display != self.settings.display {
            self.settings_said_displays(&before.display);
        }
        self.look_at_colours();
        self.a11y_changed(&before);
        self.frames_changed();
        if before.motion.reduced != self.settings.motion.reduced || before.workspaces != self.settings.workspaces {
            // What is on its way or under a hand is at its place then.
            self.arrange();
        }
        if before.bar.edge != self.settings.bar.edge || before.bar.hide != self.settings.bar.hide {
            self.bar_changed();
        }
        self.follow_bars();
        self.redraw_all();
    }

    /// Ends the event loop after this turn.
    pub fn stop(&self) {
        self.signal.stop();
    }
}

impl<I: Resource, Data: Dispatch2<I, Self>> Dispatch<I, Data> for State {
    fn request(
        state: &mut Self,
        client: &Client,
        object: &I,
        request: I::Request,
        data: &Data,
        display: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        state.client_said(client);
        if state.x11.is_server(&client.id()) {
            // What the window manager does with a surface is done in the middle of these.
            state.in_x11(|state| {
                data.request(state, client, object, request, display, init);
                #[cfg(feature = "test-control")]
                #[expect(clippy::panic, reason = "it is planted")]
                if std::mem::take(&mut state.x11.breaks) {
                    panic!("planted by a test");
                }
            });
        } else {
            data.request(state, client, object, request, display, init);
        }
    }

    fn destroyed(state: &mut Self, client: ClientId, object: &I, data: &Data) {
        if state.x11.is_server(&client) {
            state.in_x11(|state| data.destroyed(state, client, object));
        } else {
            data.destroyed(state, client, object);
        }
    }
}

impl<I: Resource, Data: GlobalDispatch2<I, Self>> GlobalDispatch<I, Data> for State {
    fn bind(
        state: &mut Self,
        display: &DisplayHandle,
        client: &Client,
        object: New<I>,
        data: &Data,
        init: &mut DataInit<'_, Self>,
    ) {
        data.bind(state, display, client, object, init);
    }

    fn can_view(client: Client, data: &Data) -> bool {
        data.can_view(&client)
    }
}

/// The compositor with its event loop. The binary runs it; a test or wlcs can turn it by hand.
pub struct Compositor {
    event_loop: EventLoop<'static, State>,
    state: State,
    socket: String,
    _settings: Option<Watch>,
}

impl Compositor {
    /// Sets everything up, opens the Wayland socket and starts the shell. `backend` gets a handle of the event loop for
    /// sources of its own.
    pub fn new(
        options: Options,
        backend: impl FnOnce(&LoopHandle<'static, State>) -> Result<Box<dyn Backend>, BackendError>,
    ) -> Result<Self, Error> {
        process::use_small_pages()?;
        if let Err(error) = crate::memory::give_large_pieces_back() {
            tracing::warn!(%error, "freed pictures stay in this process");
        }
        if options.greeter {
            // greetd ends the process that started this one when it does not go by itself.
            process::end_with_parent()?;
        }
        let failed = |error: &dyn std::fmt::Display| Error::Loop(error.to_string());
        let event_loop = EventLoop::<State>::try_new().map_err(|e| failed(&e))?;
        let handle = event_loop.handle();
        let display = Display::<State>::new().map_err(|e| failed(&e))?;
        let dh = display.handle();
        dh.set_default_max_buffer_size(MOST_UNREAD);

        let name = if options.greeter {
            String::new()
        } else {
            let socket = match &options.socket {
                Some(name) => ListeningSocketSource::with_name(name),
                None => ListeningSocketSource::new_auto(),
            }
            .map_err(|e| Error::Socket(e.to_string()))?;
            let name = socket.socket_name().to_string_lossy().into_owned();
            let meet = |stream, (): &mut (), state: &mut State| {
                let program = state.access.recognise(&stream);
                state.insert_client(stream, Kind::App(program));
            };
            handle.insert_source(socket, meet).map_err(|e| failed(&e))?;
            name
        };
        handle
            .insert_source(Generic::new(display, Interest::READ, Mode::Level), |_, display, state| {
                // SAFETY: the display is not dropped while the source holds it.
                unsafe { display.get_mut().dispatch_clients(state)? };
                Ok(PostAction::Continue)
            })
            .map_err(|e| failed(&e))?;

        let backend = backend(&handle)?;
        let access = Access::new(&dh);
        let (settings, watch) = match &options.settings {
            Some(file) => settings::follow(file, options.kept, &handle).map_err(|e| failed(&e))?,
            None if options.greeter => (displays_of_last(options.curtain.as_deref()), Default::default()),
            None => Default::default(),
        };
        let settings = Arc::new(settings);
        let mut scene = Scene::new();
        let desktop = DesktopState::new(&mut scene);
        let mut state = State {
            settings: settings.clone(),
            timers: Timers::new(options.clock, handle.clone()),
            frames: Frames::default(),
            game_panel: crate::game_panel::Panel::default(),
            x11_games: X11Games::default(),
            scene,
            surfaces: Surfaces::new(&dh),
            sync: Sync::default(),
            fifo: Fifo::new(&dh),
            layers: Layers::new(&dh, &access),
            outputs: Outputs::new(&dh),
            xdg: Xdg::new(&dh),
            x11: X11::new(&dh),
            framing: Framing::default(),
            shell: Shell::new(&dh, &access),
            bar: Hiding::default(),
            shell_process: ShellProcess::default(),
            lock: Lock::default(),
            sleep: None,
            lid: LidSwitch::default(),
            idle: Idle::new(&dh),
            buses: Buses::default(),
            colours: Colours::default(),
            seats: Seats::new(&dh, options.pointer, &access),
            input: Input::new(&dh, &access),
            desktop,
            drag: Drags::new(&dh),
            preview: crate::preview::Preview::new(&dh),
            wm: Wm::default(),
            strips: Strips::default(),
            private: crate::private::Private::new(&handle)?,
            protocols: Protocols::new(&dh, &access, &settings),
            restore: Restore::new(&dh, &access),
            access,
            ready: Ready::of_this_unit(),
            a11y: crate::a11y::A11y::default(),
            memory: crate::memory::Memory::default(),
            backend,
            signal: event_loop.get_signal(),
            handle,
            display: dh,
        };
        state.recall(options.session);
        state.rules_changed();
        state.backend.set_displays(&settings.display);
        state.grant();
        state.window_rules_changed();
        state.input_changed(None);
        state.keep_wallpapers(options.wallpapers, options.backgrounds, options.curtain.clone());
        state.set_wallpaper(options.wallpaper);
        // The clock did not begin with the session, and every wait would be over already.
        state.touched();
        state.set_outputs(state.backend.outputs());
        if state.settings.overview.at_login && !options.greeter && !state.ready.at_login() {
            state.begin_in_overview();
        }
        #[cfg(feature = "test-control")]
        if let Some(path) = &options.control {
            state.open_control(path)?;
        }
        state.set_lock_program(options.lock);
        // GPUI draws nothing without a name, also for one that has its connection already.
        state.set_lock_display(if options.greeter { "none" } else { &name });
        if options.greeter {
            state.greet()?;
        } else {
            state.open_x11();
        }
        state.come(options.curtain)?;
        state.start_shell(&options.shell, &name)?;
        state.be_ready_soon();
        state.give_memory_back_soon();
        Ok(Self { event_loop, state, socket: name, _settings: watch })
    }

    /// Has the compositor listen to a bus and tell it things. `bus` gets the end that brings it what the bus says.
    pub fn connect_bus(&mut self, bus: impl FnOnce(Teller) -> std::io::Result<Box<dyn Bus>>) -> Result<(), Error> {
        self.state.connect_bus(bus)
    }

    /// The name of the Wayland socket, which the login screen does not have.
    pub fn socket(&self) -> &str {
        &self.socket
    }

    /// Everything the compositor knows.
    pub fn state(&mut self) -> &mut State {
        &mut self.state
    }

    /// Waits for something to happen, at most this long, does it and tells the clients.
    pub fn dispatch(&mut self, wait: Option<Duration>) -> Result<(), Error> {
        self.event_loop.dispatch(wait, &mut self.state).map_err(|e| Error::Loop(e.to_string()))?;
        self.state.flush();
        Ok(())
    }

    /// Runs until [`State::stop`].
    pub fn run(mut self) -> Result<(), Error> {
        // The loop forgets that it was stopped before it began.
        if let Some(error) = self.state.failure() {
            return Err(error);
        }
        self.state.flush();
        let ended = self.event_loop.run(None, &mut self.state, State::flush);
        if !self.state.picture_stays() {
            self.state.backend.end();
        }
        ended.map_err(|e| Error::Loop(e.to_string()))?;
        self.state.failure().map_or(Ok(()), Err)
    }
}

impl State {
    /// The end of a turn of the event loop.
    fn flush(&mut self) {
        self.frames.log.iter_mut().for_each(Log::turn_ends);
        self.look_at_hands();
        self.follow_hiding();
        self.look_at_drag();
        self.look_below_pointer();
        self.look_at_questions();
        self.look_at_captures();
        self.ask_layout_provider();
        self.look_at_inhibitors();
        self.look_at_methods();
        self.place_input_panel();
        self.place_method_popups();
        self.tell_names();
        self.tell_lists();
        self.tell_apps();
        self.tell_needs();
        self.tell_x11_screen();
        self.tell_x11_runs();
        self.outputs.are_told();
        if let Err(error) = self.display.flush_clients() {
            tracing::warn!(%error, "clients could not be told");
        }
    }
}
