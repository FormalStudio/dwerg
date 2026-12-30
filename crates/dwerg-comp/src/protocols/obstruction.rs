//! An overlap report belongs to a surface and a presented frame, independently of window activation.
use dwerg_layout::{OutputId, View};
use dwerg_protocol::obstruction::server::{
    dwerg_obstruction_manager_v1::{self, DwergObstructionManagerV1},
    dwerg_obstruction_v1::{self, DwergObstructionV1},
};
use dwerg_scene::Frame;
use smithay::{
    reexports::wayland_server::{
        Client, DataInit, DisplayHandle, New, Resource, backend::ClientId, protocol::wl_surface::WlSurface,
    },
    wayland::{Dispatch2, GlobalDispatch2},
};

use crate::State;

pub(super) struct Watches(Vec<Watch>);

struct Watch {
    object: DwergObstructionV1,
    root: WlSurface,
    coverage: Coverage,
    blocked: bool,
}

#[derive(Default)]
struct Coverage(std::collections::BTreeMap<OutputId, Status>);

enum Status {
    Blocked,
    Pending,
    Clear,
}

impl Coverage {
    fn submitted(&mut self, outputs: &[OutputId], output: OutputId, covered: bool) {
        self.0.retain(|id, _| outputs.contains(id));
        for id in outputs {
            self.0.entry(*id).or_insert(Status::Blocked);
        }
        if let Some(status) = self.0.get_mut(&output) {
            if covered {
                *status = Status::Blocked;
            } else if !matches!(status, Status::Clear) {
                *status = Status::Pending;
            }
        }
    }

    fn presented(&mut self, output: OutputId, seen: bool) {
        if let Some(status) = self.0.get_mut(&output) {
            if !seen {
                *status = Status::Blocked;
            } else if matches!(status, Status::Pending) {
                *status = Status::Clear;
            }
        }
    }

    fn blocked(&self) -> bool {
        self.0.is_empty() || self.0.values().any(|status| !matches!(status, Status::Clear))
    }
}

impl Watch {
    fn report(&mut self) {
        let blocked = self.coverage.blocked();
        if self.blocked != blocked {
            self.blocked = blocked;
            self.object.status(u32::from(blocked));
        }
    }
}

impl Watches {
    pub(super) fn new(display: &DisplayHandle) -> Self {
        display.create_global::<State, DwergObstructionManagerV1, _>(1, Global);
        Self(Vec::new())
    }
}

impl State {
    fn obstructed(&self, root: &WlSurface, frame: &Frame) -> bool {
        if self.is_locked() || self.desktop.view() != View::Desktop || self.desktop.overview_moves() {
            return true;
        }
        let (pictures, own) = self.surfaces.laid(root);
        let Some(own) = own else { return true };
        let Some(index) = frame.quads.iter().position(|q| q.node == pictures[own].node) else { return true };
        let Some(node) = self.xdg.window(root).and_then(|id| self.window_node(id)) else { return true };
        let mut own = self.below(node);
        // A popup can be parented under the same window, but has its own surface tree.
        for (other, nodes) in self.surfaces.trees() {
            if other != root {
                for node in nodes {
                    own.remove(&node);
                }
            }
        }
        if let Some(cursor) = frame.cursor {
            own.extend(self.below(cursor));
        }
        let rect = frame.quads[index].rect;
        frame.quads[..index].iter().any(|q| {
            !own.contains(&q.node)
                && rect.meets(q.rect)
                && q.clips.iter().all(|clip| clip.open || rect.meets(clip.rect))
        })
    }

    pub(crate) fn check_obstruction(&mut self, frame: &Frame) {
        for index in 0..self.protocols.obstruction.0.len() {
            let watch = &self.protocols.obstruction.0[index];
            let window = self.xdg.window(&watch.root);
            let mut outputs = window.map(|id| self.desktop.beyond(id)).unwrap_or_default();
            outputs.extend(window.and_then(|id| self.window_output(id)));
            let mirrors: Vec<_> = outputs.iter().flat_map(|id| self.outputs.mirrors_of(*id)).collect();
            outputs.extend(mirrors);
            let covered = outputs.contains(&frame.output) && self.obstructed(&watch.root, frame);
            let watch = &mut self.protocols.obstruction.0[index];
            watch.coverage.submitted(&outputs, frame.output, covered);
            watch.report();
        }
    }

    pub(crate) fn obstruction_presented(&mut self, output: OutputId, seen: bool) {
        for watch in &mut self.protocols.obstruction.0 {
            watch.coverage.presented(output, seen);
            watch.report();
        }
    }
}

struct Global;
struct Object;

impl GlobalDispatch2<DwergObstructionManagerV1, State> for Global {
    fn bind(
        &self,
        _: &mut State,
        _: &DisplayHandle,
        _: &Client,
        resource: New<DwergObstructionManagerV1>,
        init: &mut DataInit<'_, State>,
    ) {
        init.init(resource, Object);
    }
}

impl Dispatch2<DwergObstructionManagerV1, State> for Object {
    fn request(
        &self,
        state: &mut State,
        _: &Client,
        manager: &DwergObstructionManagerV1,
        request: dwerg_obstruction_manager_v1::Request,
        _: &DisplayHandle,
        init: &mut DataInit<'_, State>,
    ) {
        if let dwerg_obstruction_manager_v1::Request::Watch { surface, id } = request {
            let object = init.init(id, Self);
            object.status(1);
            let Some(_) = state.xdg.window(&surface) else { return };
            if state.protocols.obstruction.0.iter().any(|watch| watch.root == surface) {
                return manager.post_error(
                    dwerg_obstruction_manager_v1::Error::AlreadyWatched,
                    "the surface already has a watch",
                );
            }
            state.protocols.obstruction.0.push(Watch {
                object,
                root: surface,
                coverage: Coverage::default(),
                blocked: true,
            });
            state.redraw_all();
        }
    }
}

impl Dispatch2<DwergObstructionV1, State> for Object {
    fn request(
        &self,
        _: &mut State,
        _: &Client,
        _: &DwergObstructionV1,
        _: dwerg_obstruction_v1::Request,
        _: &DisplayHandle,
        _: &mut DataInit<'_, State>,
    ) {
    }

    fn destroyed(&self, state: &mut State, _: ClientId, object: &DwergObstructionV1) {
        state.protocols.obstruction.0.retain(|watch| watch.object != *object);
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "the output ids are nonzero constants")]
    use super::*;

    #[test]
    fn each_display_must_present_and_keep_showing_a_clear_frame() {
        let left = OutputId::new(1).unwrap();
        let right = OutputId::new(2).unwrap();
        let both = [left, right];
        let mut coverage = Coverage::default();
        assert!(coverage.blocked());
        coverage.submitted(&both, left, false);
        coverage.presented(left, true);
        coverage.submitted(&both, right, false);
        assert!(coverage.blocked());
        coverage.presented(right, true);
        assert!(!coverage.blocked());
        coverage.submitted(&both, left, true);
        assert!(coverage.blocked());
        coverage.presented(left, true);
        coverage.submitted(&both, left, false);
        coverage.presented(left, false);
        coverage.presented(left, true);
        assert!(coverage.blocked(), "a refused picture cannot clear the output");
        coverage.submitted(&both, left, false);
        coverage.presented(left, true);
        assert!(!coverage.blocked());
        coverage.presented(right, false);
        assert!(coverage.blocked(), "the second display is off");
        coverage.submitted(&[left], left, false);
        coverage.presented(left, true);
        assert!(!coverage.blocked(), "the second display has been removed");
        coverage.submitted(&both, left, false);
        assert!(coverage.blocked(), "the second display is back");
        coverage.submitted(&[], left, false);
        assert!(coverage.blocked());
    }
}
