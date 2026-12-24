//! `tearing-control-v1`. The hint is kept for the backend that scans out.

use std::sync::atomic::{AtomicBool, Ordering};

use smithay::{
    reexports::{
        wayland_protocols::wp::tearing_control::v1::server::{
            wp_tearing_control_manager_v1::{self, WpTearingControlManagerV1},
            wp_tearing_control_v1::{self, PresentationHint, WpTearingControlV1},
        },
        wayland_server::{
            Client, DataInit, DisplayHandle, New, Resource, Weak, backend::GlobalId, protocol::wl_surface::WlSurface,
        },
    },
    wayland::{
        Dispatch2, GlobalDispatch2,
        compositor::{Cacheable, with_states},
    },
};

use crate::State;

/// The global.
pub(super) struct TearingControl {
    _global: GlobalId,
}

impl TearingControl {
    pub fn new(display: &DisplayHandle) -> Self {
        Self { _global: display.create_global::<State, WpTearingControlManagerV1, _>(1, Manager) }
    }
}

/// Whether a surface asked to be shown without waiting for the refresh.
#[derive(Clone, Copy, Debug, Default)]
struct Hint(bool);

impl Cacheable for Hint {
    fn commit(&mut self, _: &DisplayHandle) -> Self {
        *self
    }

    fn merge_into(self, into: &mut Self, _: &DisplayHandle) {
        *into = self;
    }
}

/// Set while a surface has an object for the hint.
#[derive(Default)]
struct Taken(AtomicBool);

/// Whether a frame with a new picture of this surface may be shown in the middle of a refresh.
#[cfg_attr(not(feature = "test-control"), allow(dead_code, reason = "nothing is scanned out before WP 2A"))]
pub(crate) fn may_tear(surface: &WlSurface) -> bool {
    with_states(surface, |states| states.cached_state.has::<Hint>() && states.cached_state.get::<Hint>().current().0)
}

fn set(surface: &WlSurface, tears: bool) {
    with_states(surface, |states| states.cached_state.get::<Hint>().pending().0 = tears);
}

struct Manager;

impl GlobalDispatch2<WpTearingControlManagerV1, State> for Manager {
    fn bind(
        &self,
        _: &mut State,
        _: &DisplayHandle,
        _: &Client,
        resource: New<WpTearingControlManagerV1>,
        init: &mut DataInit<'_, State>,
    ) {
        init.init(resource, Manager);
    }
}

impl Dispatch2<WpTearingControlManagerV1, State> for Manager {
    fn request(
        &self,
        _: &mut State,
        _: &Client,
        manager: &WpTearingControlManagerV1,
        request: wp_tearing_control_manager_v1::Request,
        _: &DisplayHandle,
        init: &mut DataInit<'_, State>,
    ) {
        let wp_tearing_control_manager_v1::Request::GetTearingControl { id, surface } = request else { return };
        let taken = with_states(&surface, |states| {
            states.data_map.insert_if_missing_threadsafe(Taken::default);
            states.data_map.get::<Taken>().is_some_and(|taken| taken.0.swap(true, Ordering::Relaxed))
        });
        if taken {
            let error = wp_tearing_control_manager_v1::Error::TearingControlExists;
            return manager.post_error(error, "the surface has an object for this already");
        }
        init.init(id, Control(surface.downgrade()));
    }
}

struct Control(Weak<WlSurface>);

impl Dispatch2<WpTearingControlV1, State> for Control {
    fn request(
        &self,
        _: &mut State,
        _: &Client,
        _: &WpTearingControlV1,
        request: wp_tearing_control_v1::Request,
        _: &DisplayHandle,
        _: &mut DataInit<'_, State>,
    ) {
        let Ok(surface) = self.0.upgrade() else { return };
        match request {
            wp_tearing_control_v1::Request::SetPresentationHint { hint } => {
                set(&surface, hint.into_result().is_ok_and(|hint| hint == PresentationHint::Async));
            }
            wp_tearing_control_v1::Request::Destroy => {
                set(&surface, false);
                with_states(&surface, |states| {
                    if let Some(taken) = states.data_map.get::<Taken>() {
                        taken.0.store(false, Ordering::Relaxed);
                    }
                });
            }
            _ => {}
        }
    }
}
