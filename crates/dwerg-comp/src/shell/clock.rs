//! The lock and the bar keep their own ink as the desktop comes and goes.

use dwerg_anim::Motion;
use dwerg_layout::OutputId;
use dwerg_protocol::server::{dwerg_shell_v1::Role, dwerg_surface_v1::Kind};
use dwerg_scene::{ContentId, NodeId, Value};

use crate::State;

impl State {
    /// The ink travels inside the bar, whose fill already moves with the layer.
    pub(crate) fn panel_ink(&self, on: OutputId) -> Vec<NodeId> {
        let mut ink = Vec::new();
        for surface in self.shell.surfaces.iter().filter(|s| s.on == on) {
            if surface.role == Role::Panel {
                for piece in &surface.pieces {
                    let line = piece.part.kind == Kind::Solid
                        && piece.part.stops.first().is_some_and(|stop| stop.radius == 0.);
                    if !line {
                        ink.push(piece.node);
                    }
                }
            } else if surface.role == Role::BarItem {
                ink.extend(surface.node);
            }
        }
        ink
    }

    /// Takes the lock's surfaces from their process and leaves what they showed: a node with its pictures for each.
    pub(crate) fn leave_lock_surfaces(&mut self) -> Vec<(NodeId, Vec<ContentId>)> {
        let mut left = Vec::new();
        while let Some(i) = self.shell.surfaces.iter().position(|s| s.role == Role::Lock) {
            let s = &mut self.shell.surfaces[i];
            s.pieces.clear();
            if let Some(node) = s.node.take() {
                let root = s.surface.clone();
                left.push((node, self.leave_tree(&root)));
                self.reach_nothing(node);
            }
            self.unmap(i);
            self.shell.surfaces.remove(i).object.finished();
        }
        left
    }

    /// No hand finds anything in a node any more.
    fn reach_nothing(&mut self, node: NodeId) {
        for child in self.scene.children(node).to_vec() {
            self.reach_nothing(child);
        }
        if let Some(node) = self.scene.node_mut(node) {
            node.input = false;
        }
    }

    /// Has the lock's surface on an output come like this, with the time in it.
    pub(crate) fn fade_lock_surface(&mut self, output: OutputId, opacity: Motion) {
        let node = self.shell.surfaces.iter().find(|s| s.role == Role::Lock && s.on == output).and_then(|s| s.node);
        if let Some(node) = node.and_then(|node| self.scene.node_mut(node)) {
            node.opacity = Value::Own(opacity);
        }
    }

    /// The lock's surface stays hidden while the session leaves.
    pub(crate) fn show_lock_surfaces(&mut self, opacity: Motion) {
        for s in self.shell.surfaces.iter().filter(|s| s.role == Role::Lock) {
            if let Some(node) = s.node.and_then(|node| self.scene.node_mut(node)) {
                node.visible = true;
                node.opacity = Value::Own(opacity);
            }
        }
    }
}
