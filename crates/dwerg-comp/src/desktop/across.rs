//! What the other outputs show of a free window that lies across the edge of its own.

use std::collections::BTreeMap;

use dwerg_anim::Motion;
use dwerg_layout::{Output, OutputId, Rect, WindowId};
use dwerg_scene::{Content, Node, NodeId, Scene, Value};

use super::DesktopState;
use crate::{State, strip::Part};

/// How far the overview has come when a window is seen on its own output only.
const GONE: f64 = 0.2;

impl DesktopState {
    /// The copies of a window must show the same last frames as the window itself.
    pub(crate) fn leave_spread(&mut self, id: WindowId) -> Vec<NodeId> {
        self.across.remove(&id).into_iter().flat_map(BTreeMap::into_values).collect()
    }

    /// The outputs that a window lies on beside its own.
    pub(crate) fn beyond(&self, id: WindowId) -> Vec<OutputId> {
        self.across.get(&id).into_iter().flat_map(BTreeMap::keys).copied().collect()
    }

    /// The windows of other outputs that lie on this one as well.
    pub(crate) fn guests(&self, output: OutputId) -> impl Iterator<Item = WindowId> {
        self.across.iter().filter(move |(_, nodes)| nodes.contains_key(&output)).map(|(id, _)| *id)
    }

    pub(super) fn spread_all(&mut self, scene: &mut Scene) {
        let gone = self.across.extract_if(.., |id, _| !self.windows.contains_key(id));
        gone.flat_map(|(_, nodes)| nodes.into_values()).for_each(|node| scene.remove(node));
        self.windows.keys().copied().collect::<Vec<_>>().into_iter().for_each(|id| self.spread(scene, id));
    }

    /// Has the other outputs show their parts of a window.
    pub(super) fn spread(&mut self, scene: &mut Scene, id: WindowId) {
        let before = self.across.remove(&id).unwrap_or_default();
        let mut nodes = BTreeMap::new();
        for output in self.layout.outputs() {
            let known = before.get(&output.id).copied().filter(|node| scene.node(*node).is_some());
            nodes.extend(self.part(scene, id, output, known).map(|node| (output.id, node)));
        }
        let left = before.into_iter().filter(|(on, _)| !nodes.contains_key(on));
        left.for_each(|(_, node)| scene.remove(node));
        if !nodes.is_empty() {
            self.across.insert(id, nodes);
        }
    }

    /// The node of a window on another output than its own, a new one if it had none, or none when it does not lie there.
    fn part(&self, scene: &mut Scene, id: WindowId, on: &Output, known: Option<NodeId>) -> Option<NodeId> {
        let own = self.windows.get(&id).filter(|shown| shown.output != on.id)?;
        // A dialog of a column is where that is, also when that is past the end of its output.
        if own.part != Part::None && !self.seen.contains_key(&id) {
            return None;
        }
        let rect = self.seen(id).filter(|_| self.layout.is_visible(id) && !self.layout.is_placed(id))?.rect;
        let Rect { x, y, width, height } = on.rect;
        if rect.x >= x + width || rect.x + rect.width <= x || rect.y >= y + height || rect.y + rect.height <= y {
            return None;
        }
        let active = self.layout.active_workspace(on.id)?;
        let parent = self.screens.get(&on.id)?.spaces.iter().find(|space| space.id == active)?.nodes[own.layer];
        let content = Content::Same(own.node);
        let node = match known {
            Some(node) => node,
            None => scene.insert(parent, Node::new(Rect::default(), Content::None))?,
        };
        scene.reparent(node, parent);
        let snap = scene.node(own.node)?.snap;
        let entry = scene.node_mut(node)?;
        entry.snap = snap;
        entry.rect = Rect { x: rect.x - x, y: rect.y - y, ..rect }.into();
        entry.content = content;
        let stops = vec![(0., Motion::at(1.)), (GONE, Motion::at(0.))];
        entry.opacity = Value::Shared { progress: self.overview, stops };
        let stacked = self.layout.stacked_with(active, id);
        let mut over = stacked.iter().skip_while(|other| **other != id).filter_map(|other| self.windows.get(other));
        let over = over.find(|other| (other.workspace, other.layer) == (active, own.layer));
        scene.restack(node, over.map(|other| other.node));
        Some(node)
    }
}

impl State {
    /// The user has put a window where it is, so it is on every output that it lies on. One that got there by itself is on
    /// its own only: Wine takes a neighbour that a window touches for the screen to fill.
    pub(crate) fn window_put(&mut self, id: WindowId) {
        if let Some(root) = self.xdg.surface(id).cloned() {
            self.tree_spreads(&root, self.desktop.beyond(id));
        }
    }
}
