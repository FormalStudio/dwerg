//! The clipboard and the primary selection, for the app with the keyboard and for the programs that see all of it.
//!
//! What an app copied never comes through here: whoever pastes hands in a pipe, and the owner writes into it. So one that
//! writes without an end, or never, costs the one that reads. Only the names of the types are kept, for as long as their
//! source is the selection.
//!
//! The lock has no part in it: a clipboard pasted into the field of a locked screen could be read there, by anybody. Programs
//! that see all of it read nothing until the session is unlocked.

use std::{os::fd::OwnedFd, sync::Arc, time::Duration};

use dwerg_anim::Time;
use smithay::{
    input::Seat,
    reexports::wayland_server::{
        Client, DataInit, DisplayHandle, New, Resource,
        backend::{ClientId, DisconnectReason},
        protocol::{
            wl_data_device_manager::{DndAction, WlDataDeviceManager},
            wl_surface::WlSurface,
        },
    },
    wayland::{
        GlobalData, GlobalDispatch2,
        selection::{
            SelectionHandler, SelectionSource, SelectionTarget,
            data_device::{DataDeviceHandler, DataDeviceState, set_data_device_focus},
            ext_data_control,
            primary_selection::{PrimarySelectionHandler, PrimarySelectionState, set_primary_focus},
            wlr_data_control,
        },
    },
};

use crate::{
    State,
    access::{Access, Kind, Restricted},
    paste,
    state::{ClientState, MOST_UNREAD},
};

pub(super) struct Selections {
    clipboard: DataDeviceState,
    primary: PrimarySelectionState,
    control: ext_data_control::DataControlState,
    /// The same under its older name, the only one that `wl-clipboard` before 2.3 knows.
    old_control: wlr_data_control::DataControlState,
    /// The types of what a Wayland app or the shell copied last, for X11: of the clipboard and of the primary selection.
    types: [Option<Vec<String>>; 2],
    /// One for each client that copied in the last second.
    told: Vec<Told>,
}

/// What a client has had others told since a moment.
struct Told {
    /// None for all X11 apps together.
    client: Option<ClientId>,
    since: Time,
    bytes: usize,
}

/// How many bytes of the names of types a client can have others told in a second. Only the app with the keyboard and the
/// programs that may see the clipboard can copy, so a few of these together are less than what is kept for one that does not
/// read: a busy program that follows the clipboard is not ended for what others do.
pub(crate) const MOST: usize = MOST_UNREAD / 8;

/// How many bytes it takes to tell a client the names of types, with a header for each.
pub(crate) fn size_of_names(names: &[String]) -> usize {
    names.iter().map(|name| name.len() + 16).sum()
}

/// Everybody but the lock.
fn copies(client: &Client) -> bool {
    client.get_data::<ClientState>().is_some_and(|data| data.kind != Kind::Lock)
}

/// What is copied that no Wayland app has.
#[derive(Clone, Debug)]
pub enum Copied {
    /// Text of the shell's.
    Text(Arc<str>),
    /// An X11 app has it. The number is of this one copy: an app can still ask for one that is gone.
    X11(u64),
}

/// In place of Smithay's, which every client sees.
struct Clipboard;

impl Selections {
    pub fn new(display: &DisplayHandle, access: &Access) -> Self {
        let primary = PrimarySelectionState::new_with_filter::<State, _>(display, copies);
        let clipboard = DataDeviceState::new::<State>(display);
        display.remove_global::<State>(clipboard.global());
        display.create_global::<State, WlDataDeviceManager, _>(3, Clipboard);
        let filter = || access.filter(Restricted::DataControl);
        Self {
            clipboard,
            control: ext_data_control::DataControlState::new::<State, _>(display, Some(&primary), filter()),
            old_control: wlr_data_control::DataControlState::new::<State, _>(display, Some(&primary), filter()),
            primary,
            types: [None, None],
            told: Vec::new(),
        }
    }
}

pub(crate) fn index(of: SelectionTarget) -> usize {
    match of {
        SelectionTarget::Clipboard => 0,
        SelectionTarget::Primary => 1,
    }
}

impl super::Protocols {
    pub(crate) fn copied_types(&self, of: SelectionTarget) -> Option<Vec<String>> {
        self.selections.types[index(of)].clone()
    }

    pub(crate) fn forget_types(&mut self, of: SelectionTarget) {
        self.selections.types[index(of)] = None;
    }
}

impl State {
    /// A Wayland app or the shell copied something of these types, or nothing is copied any more.
    pub(crate) fn has_copied(&mut self, of: SelectionTarget, types: Option<Vec<String>>) {
        self.protocols.selections.types[index(of)] = types;
        self.tell_x11_copied(of);
    }

    /// How many bytes a client has had others told in the last second, before these types and with them.
    pub(crate) fn note_told(&mut self, client: Option<ClientId>, types: &[String]) -> (usize, usize) {
        let (now, bytes) = (self.now(), size_of_names(types));
        let told = &mut self.protocols.selections.told;
        told.retain(|told| now < told.since + Duration::from_secs(1));
        let own = told.iter().position(|told| told.client == client).unwrap_or_else(|| {
            told.push(Told { client, since: now, bytes: 0 });
            told.len() - 1
        });
        let before = told[own].bytes;
        told[own].bytes += bytes;
        (before, before + bytes)
    }

    /// Offers what was copied to the app that has the keyboard now.
    pub(crate) fn offer_selections(&self, seat: &Seat<Self>, to: Option<&WlSurface>) {
        let client = to.and_then(Resource::client);
        set_data_device_focus(&self.display, seat, client.clone());
        set_primary_focus(&self.display, seat, client);
    }
}

impl SelectionHandler for State {
    type SelectionUserData = Copied;

    fn send_selection(&mut self, of: SelectionTarget, name: String, to: OwnedFd, _: Seat<Self>, copied: &Copied) {
        match copied {
            Copied::Text(text) => paste::write(text, &to),
            // Its data is not to be touched while Smithay is at it.
            Copied::X11(copy) => {
                let copy = *copy;
                self.handle.insert_idle(move |state| state.read_from_x11(of, copy, name, to));
            }
        }
    }

    /// What was copied is of the session, and nothing of that is given to anybody while it is locked. The shell keeps it for
    /// after that.
    fn may_follow(&mut self, client: &ClientId) -> bool {
        !self.is_locked() || self.is_shell(client)
    }

    fn new_selection(&mut self, of: SelectionTarget, source: Option<SelectionSource>, _: Seat<Self>) {
        let types = source.as_ref().map(SelectionSource::mime_types);
        self.has_copied(of, types.clone());
        let Some((client, types)) = source.and_then(|source| source.client()).zip(types) else { return };
        let (before, after) = self.note_told(Some(client.id()), &types);
        if before <= MOST && after > MOST {
            tracing::warn!("a client that copies without an end is ended");
            // Not at once: libwayland is in the middle of one of its requests and would go on with a client it has freed.
            let id = client.id();
            self.handle.insert_idle(move |state| {
                state.display.backend_handle().kill_client(id, DisconnectReason::ConnectionClosed);
            });
        }
    }
}

impl GlobalDispatch2<WlDataDeviceManager, State> for Clipboard {
    fn bind(
        &self,
        _: &mut State,
        _: &DisplayHandle,
        _: &Client,
        resource: New<WlDataDeviceManager>,
        init: &mut DataInit<'_, State>,
    ) {
        init.init(resource, GlobalData);
    }

    fn can_view(&self, client: &Client) -> bool {
        copies(client)
    }
}

impl DataDeviceHandler for State {
    fn data_device_state(&mut self) -> &mut DataDeviceState {
        &mut self.protocols.selections.clipboard
    }

    fn action_choice(&mut self, available: DndAction, preferred: DndAction) -> DndAction {
        self.action_for(available, preferred)
    }
}

impl PrimarySelectionHandler for State {
    fn primary_selection_state(&mut self) -> &mut PrimarySelectionState {
        &mut self.protocols.selections.primary
    }
}

impl ext_data_control::DataControlHandler for State {
    fn data_control_state(&mut self) -> &mut ext_data_control::DataControlState {
        &mut self.protocols.selections.control
    }
}

impl wlr_data_control::DataControlHandler for State {
    fn data_control_state(&mut self) -> &mut wlr_data_control::DataControlState {
        &mut self.protocols.selections.old_control
    }
}
