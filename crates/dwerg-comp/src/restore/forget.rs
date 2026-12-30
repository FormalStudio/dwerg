//! `dwerg-saved-session-v1`: the Settings app has the session forgotten by who writes it.

use dwerg_protocol::saved::server::{
    dwerg_forgetting_v1::{self, DwergForgettingV1},
    dwerg_saved_session_v1::{self, DwergSavedSessionV1},
};
use smithay::{
    reexports::wayland_server::{Client, DataInit, DisplayHandle, New},
    wayland::{Dispatch2, GlobalDispatch2},
};

use crate::{
    State,
    access::{Access, Restricted},
};

/// With the filter by client.
struct Global<F>(F);

/// An app outside a sandbox can delete the file as well, as it can write to that with the settings of displays.
pub(super) fn offer(display: &DisplayHandle, access: &Access) {
    let filter = access.filter(Restricted::Displays);
    display.create_global::<State, DwergSavedSessionV1, _>(1, Global(filter));
}

impl<F: Fn(&Client) -> bool + Send + Sync + 'static> GlobalDispatch2<DwergSavedSessionV1, State> for Global<F> {
    fn bind(
        &self,
        _: &mut State,
        _: &DisplayHandle,
        _: &Client,
        resource: New<DwergSavedSessionV1>,
        init: &mut DataInit<'_, State>,
    ) {
        init.init(resource, Object);
    }

    fn can_view(&self, client: &Client) -> bool {
        (self.0)(client)
    }
}

struct Object;

impl Dispatch2<DwergSavedSessionV1, State> for Object {
    fn request(
        &self,
        state: &mut State,
        _: &Client,
        _: &DwergSavedSessionV1,
        request: dwerg_saved_session_v1::Request,
        _: &DisplayHandle,
        init: &mut DataInit<'_, State>,
    ) {
        let dwerg_saved_session_v1::Request::Forget { id } = request else { return };
        let asked = init.init(id, Object);
        state.forget_session(Some(asked));
        // What is open now is kept for a session that ends in a crash.
        state.session_changed();
    }
}

impl Dispatch2<DwergForgettingV1, State> for Object {
    fn request(
        &self,
        _: &mut State,
        _: &Client,
        _: &DwergForgettingV1,
        _: dwerg_forgetting_v1::Request,
        _: &DisplayHandle,
        _: &mut DataInit<'_, State>,
    ) {
    }
}
