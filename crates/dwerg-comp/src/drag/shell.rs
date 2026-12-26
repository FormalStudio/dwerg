//! What the shell has a hand carry: lifted from where it lay, then set down in the rectangle that the shell names or back
//! home.

use std::time::Duration;

use dwerg_anim::{Carry, Over, Sheet, Spring, Way};
use dwerg_layout::{OutputId, Point, Rect};
use dwerg_protocol::server::{
    dwerg_drag_v1::{self, DwergDragV1},
    dwerg_surface_v1::DwergSurfaceV1,
};
use dwerg_scene::{Color, ContentId, Corners, NodeId, Shadow};
use smithay::{
    reexports::wayland_server::{Client, DataInit, DisplayHandle, backend::ClientId, protocol::wl_surface::WlSurface},
    utils::Serial,
    wayland::Dispatch2,
};

use super::{Drag, Home, Party, Phase};
use crate::{State, desktop::Layer, shell::rests_at, surface::surface_size};

/// How long the shell can take to say where a dropped thing goes.
const ANSWER: Duration = Duration::from_secs(1);
/// How long a thing that has arrived waits for the picture that has it in its place.
const HANDOVER: Duration = Duration::from_millis(100);

/// A target, and the point of the picture it is in.
struct Hover {
    object: DwergSurfaceV1,
    root: WlSurface,
    target: u32,
    at: Point,
}

pub(super) struct Thing {
    object: DwergDragV1,
    icon: WlSurface,
    /// The node and the pictures of an icon that was destroyed on the way.
    left: Option<(NodeId, Vec<ContentId>)>,
    /// The middle of the place where it lay, and that place now in the picture of the surface it came from, when the
    /// shell has told.
    home: (f64, f64),
    moved_home: Option<Rect>,
    /// The surface whose next picture has it once it has landed: first the one it came from.
    to: WlSurface,
    over: Option<Hover>,
    /// The output whose layer its node is in.
    on: Option<OutputId>,
}

impl Thing {
    pub fn cancelled(&self) {
        self.object.cancelled();
    }
}

impl Drag {
    fn thing(&self) -> Option<&Thing> {
        match &self.party {
            Party::Shell(thing) => Some(thing),
            Party::App(_) => None,
        }
    }

    fn thing_mut(&mut self) -> Option<&mut Thing> {
        match &mut self.party {
            Party::Shell(thing) => Some(thing),
            Party::App(_) => None,
        }
    }
}

fn middle(rect: Rect) -> (f64, f64) {
    (rect.x + rect.width / 2., rect.y + rect.height / 2.)
}

impl State {
    pub(crate) fn start_drag(
        &mut self,
        object: DwergDragV1,
        icon: WlSurface,
        from: WlSurface,
        hotspot: Point,
        serial: Serial,
    ) {
        let Some((holder, pressed, at)) = self.holder_of(serial, &from) else {
            object.cancelled();
            return object.landed();
        };
        let size = surface_size(&icon).unwrap_or_default();
        let home = (pressed.x - hotspot.x + size.width / 2., pressed.y - hotspot.y + size.height / 2.);
        let (hand, pace) = self.hand_at(at);
        let carry = Carry::lift(self.now(), hand, (pressed.x, pressed.y), &[home], pace);
        let thing = Thing { object, icon, left: None, home, moved_home: None, to: from, over: None, on: None };
        self.lift(Drag::new(Party::Shell(thing), holder, carry));
    }

    fn thing(&self) -> Option<&Thing> {
        self.drag.held.as_ref()?.thing()
    }

    /// Tells the shell what the hand is over, when that is something else than before.
    pub(super) fn look_below_thing(&mut self) {
        let Some(hand) = self.drag.held.as_ref().map(Drag::hand) else { return };
        let over = self.target_at(hand);
        let now = self.now();
        let Some(drag) = &mut self.drag.held else { return };
        let Some(thing) = drag.thing_mut() else { return };
        let what = |over: &Option<Hover>| over.as_ref().map(|over| (over.object.clone(), over.target, over.at));
        if what(&over) == what(&thing.over) {
            return;
        }
        match &over {
            Some(over) => thing.object.over(Some(&over.object), over.target, over.at.x, over.at.y),
            None => thing.object.over(None, 0, 0., 0.),
        }
        let place = if over.is_some() { Over::Place } else { Over::Nothing };
        thing.over = over;
        drag.carry.over(now, place);
    }

    fn target_at(&self, at: Point) -> Option<Hover> {
        let (surface, point) = self.under(at)?;
        let (root, at) = self.surfaces.in_root(&surface, point)?;
        let (object, target) = self.shell_target(&root, at)?;
        Some(Hover { object, root, target, at })
    }

    /// Has the shell say where it goes. False when nothing there takes it.
    pub(super) fn drop_thing(&mut self) -> bool {
        let Some(thing) = self.thing().filter(|thing| thing.over.is_some()) else { return false };
        thing.object.dropped();
        let timer = self.after(ANSWER, Self::fly_home);
        if let Some(drag) = &mut self.drag.held {
            drag.phase = Phase::Dropped(timer);
        }
        true
    }

    pub(super) fn home_of_thing(&self, thing: &Thing) -> Home {
        match thing.moved_home.and_then(|rect| self.shell_part(&thing.to, rect)) {
            Some(rect) if rect.width <= 0. || rect.height <= 0. => Home::Hidden(middle(rect)),
            Some(rect) => Home::At(middle(rect)),
            None => Home::At(thing.home),
        }
    }

    /// The shell's answer to a drop.
    fn finish_drag(&mut self, object: &DwergDragV1, accepted: bool, rect: Rect) {
        let drag = self.drag.held.as_ref().filter(|drag| matches!(drag.phase, Phase::Dropped(_)));
        let Some(thing) = drag.and_then(Drag::thing).filter(|thing| thing.object == *object) else { return };
        if !accepted {
            return self.fly_home();
        }
        let now = self.now();
        let place = thing
            .over
            .as_ref()
            .filter(|_| rect.width > 0. && rect.height > 0.)
            .and_then(|over| Some((over.root.clone(), self.shell_part(&over.root, rect)?)));
        let size = surface_size(&thing.icon).unwrap_or(rect.size());
        let still = self.settings.motion.reduced;
        let Some(drag) = &mut self.drag.held else { return };
        let Some((root, place)) = place else {
            let gone = if still { self.fade(0.) } else { drag.shrink(now, 200) };
            return self.fly(gone, Self::end_drag);
        };
        if let Some(thing) = drag.thing_mut() {
            thing.to = root;
        }
        let fits = (place.width / size.width.max(1.)).min(place.height / size.height.max(1.));
        if still {
            return self.fade_over(middle(place), fits, Self::land);
        }
        drag.fit.pull(now, fits, Spring::with_omega(25.));
        drag.carry.release(now, Way::SetDown, &[middle(place)]);
        let carry = drag.carry;
        self.fly(rests_at(now, |time| carry.has_landed(0, time)), Self::land);
    }

    /// It is in its place, and waits for the picture there that has it.
    pub(super) fn land(&mut self) {
        let timer = self.after(HANDOVER, Self::end_drag);
        if let Some(drag) = &mut self.drag.held {
            drag.phase = Phase::Landed(timer);
        }
        if let Some(thing) = self.thing() {
            thing.object.landed();
        }
    }

    /// A surface of the shell has another picture. One that a thing has just arrived in has it in that picture.
    pub(crate) fn handed_over(&mut self, root: &WlSurface) {
        let landed = self.drag.held.as_ref().is_some_and(|drag| matches!(drag.phase, Phase::Landed(_)));
        if landed && self.thing().is_some_and(|thing| thing.to == *root) {
            self.end_drag();
        }
    }

    pub(super) fn thing_ends(&mut self, thing: Thing, has_landed: bool) {
        if !has_landed {
            thing.object.landed();
        }
        let node = self.node_of_thing(&thing);
        if let Some((node, pictures)) = thing.left {
            self.scene.remove(node);
            pictures.into_iter().for_each(|id| self.remove_picture(id));
        } else if let Some(node) = node.and_then(|node| self.scene.node_mut(node)) {
            node.visible = false;
        }
    }

    fn node_of_thing(&self, thing: &Thing) -> Option<NodeId> {
        thing.left.as_ref().map(|(node, _)| *node).or_else(|| self.shell_node(&thing.icon))
    }

    /// A surface of the shell with this node is destroyed. The last picture of an icon goes on being carried, and then the
    /// node is not the surface's any more.
    pub(crate) fn icon_left(&mut self, root: &WlSurface, node: NodeId) -> bool {
        if self.thing().is_none_or(|thing| thing.icon != *root) {
            return false;
        }
        let pictures = self.leave_tree(root);
        if let Some(thing) = self.drag.held.as_mut().and_then(Drag::thing_mut) {
            thing.left = Some((node, pictures));
        }
        true
    }

    pub(super) fn pose_thing(&mut self, on: OutputId, sheet: Sheet, fit: f64, opacity: f64) {
        let Some(thing) = self.thing() else { return };
        let (id, before) = (self.node_of_thing(thing), thing.on);
        let place = self.outputs.rect(on).zip(self.desktop.layer(on, Layer::Drag));
        let (Some(id), Some((output, layer))) = (id, place) else { return };
        if before != Some(on) {
            self.scene.reparent(id, layer);
        }
        if let Some(thing) = self.drag.held.as_mut().and_then(Drag::thing_mut) {
            thing.on = Some(on);
        }
        let Some(node) = self.scene.node_mut(id) else { return };
        let size = node.rect.at_rest();
        node.rect.x = (sheet.x - output.x - size.width / 2.).into();
        node.rect.y = (sheet.y - output.y - size.height / 2.).into();
        node.transform.scale = (sheet.scale * fit).into();
        node.opacity = opacity.into();
        let color = Color { a: (0.55 * sheet.height) as f32, ..Color::default() };
        let shadow = Shadow { offset: 18. * sheet.height, blur: 30. * sheet.height, spread: 0., color };
        // That of a picture with another outline than its corners would be a box around it.
        let round = node.radius != Corners::from(0.);
        node.shadows = round.then(|| shadow.into()).into_iter().collect();
        node.visible = true;
    }
}

pub(crate) struct Object;

impl Dispatch2<DwergDragV1, State> for Object {
    fn request(
        &self,
        state: &mut State,
        _: &Client,
        object: &DwergDragV1,
        request: dwerg_drag_v1::Request,
        _: &DisplayHandle,
        _: &mut DataInit<'_, State>,
    ) {
        match request {
            dwerg_drag_v1::Request::Finish { accepted, x, y, width, height } => {
                state.finish_drag(object, accepted != 0, Rect::new(x, y, width, height));
            }
            dwerg_drag_v1::Request::SetHome { x, y, width, height } => {
                let thing = state.drag.held.as_mut().and_then(Drag::thing_mut);
                if let Some(thing) = thing.filter(|thing| thing.object == *object) {
                    thing.moved_home = Some(Rect::new(x, y, width, height));
                }
            }
            _ => {}
        }
    }

    fn destroyed(&self, state: &mut State, _: ClientId, object: &DwergDragV1) {
        if state.drags() && state.thing().is_some_and(|thing| thing.object == *object) {
            state.fly_home();
        }
    }
}
