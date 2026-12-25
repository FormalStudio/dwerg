//! What is drawn while windows change size (`docs/design/tiling.md`). The frame of a window goes to its new place at once, with
//! the old picture stretched in it, and the new one fades over that when the app has drawn it.
//!
//! The windows of an arrangement go by the spring they move with, so that neighbours stay together. A window that has a
//! place for itself goes by GNOME's curve.

use std::{collections::BTreeMap, time::Duration};

use dwerg_anim::{Curve, Motion, Release, Sample, Style, Time};
use dwerg_layout::{Change, OutputId, Point, Rect, Size, WindowId};
use dwerg_scene::{ContentId, NodeId, Transform, Value};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;

use crate::{State, TimerId, shell::rests_at};

const SIZES: Style = Style::new(250, Curve::EaseOutQuad);
/// How long the pictures fade at least, also in a window that rests already.
const FADES: Duration = Duration::from_millis(100);
/// How long a window is stretched for an app that does not answer.
const PATIENCE: Duration = Duration::from_secs(1);

/// The windows whose pictures are not those of their size.
#[derive(Default)]
pub(super) struct Sizes {
    /// They have not answered this size. They are stretched until then or until the timer, and as they are after it.
    waits: BTreeMap<WindowId, (Size, Option<TimerId>)>,
    /// They have answered, and the old pictures are still behind the new one.
    fades: BTreeMap<WindowId, Fade>,
}

struct Fade {
    tree: NodeId,
    left: NodeId,
    pictures: Vec<ContentId>,
    ends: TimerId,
}

/// Where windows were seen that something else gives a size now: how far from the corner of their output, and how large.
pub(crate) type Before = Vec<(WindowId, OutputId, [Sample; 4])>;

impl State {
    /// The windows that a change of the layout gives another state, before the scene follows it.
    pub(crate) fn frames_before(&self, changes: &[Change], now: Time) -> Before {
        let changed = changes.iter().filter_map(|change| match change {
            Change::Window(id) | Change::Place(id) => Some(*id),
            _ => None,
        });
        let seen = |id| {
            let (output, [x, y, width, height]) = self.desktop.frame(&self.scene, id, now)?;
            let [across, down, right, below] = self.pose_of(id, now);
            let plus = |a: Sample, b: Sample| Sample { value: a.value + b.value, speed: a.speed + b.speed };
            let times = |a: Sample, b: Sample| Sample {
                value: a.value * b.value,
                speed: a.speed * b.value + a.value * b.speed,
            };
            Some((id, output, [plus(x, right), plus(y, below), times(width, across), times(height, down)]))
        };
        changed.filter(|id| self.desktop.is_reshaped(*id)).filter_map(seen).collect()
    }

    /// By how much a window is drawn larger than its place, and how far from there. One that is on its way in or out counts as
    /// there.
    fn pose_of(&self, id: WindowId, now: Time) -> [Sample; 4] {
        let own = [1., 1., 0., 0.].map(|value| Sample { value, speed: 0. });
        let node = self.window_inside(id).and_then(|inside| self.scene.node(inside));
        let Some(transform) = node.map(|node| &node.transform).filter(|t| t.origin == Point::default()) else {
            return own;
        };
        let mut pose = own;
        for (at, value) in pose.iter_mut().zip([&transform.stretch.0, &transform.stretch.1, &transform.x, &transform.y])
        {
            if let Value::Own(motion) = value {
                *at = motion.sample(now);
            }
        }
        pose
    }

    /// Has windows go to the sizes they were just told.
    pub(crate) fn follow_sizes(&mut self, changes: &[Change], before: Before) {
        let now = self.moment();
        for (id, output, was) in &before {
            if !self.desktop.is_laid_out(*id) {
                self.reshape(*id, *output, *was, now);
            }
        }
        for change in changes {
            let (Change::Window(id) | Change::Place(id)) = change else { continue };
            let reshaped = before.iter().any(|(window, ..)| window == id);
            if (reshaped || self.desktop.is_laid_out(*id)) && self.waits_for_picture(*id) {
                self.stretch_until_answered(*id, now);
            }
        }
    }

    /// Sends a window from where it was seen to its place.
    fn reshape(&mut self, id: WindowId, from: OutputId, was: [Sample; 4], now: Time) {
        let place = self.desktop.frame(&self.scene, id, now);
        let Some((inside, (output, place))) = self.window_inside(id).zip(place) else { return };
        let goes =
            from == output && self.has_effects(id) && !self.settings.motion.reduced && !self.xdg.is_borderless(id);
        let (width, height) = (place[2].value.max(1.), place[3].value.max(1.));
        let share = |of: Sample, side: f64| Sample { value: of.value / side, speed: of.speed / side };
        let less = |of: Sample, by: Sample| Sample { value: of.value - by.value, speed: of.speed };
        let from = [share(was[2], width), share(was[3], height), less(was[0], place[0]), less(was[1], place[1])];
        let to = [1., 1., 0., 0.];
        let mut motions = to.map(Motion::at);
        for ((motion, from), to) in motions.iter_mut().zip(from).zip(to).filter(|_| goes) {
            motion.jump(from.value);
            if from.speed == 0. {
                motion.to(now, to, SIZES);
            } else {
                motion.release(now, Release { target: to, speed: from.speed, spring: SIZES.spring });
            }
        }
        let Some(node) = self.scene.node_mut(inside) else { return };
        let [across, down, x, y] = motions.map(Value::Own);
        node.rect = Rect::new(0., 0., width, height).into();
        node.transform = Transform { stretch: (across, down), origin: Point::default(), x, y, ..Transform::default() };
        node.opacity = 1.0.into();
        self.redraw_all();
    }

    /// Whether a window is seen that was asked for another size, and nobody pulls at it.
    fn waits_for_picture(&self, id: WindowId) -> bool {
        self.xdg.owes_size(id)
            && self.pulled_size(id).is_none()
            && self.has_effects(id)
            && self.desktop.layout().is_shown(id)
    }

    fn stretch_until_answered(&mut self, id: WindowId, now: Time) {
        let Some(size) = self.desktop.layout().window(id).map(|window| window.rect.size()) else { return };
        // It only goes to another place.
        if self.wm.sizes.waits.get(&id).is_some_and(|(asked, _)| *asked == size) {
            return;
        }
        let Some(picture) = self.xdg.surface(id).and_then(crate::surface::geometry).map(Rect::size) else { return };
        self.desktop.stretch(id, Some(picture));
        self.desktop.fit_picture(&mut self.scene, id, now);
        self.cut_off(id, false);
        let timer = self.after(PATIENCE, move |state| state.size_is_late(id));
        if let Some((_, Some(before))) = self.wm.sizes.waits.insert(id, (size, Some(timer))) {
            self.cancel(before);
        }
    }

    /// An app has not answered. Its window is shown as large as it is, cut off at its place.
    fn size_is_late(&mut self, id: WindowId) {
        if let Some((_, timer)) = self.wm.sizes.waits.get_mut(&id) {
            *timer = None;
        }
        self.desktop.stretch(id, None);
        let now = self.moment();
        self.desktop.fit_picture(&mut self.scene, id, now);
        self.cut_off(id, true);
        self.redraw_all();
    }

    fn cut_off(&mut self, id: WindowId, cut: bool) {
        if let Some(node) = self.window_node(id).and_then(|node| self.scene.node_mut(node)) {
            node.clip = cut;
        }
    }

    /// An app has drawn its window in the size it was asked for last, which is seen when its surfaces are laid again.
    pub(crate) fn size_seen(&mut self, id: WindowId, root: &WlSurface, size: Size) {
        let timer = self.wm.sizes.waits.remove(&id).and_then(|(_, timer)| timer);
        let Some(timer) = timer else { return self.cut_off(id, false) };
        self.cancel(timer);
        let before = self.desktop.stretched(id).filter(|before| *before != size);
        let Some((before, inside)) = before.zip(self.window_inside(id)) else { return };
        self.end_fade(id);
        let Some(parted) = self.part_from_pictures(root, inside) else { return };
        if let Some(node) = self.scene.node_mut(parted.left) {
            let (across, down) = (size.width / before.width, size.height / before.height);
            let at = node.rect.at_rest();
            node.rect = Rect::new(at.x * across, at.y * down, 0., 0.).into();
            node.transform.origin = Point::default();
            node.transform.stretch = (across.into(), down.into());
        }
        let now = self.moment();
        let lasts = (self.frame_rests(id, inside, now) - now).max(FADES);
        if let Some(node) = self.scene.node_mut(parted.tree) {
            let mut opacity = Motion::at(0.);
            opacity.to(now, 1., Style { duration: lasts, ..SIZES });
            (node.opacity, node.group) = (Value::Own(opacity), true);
        }
        let ends = self.at(now + lasts, move |state| state.end_fade(id));
        let fade = Fade { tree: parted.tree, left: parted.left, pictures: parted.pictures, ends };
        self.wm.sizes.fades.insert(id, fade);
    }

    fn frame_rests(&self, id: WindowId, inside: NodeId, now: Time) -> Time {
        let transform = self.scene.node(inside).map(|node| &node.transform);
        let parts = transform.map(|t| [&t.stretch.0, &t.stretch.1, &t.x, &t.y]);
        rests_at(now, |time| {
            let rests = |value: &&Value| if let Value::Own(motion) = value { motion.is_settled(time) } else { true };
            self.desktop.is_there(id, time) && parts.iter().flatten().all(rests)
        })
    }

    /// The new picture of a window is there alone.
    fn end_fade(&mut self, id: WindowId) {
        let Some(fade) = self.wm.sizes.fades.remove(&id) else { return };
        self.cancel(fade.ends);
        self.scene.remove(fade.left);
        fade.pictures.into_iter().for_each(|picture| self.remove_picture(picture));
        if let Some(node) = self.scene.node_mut(fade.tree) {
            (node.opacity, node.group) = (1.0.into(), false);
        }
        self.redraw_all();
    }

    /// A window is gone, or without a picture.
    pub(super) fn forget_size(&mut self, id: WindowId) {
        self.end_fade(id);
        if let Some((_, Some(timer))) = self.wm.sizes.waits.remove(&id) {
            self.cancel(timer);
        }
    }
}
