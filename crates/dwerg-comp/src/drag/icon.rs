//! The pictures that an app gives to a drag: surfaces with a role of their own. The one of `wl_data_device` hangs from the hand
//! by the point that the app calls its hotspot, and one of a thing by its middle. They are seen on every display they touch.

use std::collections::BTreeMap;

use dwerg_anim::{Carry, Curve, Hand, Motion, Pace, Spring, Style, Time, Way};
use dwerg_layout::{OutputId, Point, Rect, Size};
use dwerg_scene::{Content, ContentId, Node, NodeId, Snap};
use smithay::{
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    wayland::compositor::{SurfaceAttributes, is_sync_subsurface, with_states},
};

use super::{Drag, Party, app::Parcel, middle};
use crate::{
    State,
    desktop::Layer,
    surface::{root_of, surface_size, tree_bounds},
};

/// A hand that is slower rests, in points in a second.
const RESTS: f64 = 5.;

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
    /// It is that of a thing, whose size is said apart from it.
    is_item: bool,
    /// The width and the height that it has now, when they are not its own.
    size: Option<[Motion; 2]>,
    /// Its size as a share of that, and its opacity. One that has no place goes into nothing by itself.
    fit: Motion,
    opacity: Motion,
    /// The app shows it now.
    pub is_gone: bool,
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
        Self {
            surface,
            corner,
            bounds,
            carriers: BTreeMap::new(),
            holder: None,
            left: None,
            is_item: false,
            size: None,
            fit: Motion::at(1.),
            opacity: Motion::at(1.),
            is_gone: false,
        }
    }

    /// One that an app has put by the hand itself, with its corner there. What it shows is looked for later.
    fn put(surface: WlSurface, corner: Point) -> Self {
        Self { corner, bounds: Rect::default(), ..Self::new(surface) }
    }

    /// The picture of a thing, which covers this much where that lies.
    pub fn of_item(surface: WlSurface, size: Size) -> Self {
        let size = Some([Motion::at(size.width), Motion::at(size.height)]);
        let mut icon = Self { is_item: true, size, ..Self::new(surface) };
        icon.is_drawn();
        icon
    }

    /// Its surface was drawn again.
    fn is_drawn(&mut self) {
        let by = moved(&self.surface);
        self.corner = Point::new(self.corner.x + by.x, self.corner.y + by.y);
        if self.is_item {
            let size = surface_size(&self.surface).unwrap_or_default();
            self.corner = Point::new(-size.width / 2., -size.height / 2.);
        }
        self.bounds = bounds(&self.surface, self.corner);
    }

    /// The width and the height that count as its own.
    fn own(&self) -> [f64; 2] {
        if self.is_item { [-2. * self.corner.x, -2. * self.corner.y] } else { [self.bounds.width, self.bounds.height] }
    }

    /// Its size as a share of its own when it covers this much.
    fn share(&self, covers: [f64; 2]) -> f64 {
        let [width, height] = self.own();
        if width <= 0. || height <= 0. { 1. } else { (covers[0] / width).min(covers[1] / height) }
    }

    /// Has it cover a rectangle at the end of its way, and says where the point is then that it hangs by.
    pub fn fits(&mut self, now: Time, rect: Rect, way: Way, still: bool) -> (f64, f64) {
        let to = [rect.width, rect.height];
        let own = self.own();
        let size = self.size.get_or_insert(own.map(Motion::at));
        let spring = Spring::with_omega(if way == Way::Home { 16.5 } else { 25. });
        for (motion, to) in size.iter_mut().zip(to).chain([(&mut self.fit, 1.), (&mut self.opacity, 1.)]) {
            if still { motion.jump(to) } else { motion.pull(now, to, spring) }
        }
        let ((x, y), share) = (middle(rect), self.share(to));
        let (right, down) = if self.is_item { (0., 0.) } else { middle(self.bounds) };
        (x - right * share, y - down * share)
    }

    /// Has it go into nothing at the end of its way.
    pub fn vanishes(&mut self, now: Time, still: bool) {
        let style = Style::new(240, Curve::EaseOutQuad);
        if still {
            self.opacity.jump(0.);
        } else {
            self.opacity.to(now, 0., style);
            self.fit.to(now, 0.3, style);
        }
    }

    /// Has it get its own size again.
    pub fn is_itself(&mut self, now: Time) {
        let own = self.own();
        for (motion, own) in self.size.iter_mut().flatten().zip(own) {
            motion.pull(now, own, Spring::MOVE);
        }
        self.fit.pull(now, 1., Spring::MOVE);
        self.opacity.pull(now, 1., Spring::MOVE);
    }

    /// Its scale and its opacity, and whether they stay.
    fn look(&self, time: Time) -> (f64, f64, bool) {
        let share = self.size.map_or(1., |size| self.share(size.map(|motion| motion.sample(time).value)));
        let mut motions = self.size.iter().flatten().chain([&self.fit, &self.opacity]);
        let opacity = if self.is_gone { 0. } else { self.opacity.sample(time).value };
        (share * self.fit.sample(time).value, opacity, motions.all(|motion| motion.is_settled(time)))
    }
}

impl Drag {
    pub(super) fn parcel(&self) -> Option<&Parcel> {
        match &self.party {
            Party::App(parcel) => Some(parcel),
            Party::Shell(_) => None,
        }
    }

    pub(super) fn parcel_mut(&mut self) -> Option<&mut Parcel> {
        match &mut self.party {
            Party::App(parcel) => Some(parcel),
            Party::Shell(_) => None,
        }
    }

    pub(super) fn pictures_mut(&mut self) -> &mut [Icon] {
        self.parcel_mut().map_or(&mut [], |parcel| &mut parcel.pictures)
    }
}

impl State {
    fn icon(&self, number: usize) -> Option<&Icon> {
        self.parcel()?.pictures.get(number)
    }

    fn icon_mut(&mut self, number: usize) -> Option<&mut Icon> {
        self.parcel_mut()?.pictures.get_mut(number)
    }

    /// Which picture of what an app has a hand carry a surface is.
    fn icon_of(&self, surface: &WlSurface) -> Option<usize> {
        self.parcel()?.pictures.iter().position(|icon| icon.surface == *surface)
    }

    /// Whether a surface is a picture of what an app has a hand carry.
    pub(crate) fn is_icon(&self, surface: &WlSurface) -> bool {
        self.icon_of(surface).is_some()
    }

    /// The display that a picture is on: until it has been shown that of the hand.
    pub(crate) fn output_of_icon(&self, surface: &WlSurface) -> Option<OutputId> {
        let icon = self.icon(self.icon_of(surface)?)?;
        icon.holder.map(|(on, _)| on).or_else(|| self.output_at(self.drag.held.as_ref()?.hand()))
    }

    /// A surface was committed. What its synchronized subsurfaces have committed comes right before it, and is measured
    /// with it.
    pub(crate) fn commit_icon(&mut self, surface: &WlSurface) {
        if is_sync_subsurface(surface) {
            return;
        }
        let root = root_of(surface);
        let Some(number) = self.icon_of(&root) else { return };
        let still = self.settings.motion.reduced;
        let Some(icon) = self.icon_mut(number) else { return };
        let before = icon.bounds;
        icon.is_drawn();
        let (corner, comes) = (icon.corner, before.width <= 0. && icon.bounds.width > 0.);
        self.move_tree(&root, corner);
        if !comes || number > 0 || still {
            return;
        }
        // It has not been seen yet, and begins where it lies.
        let carry = self.drag.held.as_ref().filter(|drag| drag.is_held()).and_then(|drag| {
            let hand = *drag.carry.hand();
            Some(self.carry_of(drag.parcel()?, hand, Default::default()))
        });
        if let Some((carry, drag)) = carry.zip(self.drag.held.as_mut()) {
            drag.carry = carry;
            self.forget_verdict();
        }
    }

    /// Whether an X11 app drags something and has shown no picture of that yet.
    pub(crate) fn wants_x11_picture(&self) -> bool {
        self.x11_drags() && self.parcel().is_some_and(|parcel| parcel.pictures.is_empty())
    }

    /// Has the picture of a drag hang from the hand, which it is put by with its corner here on the desktop.
    pub(crate) fn hang_picture(&mut self, surface: WlSurface, corner: Point) {
        let Some(hand) = self.drag.held.as_ref().map(Drag::hand) else { return };
        let Some(parcel) = self.parcel_mut() else { return };
        parcel.pictures.push(Icon::put(surface.clone(), Point::new(corner.x - hand.x, corner.y - hand.y)));
        self.commit_icon(&surface);
        self.redraw_all();
    }

    /// An app has moved the picture after the hand by itself. That comes late, so it says where the picture hangs only when
    /// the hand rests.
    pub(crate) fn picture_moved(&mut self, surface: &WlSurface, corner: Point) {
        let now = self.now();
        let Some(drag) = self.drag.held.as_ref().filter(|drag| drag.is_held()) else { return };
        let ((x, y), hand) = (drag.carry.hand().speed(now), drag.hand());
        if x.hypot(y) > RESTS {
            return;
        }
        let Some(number) = self.icon_of(surface) else { return };
        if let Some(icon) = self.icon_mut(number) {
            icon.corner = Point::new(corner.x - hand.x, corner.y - hand.y);
        }
        self.commit_icon(surface);
        self.redraw_all();
    }

    /// The motion of what an app gives, from its beginning: lifted from where it lies, or hung into the hand.
    pub(super) fn carry_of(&self, parcel: &Parcel, hand: Hand, pace: Pace) -> Carry {
        let now = self.now();
        let middles = parcel.load.as_ref().and_then(|load| self.middles(load, &parcel.origin));
        let Some(middles) = middles else { return Carry::hang(now, hand, pace) };
        Carry::lift(now, hand, (parcel.pressed.x, parcel.pressed.y), &middles, pace)
    }

    /// A surface is destroyed. The last picture of an icon goes on being carried: many apps let go of it as soon as they
    /// hear how the drag went.
    pub(crate) fn icon_lost(&mut self, surface: &WlSurface) {
        let Some(number) = self.icon_of(surface) else { return };
        let pictures = self.leave_tree(surface);
        if let Some(icon) = self.icon_mut(number) {
            icon.left.get_or_insert_default().extend(pictures);
        }
    }

    /// Has the tree of the icon in the carrier of a display, and one carrier on each of the others.
    fn lay_icon(&mut self, number: usize, on: OutputId) {
        let Some(icon) = self.icon_mut(number) else { return };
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
            if let Some(icon) = self.icon_mut(number) {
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
        if let Some(icon) = self.icon_mut(number) {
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

    /// Puts the pictures where they are at a moment, and says whether they stay as they are.
    pub(super) fn pose_pictures(&mut self, time: Time, fit: f64, opacity: f64) -> bool {
        let mut still = true;
        // The first lies on the others.
        for number in (0..self.parcel().map_or(0, |parcel| parcel.pictures.len())).rev() {
            let Some((drag, icon)) = self.drag.held.as_ref().zip(self.icon(number)) else { continue };
            let sheet = drag.carry.sheet(number, time);
            let (scale, own, stays) = icon.look(time);
            still &= stays;
            let at = Point::new(sheet.x, sheet.y);
            let before = icon.holder.map(|(on, _)| on).filter(|on| self.outputs.rect(*on).is_some());
            let Some(on) = self.output_at(at).or(before).or_else(|| self.output_at(drag.hand())) else { continue };
            self.pose_icon(number, on, at, sheet.scale * fit * scale, opacity * own);
        }
        still
    }

    /// Puts the hotspot at a point of the desktop, and has the picture get smaller around it.
    fn pose_icon(&mut self, number: usize, on: OutputId, at: Point, scale: f64, opacity: f64) {
        let Some(icon) = self.icon(number) else { return };
        let there = |(output, node): (OutputId, NodeId)| output == on && self.scene.node(node).is_some();
        if !icon.holder.is_some_and(there) || icon.carriers.len() != self.outputs.ids().len() {
            self.lay_icon(number, on);
        }
        let Some(icon) = self.icon(number) else { return };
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
