//! The clipboard and the primary selection, for the app with the keyboard and for the programs that see all of it.
//!
//! What an app copied never comes through here: whoever pastes hands in a pipe, and the owner writes into it. So one that
//! writes without an end, or never, costs the one that reads. Only the names of the types are kept, for as long as their
//! source is the selection.
//!
//! The lock has no part in it: a clipboard pasted into the field of a locked screen could be read there, by anybody.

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
    /// One for each client that copied in the last second.
    told: Vec<Told>,
}

/// What a client has had others told since a moment.
struct Told {
    client: ClientId,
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
            told: Vec::new(),
        }
    }
}

impl State {
    /// Offers what was copied to the app that has the keyboard now.
    pub(crate) fn offer_selections(&self, seat: &Seat<Self>, to: Option<&WlSurface>) {
        let client = to.and_then(Resource::client);
        set_data_device_focus(&self.display, seat, client.clone());
        set_primary_focus(&self.display, seat, client);
    }
}

impl SelectionHandler for State {
    /// Text of the shell's.
    type SelectionUserData = Arc<str>;

    fn send_selection(&mut self, _: SelectionTarget, _: String, to: OwnedFd, _: Seat<Self>, text: &Arc<str>) {
        paste::write(text, &to);
    }

    fn new_selection(&mut self, _: SelectionTarget, source: Option<SelectionSource>, _: Seat<Self>) {
        let Some((client, source)) = source.and_then(|source| Some((source.client()?, source))) else { return };
        let now = self.now();
        let bytes = size_of_names(&source.mime_types());
        let told = &mut self.protocols.selections.told;
        told.retain(|told| now < told.since + Duration::from_secs(1));
        let own = told.iter().position(|told| told.client == client.id()).unwrap_or_else(|| {
            told.push(Told { client: client.id(), since: now, bytes: 0 });
            told.len() - 1
        });
        let before = told[own].bytes;
        told[own].bytes += bytes;
        if before <= MOST && before + bytes > MOST {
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
