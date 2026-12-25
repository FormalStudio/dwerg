//! A shell that runs and does nothing. It is asked for an answer when the user does something with it and at no other time,
//! so that nothing wakes up at rest.

use std::time::Duration;

use smithay::{
    reexports::{
        calloop::{
            RegistrationToken,
            timer::{TimeoutAction, Timer},
        },
        wayland_protocols::xdg::shell::server::xdg_wm_base::XdgWmBase,
        wayland_server::{Client, DataInit, DisplayHandle, New, backend::ClientId},
    },
    utils::SERIAL_COUNTER,
    wayland::{
        GlobalData, GlobalDispatch2,
        shell::xdg::{ShellClient, XdgShellState},
    },
};

use crate::{State, access::Kind, state::ClientState};

/// One that has not answered by then is ended.
const ANSWERS: Duration = Duration::from_secs(5);
/// Of `xdg_wm_base`, as Smithay has it.
const VERSION: u32 = 7;

/// Whether the shell answers.
#[derive(Debug, Default)]
pub(super) struct Hang {
    shell: Option<(ShellClient, ClientId)>,
    /// The shell, while Smithay makes its [`ShellClient`], which does not say whose it is.
    binds: Option<ClientId>,
    /// While it owes an answer.
    waits: Option<RegistrationToken>,
}

/// Smithay's global, in whose place it is.
struct Global;

/// The state of `xdg_wm_base`, whose global tells the shell from the apps.
pub(crate) fn xdg_shell(display: &DisplayHandle) -> XdgShellState {
    let state = XdgShellState::new::<State>(display);
    display.remove_global::<State>(state.global());
    display.create_global::<State, XdgWmBase, _>(VERSION, Global);
    state
}

impl GlobalDispatch2<XdgWmBase, State> for Global {
    fn bind(
        &self,
        state: &mut State,
        display: &DisplayHandle,
        client: &Client,
        resource: New<XdgWmBase>,
        init: &mut DataInit<'_, State>,
    ) {
        let is_shell = client.get_data::<ClientState>().is_some_and(|data| data.kind == Kind::Shell);
        state.shell_process.hang.binds = is_shell.then(|| client.id());
        GlobalData.bind(state, display, client, resource, init);
    }
}

impl State {
    /// A client can be asked from now on.
    pub(crate) fn client_can_answer(&mut self, client: ShellClient) {
        if let Some(id) = self.shell_process.hang.binds.take() {
            self.shell_answers();
            self.shell_process.hang.shell = Some((client, id));
        }
    }

    pub(crate) fn client_answers(&mut self, client: &ShellClient) {
        if self.shell_process.hang.shell.as_ref().is_some_and(|(shell, _)| shell == client) {
            self.shell_answers();
        }
    }

    /// The user pressed something that these clients heard of.
    pub(crate) fn clients_were_used(&mut self, clients: &[ClientId]) {
        let shell = self.shell_process.hang.shell.as_ref();
        if shell.is_some_and(|(_, id)| clients.contains(id)) {
            self.shell_was_used();
        }
    }

    /// The user did something that the shell has to do its part of.
    pub(crate) fn shell_was_used(&mut self) {
        // One that starts has its own time for that, which is longer.
        if self.shell_process.patience.is_some() {
            return;
        }
        let hang = &self.shell_process.hang;
        let Some((shell, _)) = hang.shell.as_ref().filter(|_| hang.waits.is_none()) else { return };
        if shell.send_ping(SERIAL_COUNTER.next_serial()).is_err() {
            return;
        }
        // The shell takes its time in the real world, also when the clock of the frames is a test's.
        let waits = self.handle.insert_source(Timer::from_duration(ANSWERS), |_, _, state| {
            state.shell_hangs();
            TimeoutAction::Drop
        });
        match waits {
            Ok(waits) => self.shell_process.hang.waits = Some(waits),
            Err(error) => tracing::warn!(%error, "nobody will notice when the shell hangs"),
        }
    }

    /// There is none to ask.
    pub(super) fn shell_is_gone(&mut self) {
        self.shell_answers();
        self.shell_process.hang.shell = None;
    }

    fn shell_answers(&mut self) {
        if let Some(waits) = self.shell_process.hang.waits.take() {
            self.handle.remove(waits);
        }
    }

    /// Ended, which counts as any other end.
    fn shell_hangs(&mut self) {
        self.shell_process.hang.waits = None;
        let Some(child) = &mut self.shell_process.child else { return };
        tracing::error!("the shell has not answered in {ANSWERS:?}");
        if let Err(error) = child.kill() {
            tracing::error!(%error, "it cannot be ended");
        }
    }
}
