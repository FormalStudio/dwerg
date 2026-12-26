//! `ext_foreign_toplevel_list_v1`: the names of all windows, for programs that may see them. wlr's older list, which an
//! ordinary program sees a part of, is in [`access`](crate::access).

use std::collections::BTreeMap;

use dwerg_layout::{Change, WindowId};
use smithay::{
    reexports::wayland_server::DisplayHandle,
    wayland::foreign_toplevel_list::{ForeignToplevelHandle, ForeignToplevelListHandler, ForeignToplevelListState},
};

use crate::{
    State,
    access::{Access, Restricted},
    protocols::Of,
    xdg::WindowInfo,
};

pub(super) struct Windows {
    state: ForeignToplevelListState,
    handles: BTreeMap<WindowId, ForeignToplevelHandle>,
}

impl Windows {
    pub fn new(display: &DisplayHandle, access: &Access) -> Self {
        let filter = access.filter(Restricted::ForeignToplevel);
        Self { state: ForeignToplevelListState::new_with_filter::<State>(display, filter), handles: BTreeMap::new() }
    }
}

impl State {
    /// The window that an entry of the list is for, while it is there.
    pub(super) fn listed_window(&self, handle: &ForeignToplevelHandle) -> Option<WindowId> {
        let mut listed = self.protocols.windows.handles.iter();
        listed.find(|(_, own)| own.identifier() == handle.identifier()).map(|(id, _)| *id)
    }

    /// What no other window is ever called, for one that is in the list.
    pub(super) fn identifier(&self, window: WindowId) -> Option<String> {
        self.protocols.windows.handles.get(&window).map(ForeignToplevelHandle::identifier)
    }

    /// Brings the list up to what changed in the layout.
    pub(crate) fn list_windows(&mut self, changes: &[Change]) {
        for change in changes {
            let (Change::Window(id) | Change::WindowRemoved(id)) = change else { continue };
            let listed = self.desktop.layout().window(*id).is_some_and(|window| window.standing.is_listed());
            let windows = &mut self.protocols.windows;
            if !listed {
                if let Some(handle) = windows.handles.remove(id) {
                    windows.state.remove_toplevel(&handle);
                    self.end_captures(Of::Window(*id));
                }
                continue;
            }
            let WindowInfo { app_id, title } = self.xdg.info(*id);
            match windows.handles.get(id) {
                Some(handle) if handle.title() != title || handle.app_id() != app_id => {
                    handle.send_title(&title);
                    handle.send_app_id(&app_id);
                    handle.send_done();
                }
                Some(_) => {}
                None => {
                    windows.handles.insert(*id, windows.state.new_toplevel::<Self>(title, app_id));
                }
            }
        }
    }
}

impl ForeignToplevelListHandler for State {
    fn foreign_toplevel_list_state(&mut self) -> &mut ForeignToplevelListState {
        &mut self.protocols.windows.state
    }
}
