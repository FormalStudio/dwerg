use dwerg_layout::Rect;
use dwerg_protocol::origin::server::{
    dwerg_open_origin_manager_v1::{self, DwergOpenOriginManagerV1},
    dwerg_open_origin_v1::{self, DwergOpenOriginV1},
};
use smithay::{
    reexports::wayland_server::{
        Client, DataInit, DisplayHandle, New, backend::ClientId, protocol::wl_surface::WlSurface,
    },
    wayland::{Dispatch2, GlobalDispatch2},
};

use super::{Origin, Source};
use crate::State;

struct Manager;
struct Caller;

pub(super) fn register(display: &DisplayHandle) {
    display.create_global::<State, DwergOpenOriginManagerV1, _>(1, Manager);
}

impl GlobalDispatch2<DwergOpenOriginManagerV1, State> for Manager {
    fn bind(
        &self,
        _: &mut State,
        _: &DisplayHandle,
        _: &Client,
        resource: New<DwergOpenOriginManagerV1>,
        init: &mut DataInit<'_, State>,
    ) {
        init.init(resource, Manager);
    }
}

impl Dispatch2<DwergOpenOriginManagerV1, State> for Manager {
    fn request(
        &self,
        state: &mut State,
        client: &Client,
        _: &DwergOpenOriginManagerV1,
        request: dwerg_open_origin_manager_v1::Request,
        _: &DisplayHandle,
        init: &mut DataInit<'_, State>,
    ) {
        use dwerg_open_origin_manager_v1::Request;
        match request {
            Request::GetOrigin { id, surface, token } => {
                let object = init.init(id, Caller);
                if state.drags() || state.is_locked() || !state.origin_token(&token, &surface) {
                    object.done();
                    return;
                }
                // A press can lend its picture only once, even to two tokens made from it.
                state.preview.press = None;
                let source = Source { surface, part: Rect::default(), radius: 0. };
                state.wait_for_preview(Some(Origin { object, token, source }), None);
            }
            Request::Prepare { surface, x, y, width, height, radius } if state.is_shell(&client.id()) => {
                if width > 0. && height > 0. {
                    state.preview.prepared = Some(Source { surface, part: Rect::new(x, y, width, height), radius });
                } else {
                    state.preview.prepared.take_if(|s| s.surface == surface);
                }
            }
            _ => {}
        }
    }
}

impl Dispatch2<DwergOpenOriginV1, State> for Caller {
    fn request(
        &self,
        state: &mut State,
        _: &Client,
        object: &DwergOpenOriginV1,
        request: dwerg_open_origin_v1::Request,
        _: &DisplayHandle,
        _: &mut DataInit<'_, State>,
    ) {
        use dwerg_open_origin_v1::Request;
        let (part, radius) = match request {
            Request::SetRectangle { x, y, width, height, radius } => (Rect::new(x, y, width, height), radius),
            Request::Unset => (Rect::default(), 0.),
            _ => return,
        };
        let pending = state.preview.waiting.as_mut().and_then(|w| w.origin.as_mut());
        let shown = state.preview.open.values_mut().map(|viewer| &mut viewer.origin);
        let Some(origin) = pending.into_iter().chain(shown).find(|o| o.object == *object) else { return };
        (origin.source.part, origin.source.radius) = (part, radius);
        let source = origin.source.clone();
        if let Some(wait) = state.preview.waiting.as_ref()
            && wait.origin.as_ref().is_some_and(|o| o.object == *object)
        {
            let icons = state.preview_icon(&source).map_or_else(Vec::new, |icon| state.lift_icon(&icon, None));
            if let Some(wait) = &mut state.preview.waiting {
                let old = std::mem::replace(&mut wait.icons, icons);
                state.clear_icons(old);
            }
        }
    }

    fn destroyed(&self, state: &mut State, _: ClientId, object: &DwergOpenOriginV1) {
        if state.preview.waiting.as_ref().and_then(|w| w.origin.as_ref()).is_some_and(|o| o.object == *object) {
            state.stop_waiting();
        }
    }
}

impl State {
    pub(crate) fn preview_source_lost(&mut self, surface: &WlSurface) {
        self.preview.prepared.take_if(|s| s.surface == *surface);
        self.preview.press.take_if(|(s, _)| *s == *surface);
        if self.preview.waiting.as_ref().and_then(|w| w.origin.as_ref()).is_some_and(|o| o.source.surface == *surface) {
            self.stop_waiting();
        }
        for (&window, viewer) in &self.preview.open {
            if viewer.origin.source.surface == *surface {
                self.xdg.close(window);
            }
        }
    }
}
