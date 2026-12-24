//! Which client may see which global (`docs/ARCHITECTURE.md`, "Who may use it"). A global a client may not use is not
//! announced to it, so nothing tells it that the global exists.

mod game;
mod peer;
mod windows;

use std::{
    collections::BTreeMap,
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock, PoisonError, RwLock},
    time::Duration,
};

#[cfg(feature = "test-control")]
use dwerg_protocol::test::dwerg_test_privileged_v1::{self, DwergTestPrivilegedV1};
use smithay::{
    reexports::{
        calloop::ping::make_ping,
        wayland_server::{Client, DisplayHandle},
    },
    wayland::{
        content_type::ContentTypeState,
        security_context::{
            SecurityContext, SecurityContextHandler, SecurityContextListenerSource, SecurityContextState,
        },
    },
};

use crate::{State, TimerId, state::ClientState};

/// How long a connection waits until it is known whether its program is a game.
const GUESSING: Duration = Duration::from_millis(50);

/// Who is at the other end of a connection. Settled when it is made, and never changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The shell, on the socket it was started with.
    Shell,
    /// The lock, on the socket it was started with.
    Lock,
    /// A program of the user's session.
    App(Program),
    /// A program that a sandbox speaks for.
    Sandboxed {
        /// The sandbox, `org.flatpak`.
        engine: Option<String>,
        /// The app, as the sandbox names it.
        app_id: Option<String>,
    },
}

/// What is known of a program that connected by itself, read through a pidfd of the peer. What cannot be read is none, and
/// then the program is not a known one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Program {
    /// The file behind `/proc/<pid>/exe`, when it is the portal's or one the user had allowed by then, and only root can write
    /// to it and to the folders above, or it is in the user's home.
    pub executable: Option<PathBuf>,
    /// The systemd unit from its cgroup. Any program of the user can start one under a name that is free, so it tells
    /// something only together with the file.
    pub unit: Option<String>,
    /// Whether Steam or Wine started it, by its own account. Known before the client is offered anything, or empty when
    /// the answer took too long.
    pub game: Arc<OnceLock<bool>>,
}

/// A global that not every client sees.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Restricted {
    /// `dwerg_shell_v1`.
    Role,
    /// `ext-image-copy-capture-v1` and `wlr-screencopy`.
    ScreenCapture,
    /// `input-method-v2`.
    InputMethod,
    /// `virtual-keyboard-v1`.
    VirtualKeyboard,
    /// `ext-data-control-v1`.
    DataControl,
    /// `ext-foreign-toplevel-list-v1`, and all windows in wlr's.
    ForeignToplevel,
    /// `security-context-v1`, with which a sandbox marks what it starts.
    SecurityContext,
    /// `wlr-layer-shell-v1` and the short list of windows: every app, and a sandboxed one after the user has allowed it.
    LayerShell,
}

/// What the user has allowed in the settings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Grants {
    /// Programs that see the five privileged globals, by the full path of their file.
    pub programs: Vec<PathBuf>,
    /// Sandboxed apps that see layer-shell, by app id.
    pub overlays: Vec<String>,
}

/// The portal: the file it is installed as, and its unit.
const PORTAL: (&str, &str) = ("/usr/lib/xdg-desktop-portal-dwerg", "xdg-desktop-portal-dwerg.service");

impl Program {
    fn is_portal(&self) -> bool {
        self.executable.as_deref() == Some(Path::new(PORTAL.0)) && self.unit.as_deref() == Some(PORTAL.1)
    }
}

/// The rule: whether a client of this kind sees the global.
pub fn allows(kind: &Kind, global: Restricted, grants: &Grants) -> bool {
    match (kind, global) {
        (Kind::Shell | Kind::Lock, Restricted::Role) => true,
        (_, Restricted::Role) => false,
        (Kind::Shell, _) => true,
        (Kind::Lock, _) => false,
        (Kind::App(_), Restricted::LayerShell | Restricted::SecurityContext) => true,
        (Kind::App(program), _) => {
            program.is_portal() || program.executable.as_ref().is_some_and(|path| grants.programs.contains(path))
        }
        (Kind::Sandboxed { app_id, .. }, Restricted::LayerShell) => {
            app_id.as_ref().is_some_and(|id| grants.overlays.contains(id))
        }
        (Kind::Sandboxed { .. }, _) => false,
    }
}

struct Guest {
    stream: UnixStream,
    program: Program,
    timer: TimerId,
}

/// What the filters of all globals ask.
pub struct Access {
    grants: Arc<RwLock<Grants>>,
    /// The user's folder, where programs are allowed that others than root can write to.
    home: Option<PathBuf>,
    lists: windows::Lists,
    /// Connections that are not clients yet, by number.
    guests: BTreeMap<u64, Guest>,
    last_guest: u64,
    _security_context: SecurityContextState,
    _content_type: ContentTypeState,
}

impl Access {
    pub(crate) fn new(display: &DisplayHandle) -> Self {
        let grants = Arc::<RwLock<Grants>>::default();
        let filter = filter(&grants, Restricted::SecurityContext);
        let access = Self {
            _security_context: SecurityContextState::new::<State, _>(display, filter),
            _content_type: ContentTypeState::new::<State>(display),
            home: peer::home(),
            lists: windows::Lists::default(),
            guests: BTreeMap::new(),
            last_guest: 0,
            grants,
        };
        windows::offer(display, &access);
        #[cfg(feature = "test-control")]
        display.create_global::<State, DwergTestPrivilegedV1, _>(
            1,
            TestGlobal(Box::new(access.filter(Restricted::ScreenCapture))),
        );
        access
    }

    /// The filter to make a global with.
    pub fn filter(&self, global: Restricted) -> impl Fn(&Client) -> bool + Send + Sync + 'static {
        filter(&self.grants, global)
    }

    /// Who is at the other end of a connection to the public socket.
    fn recognise(&self, stream: &UnixStream, answered: peer::Answered) -> Program {
        let grants = self.grants.read().unwrap_or_else(PoisonError::into_inner);
        let known = |path: &Path| path == Path::new(PORTAL.0) || grants.programs.iter().any(|program| program == path);
        peer::recognise(stream, self.home.as_deref(), known, answered)
    }

    /// Takes what the settings say. For globals a client has seen already it changes nothing.
    pub fn set_grants(&self, mut grants: Grants) {
        // `/proc` names the file itself, and the settings may name a link to it.
        for program in &mut grants.programs {
            if let Ok(file) = program.canonicalize() {
                *program = file;
            }
        }
        *self.grants.write().unwrap_or_else(PoisonError::into_inner) = grants;
    }
}

fn filter(grants: &Arc<RwLock<Grants>>, global: Restricted) -> impl Fn(&Client) -> bool + Send + Sync + 'static {
    let grants = grants.clone();
    move |client| {
        let grants = grants.read().unwrap_or_else(PoisonError::into_inner);
        client.get_data::<ClientState>().is_some_and(|data| allows(&data.kind, global, &grants))
    }
}

impl State {
    /// Has the next programs that connect not answer whether they are games.
    #[cfg(feature = "test-control")]
    pub(crate) fn set_silent(&self, programs: usize) {
        peer::SILENT.store(programs, std::sync::atomic::Ordering::Relaxed);
    }

    /// Takes a connection to the public socket. What a client is offered can depend on whether it is a game, and it is
    /// offered that once, so it becomes a client when that is known.
    pub(crate) fn meet(&mut self, stream: UnixStream) {
        self.access.last_guest += 1;
        let number = self.access.last_guest;
        let listening = make_ping().map_err(|error| error.to_string()).and_then(|(ping, source)| {
            let admit = move |(), _: &mut (), state: &mut Self| state.admit(number);
            self.handle.insert_source(source, admit).map(|_| ping).map_err(|error| error.to_string())
        });
        let ping = match listening {
            Ok(ping) => ping,
            Err(error) => return tracing::warn!(%error, "a client could not be added"),
        };
        let program = self.access.recognise(&stream, peer::Answered(ping));
        let timer = self.after(GUESSING, move |state| state.admit(number));
        self.access.guests.insert(number, Guest { stream, program, timer });
    }

    fn admit(&mut self, number: u64) {
        let Some(Guest { stream, program, timer }) = self.access.guests.remove(&number) else { return };
        self.cancel(timer);
        self.insert_client(stream, Kind::App(program));
    }
}

impl SecurityContextHandler for State {
    fn context_created(&mut self, source: SecurityContextListenerSource, context: SecurityContext) {
        let kind = Kind::Sandboxed { engine: context.sandbox_engine, app_id: context.app_id };
        let inserted = self.handle.insert_source(source, move |stream, _, state| {
            state.insert_client(stream, kind.clone());
        });
        if let Err(error) = inserted {
            tracing::warn!(%error, "a sandbox's socket could not be listened on");
        }
    }
}

/// Privileged like the five, so the filter can be tested before any of those exists.
#[cfg(feature = "test-control")]
struct TestGlobal(Box<dyn Fn(&Client) -> bool + Send + Sync>);

#[cfg(feature = "test-control")]
mod test_global {
    use smithay::{
        reexports::wayland_server::{DataInit, New},
        wayland::{Dispatch2, GlobalDispatch2},
    };

    use super::{Client, DisplayHandle, DwergTestPrivilegedV1, State, TestGlobal, dwerg_test_privileged_v1};

    impl GlobalDispatch2<DwergTestPrivilegedV1, State> for TestGlobal {
        fn bind(
            &self,
            _: &mut State,
            _: &DisplayHandle,
            _: &Client,
            resource: New<DwergTestPrivilegedV1>,
            init: &mut DataInit<'_, State>,
        ) {
            init.init(resource, TestObject);
        }

        fn can_view(&self, client: &Client) -> bool {
            (self.0)(client)
        }
    }

    struct TestObject;

    impl Dispatch2<DwergTestPrivilegedV1, State> for TestObject {
        fn request(
            &self,
            _: &mut State,
            _: &Client,
            _: &DwergTestPrivilegedV1,
            _: dwerg_test_privileged_v1::Request,
            _: &DisplayHandle,
            _: &mut DataInit<'_, State>,
        ) {
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PRIVILEGED: [Restricted; 5] = [
        Restricted::ScreenCapture,
        Restricted::InputMethod,
        Restricted::VirtualKeyboard,
        Restricted::DataControl,
        Restricted::ForeignToplevel,
    ];

    #[test]
    fn a_program_sees_the_five_only_when_its_file_is_allowed() {
        let grants = Grants { programs: vec!["/usr/bin/obs".into()], overlays: vec![] };
        let app = |path: Option<&str>| Kind::App(Program { executable: path.map(Into::into), ..Program::default() });
        for global in PRIVILEGED {
            assert!(allows(&Kind::Shell, global, &grants));
            assert!(allows(&app(Some("/usr/bin/obs")), global, &grants));
            assert!(!allows(&app(Some("/home/user/obs")), global, &grants));
            assert!(!allows(&app(None), global, &grants));
            assert!(!allows(&Kind::Lock, global, &grants));
        }
    }

    #[test]
    fn the_portal_is_its_file_in_its_unit() {
        let sees = |path: &str, unit: &str| {
            let program = Program { executable: Some(path.into()), unit: Some(unit.into()), ..Program::default() };
            PRIVILEGED.map(|global| allows(&Kind::App(program.clone()), global, &Grants::default()))
        };
        assert_eq!(sees(PORTAL.0, PORTAL.1), [true; 5]);
        assert_eq!(sees(PORTAL.0, "app-terminal.scope"), [false; 5]);
        assert_eq!(sees("/usr/bin/python3.14", PORTAL.1), [false; 5]);
    }

    #[test]
    fn a_sandboxed_app_gets_layer_shell_after_the_user_allowed_it_and_nothing_else() {
        let grants = Grants { programs: vec![], overlays: vec!["com.discordapp.Discord".into()] };
        let app = |id: &str| Kind::Sandboxed { engine: Some("org.flatpak".into()), app_id: Some(id.into()) };
        assert!(allows(&app("com.discordapp.Discord"), Restricted::LayerShell, &grants));
        assert!(!allows(&app("org.other.App"), Restricted::LayerShell, &grants));
        for global in PRIVILEGED.into_iter().chain([Restricted::Role, Restricted::SecurityContext]) {
            assert!(!allows(&app("com.discordapp.Discord"), global, &grants));
        }
    }
}
