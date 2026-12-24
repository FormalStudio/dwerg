//! Which client may see which global (`docs/ARCHITECTURE.md`, "Who may use it"). A global a client may not use is not
//! announced to it, so nothing tells it that the global exists.

use std::{
    path::PathBuf,
    sync::{Arc, PoisonError, RwLock},
};

#[cfg(feature = "test-control")]
use dwerg_protocol::test::dwerg_test_privileged_v1::{self, DwergTestPrivilegedV1};
use smithay::{
    reexports::wayland_server::{Client, DisplayHandle},
    wayland::security_context::{
        SecurityContext, SecurityContextHandler, SecurityContextListenerSource, SecurityContextState,
    },
};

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
    },
}

/// What is known of a program that connected by itself. Nothing here is a name it can choose: WP 1H reads both through a
/// pidfd of the peer. While they are not read, or cannot be, they are none, and the program is not a known one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Program {
    /// The file behind `/proc/<pid>/exe`, when only root can write to it and to the folders above.
    pub executable: Option<PathBuf>,
    /// The systemd unit from its cgroup.
    pub unit: Option<String>,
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
    /// `ext-foreign-toplevel-list-v1` and wlr's.
    ForeignToplevel,
    /// `security-context-v1`, with which a sandbox marks what it starts.
    SecurityContext,
    /// `wlr-layer-shell-v1`: every app, and a sandboxed one after the user has allowed it.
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

/// The rule: whether a client of this kind sees the global.
pub fn allows(kind: &Kind, global: Restricted, grants: &Grants) -> bool {
    match (kind, global) {
        (Kind::Shell | Kind::Lock, Restricted::Role) => true,
        (_, Restricted::Role) => false,
        (Kind::Shell, _) => true,
        (Kind::Lock, _) => false,
        (Kind::App(_), Restricted::LayerShell | Restricted::SecurityContext) => true,
        (Kind::App(program), _) => program.executable.as_ref().is_some_and(|path| grants.programs.contains(path)),
        (Kind::Sandboxed { app_id, .. }, Restricted::LayerShell) => {
            app_id.as_ref().is_some_and(|id| grants.overlays.contains(id))
        }
        (Kind::Sandboxed { .. }, _) => false,
    }
}

/// What the filters of all globals ask.
pub struct Access {
    grants: Arc<RwLock<Grants>>,
    _security_context: SecurityContextState,
}

impl Access {
    pub(crate) fn new(display: &DisplayHandle) -> Self {
        let grants = Arc::<RwLock<Grants>>::default();
        let filter = filter(&grants, Restricted::SecurityContext);
        let access = Self { _security_context: SecurityContextState::new::<State, _>(display, filter), grants };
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

    /// Takes what the settings say. For globals a client has seen already it changes nothing.
    pub fn set_grants(&self, grants: Grants) {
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
        let app = |path: Option<&str>| Kind::App(Program { executable: path.map(Into::into), unit: None });
        for global in PRIVILEGED {
            assert!(allows(&Kind::Shell, global, &grants));
            assert!(allows(&app(Some("/usr/bin/obs")), global, &grants));
            assert!(!allows(&app(Some("/home/user/obs")), global, &grants));
            assert!(!allows(&app(None), global, &grants));
            assert!(!allows(&Kind::Lock, global, &grants));
        }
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
