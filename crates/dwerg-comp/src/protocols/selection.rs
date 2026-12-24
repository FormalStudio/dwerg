//! The clipboard and the primary selection, for the app with the keyboard and for the programs that see all of it.
//!
//! What was copied never comes through here: whoever pastes hands in a pipe, and the owner writes into it. So one that
//! writes without an end, or never, costs the one that reads. Only the names of the types are kept, for as long as their
//! source is the selection.

use std::time::Duration;

use dwerg_anim::Time;
use smithay::{
    input::Seat,
    reexports::wayland_server::{
        DisplayHandle, Resource,
        backend::{ClientId, DisconnectReason},
        protocol::wl_surface::WlSurface,
    },
    wayland::selection::{
        SelectionHandler, SelectionSource, SelectionTarget,
        data_device::{DataDeviceHandler, DataDeviceState, WaylandDndGrabHandler, set_data_device_focus},
        ext_data_control,
        primary_selection::{PrimarySelectionHandler, PrimarySelectionState, set_primary_focus},
        wlr_data_control,
    },
};

use crate::{
    State,
    access::{Access, Restricted},
    state::MOST_UNREAD,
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

/// How many bytes of the names of types all clients together can have others told in a second. It is less than what is kept for one that
/// does not read, so a busy program that follows the clipboard is not ended for what another one does.
const MOST: usize = MOST_UNREAD / 2;

impl Selections {
    pub fn new(display: &DisplayHandle, access: &Access) -> Self {
        let primary = PrimarySelectionState::new::<State>(display);
        let filter = || access.filter(Restricted::DataControl);
        Self {
            clipboard: DataDeviceState::new::<State>(display),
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
    type SelectionUserData = ();

    fn new_selection(&mut self, _: SelectionTarget, source: Option<SelectionSource>, _: Seat<Self>) {
        let Some((client, source)) = source.and_then(|source| Some((source.client()?, source))) else { return };
        let now = self.now();
        // The names, and a header for each of them.
        let bytes: usize = source.mime_types().iter().map(|name| name.len() + 16).sum();
        let told = &mut self.protocols.selections.told;
        told.retain(|told| now < told.since + Duration::from_secs(1));
        match told.iter_mut().find(|told| told.client == client.id()) {
            Some(told) => told.bytes += bytes,
            None => told.push(Told { client: client.id(), since: now, bytes }),
        }
        // Several can take turns, so it is the one that had the most of it.
        if told.iter().map(|told| told.bytes).sum::<usize>() > MOST
            && let Some(most) = (0..told.len()).max_by_key(|i| told[*i].bytes)
        {
            tracing::warn!("a client that copies without an end is ended");
            // Not at once: libwayland is in the middle of one of its requests and would go on with a client it has freed.
            let id = told.swap_remove(most).client;
            self.handle.insert_idle(move |state| {
                state.display.backend_handle().kill_client(id, DisconnectReason::ConnectionClosed);
            });
        }
    }
}

impl DataDeviceHandler for State {
    fn data_device_state(&mut self) -> &mut DataDeviceState {
        &mut self.protocols.selections.clipboard
    }
}

/// Every drag is refused before WP 2Q.
impl WaylandDndGrabHandler for State {}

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
