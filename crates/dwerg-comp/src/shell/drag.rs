//! What the shell has the pointer carry: lifted from where it lay, under the hand while it is held, then set down in the
//! rectangle the shell names or back home. The shell commits nothing on the way.

use std::time::Duration;

use dwerg_anim::{Carry, Curve, Hand, Motion, Over, Pace, Spring, Style, Time, Way};
use dwerg_layout::{OutputId, Point, Rect};
use dwerg_protocol::server::{
    dwerg_drag_v1::{self, DwergDragV1},
    dwerg_surface_v1::DwergSurfaceV1,
};
use dwerg_scene::{Color, ContentId, Corners, NodeId, Shadow};
use smithay::{
    backend::input::TouchSlot,
    reexports::wayland_server::{
        Client, DataInit, DisplayHandle, Resource, backend::ClientId, protocol::wl_surface::WlSurface,
    },
    utils::{SERIAL_COUNTER, Serial},
    wayland::Dispatch2,
};

use super::{motion::rests_at, opens};
use crate::{State, TimerId, desktop::Layer};

/// How long the shell can take to say where a dropped thing goes.
const ANSWER: Duration = Duration::from_secs(1);
/// How long a thing that has arrived waits for the picture that has it in its place.
const HANDOVER: Duration = Duration::from_millis(100);

/// Where a drag can be let go, in the picture of a surface.
#[derive(Clone, Copy, Debug)]
pub(super) struct Target {
    pub id: u32,
    pub rect: Rect,
}

/// What holds the thing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Holder {
    Button(u32),
    Finger(TouchSlot),
}

enum Phase {
    Held,
    /// Let go over a target, and the shell has not said where it goes.
    Dropped(TimerId),
    Flying(TimerId),
    /// In its place, until the picture there has it.
    Landed(TimerId),
}

/// A target, and the point of the picture it is in.
struct Hover {
    object: DwergSurfaceV1,
    root: WlSurface,
    target: u32,
    at: Point,
}

pub(super) struct Drag {
    object: DwergDragV1,
    icon: WlSurface,
    /// The node and the pictures of an icon that was destroyed on the way.
    left: Option<(NodeId, Vec<ContentId>)>,
    holder: Holder,
    carry: Carry,
    /// The middle of the place where it lay, and that place now in the picture of the surface it came from, when the
    /// shell has told.
    home: (f64, f64),
    moved_home: Option<Rect>,
    /// The surface whose next picture has it once it has landed: first the one it came from.
    to: WlSurface,
    /// Its size as a share of what the hand gives it, so that it fits where it is set down.
    fit: Motion,
    opacity: Motion,
    over: Option<Hover>,
    phase: Phase,
    /// The output whose layer its node is in.
    on: Option<OutputId>,
}

impl Drag {
    /// Has it go into nothing, and says when it has.
    fn shrink(&mut self, now: Time, ms: u32) -> Time {
        let style = Style::new(ms, Curve::EaseOutQuad);
        self.opacity.to(now, 0., style);
        self.fit.to(now, 0.3, style);
        now + style.duration
    }
}

fn middle(rect: Rect) -> (f64, f64) {
    (rect.x + rect.width / 2., rect.y + rect.height / 2.)
}

impl State {
    pub(super) fn start_drag(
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
        self.end_drag();
        let now = self.now();
        let size = crate::surface::surface_size(&icon).unwrap_or_default();
        let home = (pressed.x - hotspot.x + size.width / 2., pressed.y - hotspot.y + size.height / 2.);
        let pace = if self.settings.motion.reduced { Pace::OFF } else { Pace::default() };
        let carry = Carry::lift(now, Hand::at(now, at.x, at.y), (pressed.x, pressed.y), &[home], pace);
        self.shell.drag = Some(Drag {
            object,
            icon,
            left: None,
            holder,
            carry,
            home,
            moved_home: None,
            to: from,
            fit: Motion::at(1.),
            opacity: Motion::at(1.),
            over: None,
            phase: Phase::Held,
            on: None,
        });
        self.take_hand(holder);
        self.redraw_all();
    }

    /// The button or the finger that went down with a serial, where that was, and where it is now. None when it did not go
    /// down on a surface of the client that `asks`.
    pub(crate) fn holder_of(&self, serial: Serial, asks: &WlSurface) -> Option<(Holder, Point, Point)> {
        let own = |on: Option<&WlSurface>| on.is_some_and(|on| on.id().same_client_as(&asks.id()));
        let pointer = self.seats.pointer_handle().filter(|pointer| pointer.has_grab(serial));
        if let Some(start) = pointer.and_then(|pointer| pointer.grab_start_data()) {
            if !own(start.focus.as_ref().map(|(surface, _)| surface)) {
                return None;
            }
            return Some((
                Holder::Button(start.button),
                Point::new(start.location.x, start.location.y),
                self.pointer(),
            ));
        }
        self.finger_of(serial).filter(|(_, _, on)| own(*on)).map(|(finger, at, _)| (Holder::Finger(finger), at, at))
    }

    /// The surfaces hear no more of a hand that holds something from now on. What that is has to be known before.
    pub(crate) fn take_hand(&mut self, holder: Holder) {
        match (holder, self.seats.pointer_handle()) {
            (Holder::Button(_), Some(pointer)) => {
                pointer.unset_grab(self, SERIAL_COUNTER.next_serial(), self.input_time());
            }
            (Holder::Button(_), None) => {}
            (Holder::Finger(_), _) => self.lose_fingers(),
        }
        self.refresh_pointer();
        self.look_below_pointer();
        if matches!(holder, Holder::Button(_)) {
            self.swallow_buttons();
        }
    }

    /// Whether something is held, so that no surface hears of the pointer.
    pub(crate) fn drags(&self) -> bool {
        self.shell.drag.as_ref().is_some_and(|drag| matches!(drag.phase, Phase::Held | Phase::Dropped(_)))
    }

    /// Whether this button or finger holds something.
    pub(crate) fn holds(&self, holder: Holder) -> bool {
        self.shell.drag.as_ref().is_some_and(|drag| drag.holder == holder && matches!(drag.phase, Phase::Held))
    }

    /// Whether a button of the pointer holds something.
    pub(crate) fn pointer_holds(&self) -> bool {
        self.shell.drag.as_ref().is_some_and(|drag| matches!(drag.holder, Holder::Button(_)))
    }

    /// Where the hand is that holds something.
    pub(crate) fn object_held_at(&self) -> Option<Point> {
        let drag = self.shell.drag.as_ref().filter(|drag| matches!(drag.phase, Phase::Held))?;
        let (x, y) = drag.carry.hand().position();
        Some(Point::new(x, y))
    }

    /// The hand went somewhere else.
    pub(crate) fn drag_moved(&mut self, to: Point) {
        let now = self.now();
        if let Some(drag) = self.shell.drag.as_mut().filter(|drag| matches!(drag.phase, Phase::Held)) {
            drag.carry.moved(now, to.x, to.y);
            self.refresh_pointer();
            self.redraw_all();
        }
    }

    /// Tells the shell what the hand is over, when that is something else than before.
    pub(crate) fn look_below_drag(&mut self) {
        let Some(drag) = self.shell.drag.as_ref().filter(|drag| matches!(drag.phase, Phase::Held)) else { return };
        let hand = drag.carry.hand().position();
        let over = self.target_at(Point::new(hand.0, hand.1));
        let now = self.now();
        let Some(drag) = &mut self.shell.drag else { return };
        let what = |over: &Option<Hover>| over.as_ref().map(|over| (over.object.clone(), over.target, over.at));
        if what(&over) == what(&drag.over) {
            return;
        }
        match &over {
            Some(over) => drag.object.over(Some(&over.object), over.target, over.at.x, over.at.y),
            None => drag.object.over(None, 0, 0., 0.),
        }
        drag.carry.over(now, if over.is_some() { Over::Place } else { Over::Nothing });
        drag.over = over;
    }

    fn target_at(&self, at: Point) -> Option<Hover> {
        let (surface, point) = self.under(at)?;
        let (root, at) = self.surfaces.in_root(&surface, point)?;
        let s = &self.shell.surfaces[self.shell.index(&root)?];
        let target = s.targets.iter().rfind(|target| target.rect.contains(at))?;
        Some(Hover { object: s.object.clone(), root, target: target.id, at })
    }

    /// The button or the finger that held it was lifted.
    pub(crate) fn drop_drag(&mut self) {
        let Some(drag) = &mut self.shell.drag else { return };
        if drag.over.is_none() {
            self.cancel_drag();
            return;
        }
        drag.object.dropped();
        let timer = self.after(ANSWER, Self::fly_home);
        if let Some(drag) = &mut self.shell.drag {
            drag.phase = Phase::Dropped(timer);
        }
    }

    /// Ends a drag before the drop. False when nothing is held.
    pub(crate) fn cancel_drag(&mut self) -> bool {
        let Some(drag) = self.shell.drag.as_ref().filter(|drag| matches!(drag.phase, Phase::Held)) else {
            return false;
        };
        drag.object.cancelled();
        self.fly_home();
        true
    }

    /// Whatever is held goes back, a window as well. False when nothing is.
    pub(crate) fn empty_hands(&mut self) -> bool {
        self.cancel_drag() | self.return_window()
    }

    fn fly_home(&mut self) {
        let now = self.now();
        let still = self.settings.motion.reduced;
        let Some(drag) = &self.shell.drag else { return };
        let told = drag.moved_home.and_then(|rect| self.on_desktop(&drag.to, rect));
        let home = told.map_or(drag.home, middle);
        let hidden = told.is_some_and(|rect| rect.width <= 0. || rect.height <= 0.);
        let Some(drag) = &mut self.shell.drag else { return };
        match (still, hidden) {
            (true, true) => {
                let gone = self.fade(0.);
                self.fly(gone, Self::end_drag);
            }
            (true, false) => self.fade_over(home, 1., Self::land),
            (false, true) => {
                drag.carry.release(now, Way::Home, &[home]);
                let gone = drag.shrink(now, 240);
                self.fly(gone, Self::end_drag);
            }
            (false, false) => {
                drag.carry.release(now, Way::Home, &[home]);
                let carry = drag.carry;
                self.fly(rests_at(now, |time| carry.has_landed(0, time)), Self::land);
            }
        }
    }

    /// Where a rectangle of the picture of a surface of the shell is.
    fn on_desktop(&self, root: &WlSurface, rect: Rect) -> Option<Rect> {
        let (corner, inside) = (self.shell_rect(root)?, self.in_frame(self.shell.index(root)?, rect));
        Some(Rect::new(corner.x + inside.x, corner.y + inside.y, rect.width, rect.height))
    }

    /// Lets it go. `then` is done at `until`.
    fn fly(&mut self, until: Time, then: impl FnOnce(&mut Self) + 'static) {
        let timer = self.at(until, then);
        let Some(drag) = &mut self.shell.drag else { return };
        let before = std::mem::replace(&mut drag.phase, Phase::Flying(timer));
        if let Phase::Dropped(timer) = before {
            self.cancel(timer);
        }
        self.refresh_pointer();
        self.redraw_all();
    }

    /// The way without motion: it goes out where it is, and comes in at its place and in the size it has there.
    fn fade_over(&mut self, to: (f64, f64), fit: f64, then: fn(&mut Self)) {
        let gone = self.fade(0.);
        self.fly(gone, move |state| {
            let now = state.now();
            if let Some(drag) = &mut state.shell.drag {
                drag.carry.release(now, Way::SetDown, &[to]);
                drag.fit.jump(fit);
            }
            let there = state.fade(1.);
            state.fly(there, then);
        });
    }

    /// Sets the opacity of what is carried, and says when it has it.
    fn fade(&mut self, to: f64) -> Time {
        let now = self.now();
        let Some(drag) = &mut self.shell.drag else { return now };
        drag.opacity.to(now, to, Style::new(100, Curve::Linear));
        let opacity = drag.opacity;
        rests_at(now, |time| opacity.is_settled(time))
    }

    /// The shell's answer to a drop.
    fn finish_drag(&mut self, object: &DwergDragV1, accepted: bool, rect: Rect) {
        let drag = self.shell.drag.as_ref().filter(|drag| drag.object == *object);
        let Some(drag) = drag.filter(|drag| matches!(drag.phase, Phase::Dropped(_))) else { return };
        if !accepted {
            return self.fly_home();
        }
        let now = self.now();
        let place = drag
            .over
            .as_ref()
            .filter(|_| rect.width > 0. && rect.height > 0.)
            .and_then(|over| Some((over.root.clone(), self.on_desktop(&over.root, rect)?)));
        let size = crate::surface::surface_size(&drag.icon).unwrap_or(rect.size());
        let still = self.settings.motion.reduced;
        let Some(drag) = &mut self.shell.drag else { return };
        let Some((root, place)) = place else {
            if still {
                let gone = self.fade(0.);
                return self.fly(gone, Self::end_drag);
            }
            let gone = drag.shrink(now, 200);
            return self.fly(gone, Self::end_drag);
        };
        drag.to = root;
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
    fn land(&mut self) {
        let timer = self.after(HANDOVER, Self::end_drag);
        if let Some(drag) = &mut self.shell.drag {
            drag.object.landed();
            drag.phase = Phase::Landed(timer);
        }
    }

    /// A surface has another picture. One that a thing has just arrived in has it in that picture.
    pub(super) fn handed_over(&mut self, root: &WlSurface) {
        let landed = |drag: &Drag| matches!(drag.phase, Phase::Landed(_)) && drag.to == *root;
        if self.shell.drag.as_ref().is_some_and(landed) {
            self.end_drag();
        }
    }

    pub(crate) fn end_drag(&mut self) {
        let node = self.carried_node();
        let Some(drag) = self.shell.drag.take() else { return };
        if !matches!(drag.phase, Phase::Landed(_)) {
            drag.object.landed();
        }
        if let Phase::Dropped(timer) | Phase::Flying(timer) | Phase::Landed(timer) = drag.phase {
            self.cancel(timer);
        }
        if let Some((node, pictures)) = drag.left {
            self.scene.remove(node);
            pictures.into_iter().for_each(|id| self.remove_picture(id));
        } else if let Some(node) = node.and_then(|node| self.scene.node_mut(node)) {
            node.visible = false;
        }
        self.refresh_pointer();
        self.redraw_all();
    }

    fn carried_node(&self) -> Option<NodeId> {
        let drag = self.shell.drag.as_ref()?;
        let left = drag.left.as_ref().map(|(node, _)| *node);
        left.or_else(|| self.shell.surfaces[self.shell.index(&drag.icon)?].node)
    }

    /// The icon is destroyed. Its last picture goes on being carried.
    pub(super) fn leave_icon(&mut self, i: usize) {
        let s = &self.shell.surfaces[i];
        let root = s.surface.clone();
        if s.node.is_none() || self.shell.drag.as_ref().is_none_or(|drag| drag.icon != root) {
            return;
        }
        let node = self.shell.surfaces[i].node.take();
        let pictures = self.leave_tree(&root);
        if let Some(drag) = &mut self.shell.drag {
            drag.left = node.map(|node| (node, pictures));
        }
    }

    /// Puts what is carried where it is at the time a frame shows, so that nothing is between the hand and it. True while
    /// the next frame has it somewhere else.
    pub(crate) fn pose_drag(&mut self, time: Time) -> bool {
        let (Some(id), Some(drag)) = (self.carried_node(), &self.shell.drag) else { return false };
        let (sheet, before) = (drag.carry.sheet(0, time), drag.on);
        let (fit, opacity) = (drag.fit.sample(time).value, drag.opacity.sample(time).value * drag.carry.opacity(time));
        let still = drag.carry.is_settled(time) && drag.fit.is_settled(time) && drag.opacity.is_settled(time);
        let Some(on) = self.output_at(Point::new(sheet.x, sheet.y)) else { return false };
        let (Some(output), Some(layer)) = (self.outputs.rect(on), self.desktop.layer(on, Layer::Drag)) else {
            return false;
        };
        if before != Some(on) {
            self.scene.reparent(id, layer);
        }
        if let Some(drag) = &mut self.shell.drag {
            drag.on = Some(on);
        }
        if let Some(node) = self.scene.node_mut(id) {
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
        !still
    }

    /// Whether a surface lets the pointer through to what is behind it.
    pub(crate) fn shell_ignores_pointer(&self, root: &WlSurface) -> bool {
        use dwerg_protocol::server::dwerg_shell_v1::Role;
        let s = self.shell.index(root).map(|i| &self.shell.surfaces[i]);
        s.is_some_and(|s| matches!(s.role, Role::Osd | Role::DragIcon) || opens(s.role) && !s.open)
    }
}

pub struct Object;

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
                if let Some(drag) = state.shell.drag.as_mut().filter(|drag| drag.object == *object) {
                    drag.moved_home = Some(Rect::new(x, y, width, height));
                }
            }
            _ => {}
        }
    }

    fn destroyed(&self, state: &mut State, _: ClientId, object: &DwergDragV1) {
        let ends = |drag: &Drag| drag.object == *object && matches!(drag.phase, Phase::Held | Phase::Dropped(_));
        if state.shell.drag.as_ref().is_some_and(ends) {
            state.fly_home();
        }
    }
}
