//! Which client may see which global (`docs/ARCHITECTURE.md`, "Who may use it"). A global a client may not use is not
//! announced to it, so nothing tells it that the global exists.

mod game;
mod peer;
mod question;
mod windows;

use std::{
    collections::BTreeSet,
    os::{fd::OwnedFd, unix::net::UnixStream},
    path::{Path, PathBuf},
    sync::{Arc, PoisonError, RwLock},
};

#[cfg(feature = "test-control")]
use dwerg_protocol::test::dwerg_test_privileged_v1::{self, DwergTestPrivilegedV1};
use smithay::{
    reexports::wayland_server::{Client, DisplayHandle},
    wayland::{
        content_type::ContentTypeState,
        security_context::{
            SecurityContext, SecurityContextHandler, SecurityContextListenerSource, SecurityContextState,
        },
        shell::wlr_layer::WlrLayerShellState,
    },
};

pub(crate) use game::X11Games;
pub(crate) use question::{About, Who};

use crate::{State, state::ClientState};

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
        /// The program that made the sandbox.
        maker: Program,
    },
}

/// What is known of a program that connected by itself, read through a pidfd of the peer. What cannot be read is none, and
/// then the program is not a known one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Program {
    /// The file behind `/proc/<pid>/exe`, when it is the portal's, the Settings app's or one the user had allowed by then, and
    /// only root can write to it and to the folders above, or it is in the user's home.
    pub executable: Option<PathBuf>,
    /// The systemd unit from its cgroup. Any program of the user can start one under a name that is free, so it tells
    /// something only together with the file.
    pub unit: Option<String>,
    /// Whether its file is Wine's or in a library of Steam's, or that of the program it emulates.
    pub game: bool,
}

/// A global that not every client sees.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Restricted {
    /// `dwerg_shell_v1`.
    Role,
    /// `wlr-screencopy`, and the sources of all displays and windows for `ext-image-copy-capture-v1`.
    ScreenCapture,
    /// `ext-image-copy-capture-v1` itself, which shows nothing without a source.
    Copies,
    /// No global: pictures of the lock, for who sees those of the screen already.
    LockCapture,
    /// `dwerg_share_v1`, which gives the portal the sources that the user has chosen.
    Share,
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
    /// `xx-hotkey-v1`: every app.
    Hotkeys,
    /// `wlr-output-management-v1`: every app outside a sandbox, since those can write the same into the user's file.
    Displays,
}

/// What the user has allowed in the settings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Grants {
    /// Programs that see the five privileged globals, by the full path of their file.
    pub programs: Vec<PathBuf>,
    /// Those of them that are given pictures of the lock as well.
    pub at_lock: Vec<PathBuf>,
    /// Sandboxed apps that see layer-shell, by app id.
    pub overlays: Vec<String>,
}

/// The portal: the file it is installed as, and its unit.
const PORTAL: (&str, &str) = ("/usr/lib/xdg-desktop-portal-dwerg", "xdg-desktop-portal-dwerg.service");

/// The Settings app, as it is installed.
const SETTINGS: &str = "/usr/bin/dwerg-settings";

impl Kind {
    /// The program that answers for what this one does. For an app in a sandbox it is the one that made that, or a program
    /// could be as many as it likes.
    pub(crate) fn program(&self) -> Option<&Program> {
        match self {
            Self::App(program) | Self::Sandboxed { maker: program, .. } => Some(program),
            Self::Shell | Self::Lock => None,
        }
    }
}

impl Grants {
    /// With the files that the paths lead to now: `/proc` names the file itself, and the settings may name a link of root's.
    fn followed(&self) -> Self {
        let files = |programs: &[PathBuf]| programs.iter().map(|program| peer::follow(program)).collect();
        Self { programs: files(&self.programs), at_lock: files(&self.at_lock), overlays: self.overlays.clone() }
    }

    fn has(programs: &[PathBuf], program: &Program) -> bool {
        program.executable.as_ref().is_some_and(|path| programs.contains(path))
    }
}

impl Kind {
    fn is_portal(&self) -> bool {
        matches!(self, Self::App(program) if program.is_portal())
    }

    /// The portal, for a test that is not at its path.
    #[cfg(any(test, feature = "test-control"))]
    pub(crate) fn portal() -> Self {
        let (executable, unit) = (Some(PORTAL.0.into()), Some(PORTAL.1.into()));
        Self::App(Program { executable, unit, ..Program::default() })
    }
}

impl Program {
    pub(crate) fn is_portal(&self) -> bool {
        self.executable.as_deref() == Some(Path::new(PORTAL.0)) && self.unit.as_deref() == Some(PORTAL.1)
    }

    /// Whether it is the Settings app. Another program that calls itself `org.dwerg.Settings` is not.
    fn is_settings(&self) -> bool {
        self.executable.as_deref() == Some(Path::new(SETTINGS))
    }
}

/// The rule: whether a client of this kind sees the global.
pub fn allows(kind: &Kind, global: Restricted, grants: &Grants) -> bool {
    match (kind, global) {
        (Kind::Shell | Kind::Lock, Restricted::Role) => true,
        (_, Restricted::Role) => false,
        (kind, Restricted::Share) => kind.is_portal(),
        (Kind::App(program), Restricted::LockCapture) => {
            Grants::has(&grants.programs, program) && Grants::has(&grants.at_lock, program)
        }
        (_, Restricted::LockCapture) => false,
        (Kind::Shell, _) => true,
        (Kind::Lock, _) => false,
        (
            Kind::App(_),
            Restricted::LayerShell | Restricted::SecurityContext | Restricted::Hotkeys | Restricted::Displays,
        ) => true,
        (Kind::App(program), _) => {
            (program.is_portal() && global != Restricted::ScreenCapture) || Grants::has(&grants.programs, program)
        }
        (Kind::Sandboxed { app_id, .. }, Restricted::LayerShell) => {
            app_id.as_ref().is_some_and(|id| grants.overlays.contains(id))
        }
        (Kind::Sandboxed { .. }, _) => global == Restricted::Hotkeys,
    }
}

/// The process at the other end of a connection.
pub(crate) fn process(stream: &UnixStream) -> Option<OwnedFd> {
    peer::pidfd(stream)
}

/// Whether a process is this one.
pub(crate) fn is_own(process: &OwnedFd) -> bool {
    peer::number(process) == Some(std::process::id() as i32)
}

/// What the filters of all globals ask.
pub struct Access {
    grants: Arc<RwLock<Grants>>,
    /// The same as the settings have it, with programs that are named by a link.
    named: Grants,
    /// The sandboxed apps that have globals of their own for overlays.
    offered: BTreeSet<String>,
    /// The user's folder, where programs are allowed that others than root can write to.
    home: Option<PathBuf>,
    lists: windows::Lists,
    questions: question::Questions,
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
            questions: question::Questions::default(),
            offered: BTreeSet::new(),
            grants,
            named: Grants::default(),
        };
        windows::offer(display, access.filter_unsandboxed());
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

    /// Whether a client of this kind is given pictures of the lock.
    pub(crate) fn sees_lock(&self, kind: &Kind) -> bool {
        allows(kind, Restricted::LockCapture, &self.grants.read().unwrap_or_else(PoisonError::into_inner))
    }

    /// Who is at the other end of a connection to the public socket.
    pub(crate) fn recognise(&self, stream: &UnixStream) -> Program {
        // An update puts another file behind a link, and the settings do not change with it.
        *self.grants.write().unwrap_or_else(PoisonError::into_inner) = self.named.followed();
        let grants = self.grants.read().unwrap_or_else(PoisonError::into_inner);
        let own = [PORTAL.0, SETTINGS].map(Path::new);
        let known = |path: &Path| own.contains(&path) || grants.programs.iter().any(|program| program == path);
        peer::recognise(stream, self.home.as_deref(), known)
    }

    /// The filter of layer-shell and the short list of windows for all but sandboxed apps. A client is not told when a
    /// filter begins to let it through, so each of those gets globals of its own at the moment it is allowed them.
    pub(crate) fn filter_unsandboxed(&self) -> impl Fn(&Client) -> bool + Send + Sync + 'static {
        let allowed = self.filter(Restricted::LayerShell);
        move |client| allowed(client) && sandboxed_as(client).is_none()
    }

    /// Takes what the user allows. For globals a client has seen already it changes nothing.
    pub fn set_grants(&mut self, display: &DisplayHandle, grants: Grants) {
        let new: Vec<_> = grants.overlays.iter().filter(|app| self.offered.insert((*app).clone())).cloned().collect();
        *self.grants.write().unwrap_or_else(PoisonError::into_inner) = grants.followed();
        self.named = grants;
        for app in new {
            let filter = || {
                let (allowed, app) = (self.filter(Restricted::LayerShell), app.clone());
                move |client: &Client| allowed(client) && sandboxed_as(client).as_ref() == Some(&app)
            };
            windows::offer(display, filter());
            WlrLayerShellState::new_with_filter::<State, _>(display, filter());
        }
    }
}

/// The app that a sandbox says this is.
fn app_of(kind: &Kind) -> Option<String> {
    match kind {
        Kind::Sandboxed { app_id, .. } => Some(app_id.clone().unwrap_or_default()),
        _ => None,
    }
}

fn sandboxed_as(client: &Client) -> Option<String> {
    app_of(&client.get_data::<ClientState>()?.kind)
}

fn filter(grants: &Arc<RwLock<Grants>>, global: Restricted) -> impl Fn(&Client) -> bool + Send + Sync + 'static {
    let grants = grants.clone();
    move |client| {
        let grants = grants.read().unwrap_or_else(PoisonError::into_inner);
        client.get_data::<ClientState>().is_some_and(|data| allows(&data.kind, global, &grants))
    }
}

impl SecurityContextHandler for State {
    fn context_created(&mut self, source: SecurityContextListenerSource, context: SecurityContext) {
        let data = self.display.backend_handle().get_client_data(context.creator_client_id).ok();
        let kind = data.as_ref().and_then(|data| data.downcast_ref::<ClientState>()).map(|data| &data.kind);
        let maker = kind.and_then(Kind::program).cloned().unwrap_or_default();
        let kind = Kind::Sandboxed { engine: context.sandbox_engine, app_id: context.app_id, maker };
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
        let grants = Grants { programs: vec!["/usr/bin/obs".into()], ..Grants::default() };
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
    fn the_lock_is_given_only_to_a_program_that_is_named_for_it_and_allowed() {
        let sees = |programs: &[&str], at_lock: &[&str]| {
            let paths = |of: &[&str]| of.iter().map(Into::into).collect();
            let grants = Grants { programs: paths(programs), at_lock: paths(at_lock), overlays: vec![] };
            let app = |path: &str| Kind::App(Program { executable: Some(path.into()), ..Program::default() });
            let kinds =
                [app("/usr/bin/obs"), app("/usr/bin/other"), app(PORTAL.0), Kind::portal(), Kind::Shell, Kind::Lock];
            kinds.map(|kind| allows(&kind, Restricted::LockCapture, &grants))
        };
        assert_eq!(sees(&["/usr/bin/obs"], &["/usr/bin/obs"]), [true, false, false, false, false, false]);
        assert_eq!(sees(&["/usr/bin/obs"], &[]), [false; 6], "the other list is not enough");
        assert_eq!(sees(&["/usr/bin/other"], &["/usr/bin/obs"]), [false; 6], "nor is this one");
    }

    #[test]
    fn the_portal_is_its_file_in_its_unit() {
        let sees = |path: &str, unit: &str| {
            let program = Program { executable: Some(path.into()), unit: Some(unit.into()), ..Program::default() };
            PRIVILEGED.map(|global| allows(&Kind::App(program.clone()), global, &Grants::default()))
        };
        // It gets pictures of what was shared, and has no way of its own to any other.
        for global in [Restricted::Share, Restricted::Copies] {
            assert!(allows(
                &Kind::App(Program {
                    executable: Some(PORTAL.0.into()),
                    unit: Some(PORTAL.1.into()),
                    ..Program::default()
                }),
                global,
                &Grants::default()
            ));
        }
        assert!(!allows(&Kind::Shell, Restricted::Share, &Grants::default()));
        assert_eq!(sees(PORTAL.0, PORTAL.1), [false, true, true, true, true]);
        assert_eq!(sees(PORTAL.0, "app-terminal.scope"), [false; 5]);
        assert_eq!(sees("/usr/bin/python3.14", PORTAL.1), [false; 5]);
    }

    #[test]
    fn a_sandboxed_app_gets_layer_shell_after_the_user_allowed_it_and_nothing_else() {
        let grants = Grants { overlays: vec!["com.discordapp.Discord".into()], ..Grants::default() };
        let app = |id: &str| Kind::Sandboxed {
            engine: Some("org.flatpak".into()),
            app_id: Some(id.into()),
            maker: Program::default(),
        };
        assert!(allows(&app("com.discordapp.Discord"), Restricted::LayerShell, &grants));
        assert!(!allows(&app("org.other.App"), Restricted::LayerShell, &grants));
        for global in PRIVILEGED.into_iter().chain([Restricted::Role, Restricted::SecurityContext]) {
            assert!(!allows(&app("com.discordapp.Discord"), global, &grants));
        }
    }
}
