//! The time in the bar and at the lock, which the compositor moves from the one to the other.

use dwerg_anim::Motion;
use dwerg_layout::{OutputId, Rect};
use dwerg_protocol::server::{dwerg_shell_v1::Role, dwerg_surface_v1::Kind};
use dwerg_scene::{Content, ContentId, NodeId, Value};

use crate::State;

/// The time in a picture of the shell or of the lock.
#[derive(Clone)]
pub(crate) struct Clock {
    pub node: NodeId,
    /// In white, as the lock has it.
    pub content: Content,
    /// How much darker it is in the bar.
    pub shade: f64,
    /// On its output.
    pub rect: Rect,
}

impl State {
    /// The time that a surface of this role shows on an output.
    pub(crate) fn clock_on(&self, role: Role, output: OutputId) -> Option<Clock> {
        let s = self.shell.surfaces.iter().find(|s| s.role == role && s.on == output && s.node.is_some())?;
        let piece = s.pieces.iter().find(|piece| piece.part.kind == Kind::Clock)?;
        let (node, ink) = (piece.node, piece.part.stops.first()?.color);
        let rect = |node| self.scene.node(node).map(|node| node.rect.at_rest());
        let [frame, tree, line] = [s.node?, self.surfaces.tree_node(&s.surface)?, node].map(rect);
        let (frame, tree, line) = (frame?, tree?, line?);
        let rect = Rect::new(frame.x + tree.x + line.x, frame.y + tree.y + line.y, line.width, line.height);
        let mut content = self.scene.node(node)?.content.clone();
        // A bar with dark letters has them in white below, for the overview.
        let bar = s.parts.iter().find(|part| part.kind == Kind::Frame).and_then(|part| part.stops.first());
        if let (Content::Picture { source, .. }, Some(bar)) = (&mut content, bar) {
            let here = source.at_rest();
            let zoom = here.height / line.height.max(1.);
            *source = Rect::new(here.x, here.y + bar.rect.height * zoom, here.width, here.height).into();
        }
        let shade = if role == Role::Panel { 1. - f64::from(ink.r.max(ink.g).max(ink.b)) } else { 0. };
        Some(Clock { node, content, shade, rect })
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

    /// Shows the lock's surfaces, which were kept back while the desktop could still be seen. The time is there already, and
    /// what is around it comes like this.
    pub(crate) fn show_lock_surfaces(&mut self, opacity: Motion) {
        for s in self.shell.surfaces.iter().filter(|s| s.role == Role::Lock) {
            if let Some(node) = s.node.and_then(|node| self.scene.node_mut(node)) {
                node.visible = true;
            }
            for piece in s.pieces.iter().filter(|piece| piece.part.kind != Kind::Clock) {
                if let Some(node) = self.scene.node_mut(piece.node) {
                    node.opacity = Value::Own(opacity);
                }
            }
        }
    }
}
