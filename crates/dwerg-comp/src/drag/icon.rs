//! The picture that an app gives to a drag: a surface with a role of its own, which hangs from the hand by the point that the
//! app calls its hotspot. It is seen on every display that it touches.

use std::collections::BTreeMap;

use dwerg_anim::Carry;
use dwerg_layout::{OutputId, Point, Rect};
use dwerg_scene::{Content, ContentId, Node, NodeId, Snap};
use smithay::{
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    wayland::compositor::{SurfaceAttributes, with_states},
};

use super::{Drag, Party};
use crate::{
    State,
    desktop::Layer,
    surface::{root_of, tree_bounds},
};

pub(super) struct Icon {
    surface: WlSurface,
    /// Its corner, from the hotspot.
    corner: Point,
    /// All that it shows, from there as well.
    bounds: Rect,
    /// What has it on each display, with the corner at the hotspot.
    carriers: BTreeMap<OutputId, NodeId>,
    /// The display whose carrier has the surface's tree, and the node in it that holds that. The others show the same.
    holder: Option<(OutputId, NodeId)>,
    /// The pictures of a surface that was destroyed on the way.
    left: Option<Vec<ContentId>>,
}

/// How far the hotspot was moved with the commits so far.
fn moved(surface: &WlSurface) -> Point {
    let by = with_states(surface, |states| {
        states.cached_state.get::<SurfaceAttributes>().current().buffer_delta.take().unwrap_or_default()
    });
    Point::new(by.x.into(), by.y.into())
}

fn bounds(surface: &WlSurface, corner: Point) -> Rect {
    let all = tree_bounds(surface);
    Rect { x: all.x + corner.x, y: all.y + corner.y, ..all }
}

impl Icon {
    pub fn new(surface: WlSurface) -> Self {
        let corner = moved(&surface);
        let bounds = bounds(&surface, corner);
        Self { surface, corner, bounds, carriers: BTreeMap::new(), holder: None, left: None }
    }
}

impl Drag {
    fn icon(&self) -> Option<&Icon> {
        match &self.party {
            Party::App(parcel) => parcel.icon.as_ref(),
            Party::Shell(_) => None,
        }
    }
}

impl State {
    fn icon(&self) -> Option<&Icon> {
        self.drag.held.as_ref()?.icon()
    }

    fn icon_mut(&mut self) -> Option<&mut Icon> {
        match &mut self.drag.held.as_mut()?.party {
            Party::App(parcel) => parcel.icon.as_mut(),
            Party::Shell(_) => None,
        }
    }

    /// Whether a surface is the picture of what an app has a hand carry.
    pub(crate) fn is_icon(&self, surface: &WlSurface) -> bool {
        self.icon().is_some_and(|icon| icon.surface == *surface)
    }

    /// The display it is on: that of the hand.
    pub(crate) fn output_of_icon(&self) -> Option<OutputId> {
        let icon = self.icon()?;
        icon.holder.map(|(on, _)| on).or_else(|| self.output_at(self.drag.held.as_ref()?.hand()))
    }

    /// A surface was committed.
    pub(crate) fn commit_icon(&mut self, surface: &WlSurface) {
        let Some(root) = self.icon().map(|icon| icon.surface.clone()) else { return };
        if root_of(surface) != root {
            return;
        }
        let by = if *surface == root { moved(&root) } else { Point::default() };
        let (now, still) = (self.now(), self.settings.motion.reduced);
        let Some(icon) = self.icon_mut() else { return };
        icon.corner = Point::new(icon.corner.x + by.x, icon.corner.y + by.y);
        let (before, corner) = (icon.bounds, icon.corner);
        icon.bounds = bounds(&root, corner);
        let comes = before.width <= 0. && icon.bounds.width > 0.;
        self.move_tree(&root, corner);
        if let Some(drag) = self.drag.held.as_mut().filter(|drag| comes && drag.is_held() && !still) {
            drag.carry = Carry::hang(now, *drag.carry.hand(), Default::default());
            self.forget_verdict();
        }
    }

    /// A surface is destroyed. The last picture of an icon goes on being carried: many apps let go of it as soon as they
    /// hear how the drag went.
    pub(crate) fn icon_lost(&mut self, surface: &WlSurface) {
        if !self.is_icon(surface) {
            return;
        }
        let pictures = self.leave_tree(surface);
        if let Some(icon) = self.icon_mut() {
            icon.left.get_or_insert_default().extend(pictures);
        }
    }

    /// Has the tree of the icon in the carrier of a display, and one carrier on each of the others.
    fn lay_icon(&mut self, on: OutputId) {
        let Some(icon) = self.icon_mut() else { return };
        let (mut carriers, holder, surface) = (std::mem::take(&mut icon.carriers), icon.holder, icon.surface.clone());
        let (corner, is_left) = (icon.corner, icon.left.is_some());
        carriers.retain(|_, node| self.scene.node(*node).is_some());
        for output in self.outputs.ids() {
            if carriers.contains_key(&output) {
                continue;
            }
            let node =
                Node { group: true, snap: Snap::Size, visible: false, ..Node::new(Rect::default(), Content::None) };
            let layer = self.desktop.layer(output, Layer::Drag);
            carriers.extend(layer.and_then(|layer| self.scene.insert(layer, node)).map(|node| (output, node)));
        }
        let Some(own) = carriers.get(&on).copied() else {
            if let Some(icon) = self.icon_mut() {
                icon.carriers = carriers;
            }
            return;
        };
        // The one before goes with its display.
        let known = holder.filter(|(_, node)| self.scene.node(*node).is_some());
        let node = match known {
            Some((_, node)) => {
                self.scene.reparent(node, own);
                Some(node)
            }
            None => self.scene.insert(own, Node::new(Rect::default(), Content::None)),
        };
        for (output, carrier) in &carriers {
            if let Some(entry) = self.scene.node_mut(*carrier) {
                entry.content = node.filter(|_| *output != on).map_or(Content::None, Content::Same);
            }
        }
        if let Some(icon) = self.icon_mut() {
            (icon.carriers, icon.holder) = (carriers, node.map(|node| (on, node)));
        }
        let Some(node) = node.filter(|_| !is_left) else { return };
        if known.is_none() {
            self.drop_tree(&surface);
            self.show_tree(&surface, node);
            self.move_tree(&surface, corner);
        }
        self.tree_on_output(&surface);
    }

    /// Puts the hotspot at a point of the desktop, and has the picture get smaller around it.
    pub(super) fn pose_icon(&mut self, on: OutputId, at: Point, scale: f64, opacity: f64) {
        let Some(icon) = self.icon() else { return };
        let there = |(output, node): (OutputId, NodeId)| output == on && self.scene.node(node).is_some();
        if !icon.holder.is_some_and(there) || icon.carriers.len() != self.outputs.ids().len() {
            self.lay_icon(on);
        }
        let Some(icon) = self.icon() else { return };
        let Rect { x, y, width, height } = icon.bounds;
        for (output, node) in icon.carriers.clone() {
            let Some(rect) = self.outputs.rect(output) else { continue };
            let (left, top) = (at.x - rect.x, at.y - rect.y);
            let touches = |from: f64, length: f64, of: f64| from < of && from + length > 0. && length > 0.;
            let is_seen = touches(left + x * scale, width * scale, rect.width)
                && touches(top + y * scale, height * scale, rect.height);
            if let Some(node) = self.scene.node_mut(node) {
                node.rect = Rect::new(left, top, 0., 0.).into();
                node.transform.scale = scale.into();
                node.opacity = opacity.into();
                node.visible = is_seen;
            }
        }
    }

    pub(super) fn icon_ends(&mut self, icon: Icon) {
        match icon.left {
            Some(pictures) => pictures.into_iter().for_each(|id| self.remove_picture(id)),
            None => self.drop_tree(&icon.surface),
        }
        icon.carriers.into_values().for_each(|node| self.scene.remove(node));
    }
}
