//! How windows come and go, by GNOME's measures (`docs/research/gnome/windows.md`). A window has its place and its size from
//! the first moment, and only what is drawn moves.

use dwerg_anim::{Curve, Motion, Style};
use dwerg_layout::{Point, Rect, WindowId};
use dwerg_scene::{ContentId, NodeId, Transform, Value};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;

use crate::State;

const OPENS: Style = Style::new(150, Curve::EaseOutExpo);
const CLOSES: Style = Style::new(150, Curve::EaseOutQuad);
const DIALOG: Style = Style::new(100, Curve::EaseOutQuad);
const MINIMIZES: Style = Style::new(400, Curve::EaseOutExpo);

/// How a window looks beside its place.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Pose {
    /// How wide and how high it is, as shares of its size.
    size: (f64, f64),
    /// From its place.
    by: (f64, f64),
    opacity: f64,
}

impl Pose {
    const OWN: Self = Self { size: (1., 1.), by: (0., 0.), opacity: 1. };
    const GONE: Self = Self { opacity: 0., ..Self::OWN };
}

/// The last pictures of a window that is closed and can still be seen.
pub(super) struct Leaving {
    node: NodeId,
    /// The window it was right under.
    under: Option<NodeId>,
    pictures: Vec<ContentId>,
    content: NodeId,
    privacy: crate::private::Closing,
}

impl State {
    /// Has what is in a window's node go to a pose, from one or from how it looks now, around a point of it.
    fn pose(&mut self, inside: NodeId, (from, to): (Option<Pose>, Pose), origin: Point, size: Rect, style: Style) {
        let (now, still) = (self.now(), self.settings.motion.reduced);
        let Some(node) = self.scene.node_mut(inside) else { return };
        let transform = &node.transform;
        let own = |value: &Value| if let Value::Own(motion) = value { *motion } else { Motion::at(1.) };
        let is = [&transform.stretch.0, &transform.stretch.1, &transform.x, &transform.y, &node.opacity].map(own);
        let of = |pose: Pose| [pose.size.0, pose.size.1, pose.by.0, pose.by.1, pose.opacity];
        let mut motions = from.map_or(is, |from| of(from).map(Motion::at));
        for (i, (motion, to)) in motions.iter_mut().zip(of(to)).enumerate() {
            // With reduced motion it only fades.
            if still && i < 4 { motion.jump(if i < 2 { 1. } else { 0. }) } else { motion.to(now, to, style) }
        }
        let [across, down, x, y, opacity] = motions.map(Value::Own);
        node.rect = Rect { x: 0., y: 0., ..size }.into();
        node.transform = Transform { stretch: (across, down), origin, x, y, ..Transform::default() };
        node.opacity = opacity;
        self.redraw_all();
    }

    /// A window was seen so much, and all of it is seen by and by.
    pub(super) fn shows_again(&mut self, id: WindowId, opacity: f64, style: Style) {
        let window = self.desktop.layout().window(id).map(|window| window.rect);
        if let Some((inside, rect)) = self.window_inside(id).zip(window) {
            self.pose(inside, (Some(Pose { opacity, ..Pose::OWN }), Pose::OWN), Point::default(), rect, style);
        }
    }

    /// Whether what a window does is seen on the desktop, when it is not minimized.
    pub(super) fn has_effects(&self, id: WindowId) -> bool {
        let layout = self.desktop.layout();
        let active = self.window_output(id).and_then(|output| layout.active_workspace(output));
        let here = layout.window(id).is_some_and(|window| window.state.sticky || Some(window.workspace) == active);
        here && !self.desktop.has_overview() && !self.xdg.is_still(id)
    }

    pub(crate) fn window_opens(&mut self, id: WindowId) {
        if self.open_preview(id) {
            return;
        }
        let Some(inside) = self.window_inside(id).filter(|_| self.has_effects(id)) else { return };
        let Some(window) = self.desktop.layout().window(id) else { return };
        let (rect, dialog) = (window.rect, window.parent.is_some());
        let (from, origin, style) = if dialog {
            (Pose { size: (1., 0.), ..Pose::OWN }, Point::new(0.5, 0.5), DIALOG)
        } else {
            (Pose { size: (0.01, 0.05), ..Pose::GONE }, Point::new(0.5, 1.), OPENS)
        };
        let from = if self.settings.motion.reduced { Pose::GONE } else { from };
        self.pose(inside, (Some(from), Pose::OWN), origin, rect, style);
    }

    /// A window is about to be gone. Its last pictures go by and by.
    pub(crate) fn window_closes(&mut self, id: WindowId, root: &WlSurface) {
        self.forget_size(id);
        if self.close_preview(id, root) {
            return;
        }
        let layout = self.desktop.layout();
        let window = layout.window(id).filter(|_| self.has_effects(id) && layout.is_visible(id));
        let Some((rect, dialog)) = window.map(|window| (window.rect, window.parent.is_some())) else { return };
        let privacy = self.closing_privacy(id);
        let content = self.window_content(id);
        let Some((node, inside, under)) = self.desktop.leave(&self.scene, id) else { return };
        let mut pictures = self.leave_tree(root);
        pictures.extend(self.leave_bar(id));
        let (to, style) = match dialog {
            true if self.settings.motion.reduced => (Pose::GONE, DIALOG),
            true => (Pose { size: (1., 0.), ..Pose::OWN }, DIALOG),
            false => (Pose { size: (0.8, 0.8), ..Pose::GONE }, CLOSES),
        };
        self.pose(inside, (None, to), Point::new(0.5, 0.5), rect, style);
        self.wm.leaving.push(Leaving { node, under, pictures, content: content.unwrap_or(inside), privacy });
        self.after(style.duration, move |state| state.forget_leaving(|leaving| leaving.node == node));
    }

    pub(crate) fn private_leaving(&self) -> impl Iterator<Item = NodeId> {
        self.wm.leaving.iter().filter(|leaving| leaving.privacy.hidden(&self.settings)).map(|leaving| leaving.content)
    }

    fn forget_leaving(&mut self, which: impl Fn(&Leaving) -> bool) {
        for leaving in self.wm.leaving.extract_if(.., |leaving| which(leaving)).collect::<Vec<_>>() {
            self.scene.remove(leaving.node);
            leaving.pictures.into_iter().for_each(|picture| self.remove_picture(picture));
            self.redraw_all();
        }
    }

    /// The windows were laid out again: those that leave go back to where they were among them, and nobody sees them in the
    /// overview.
    pub(crate) fn stack_leaving(&mut self) {
        self.stack_returning();
        if self.desktop.has_overview() {
            self.forget_leaving(|_| true);
        }
        for leaving in &self.wm.leaving {
            self.scene.restack(leaving.node, leaving.under);
        }
    }

    /// Windows that are minimized since the last time go to the corner of their output, and those that no longer are come from
    /// there.
    pub(crate) fn follow_minimized(&mut self) {
        for (id, minimized, going) in self.desktop.take_minimized() {
            let Some(inside) = self.window_inside(id) else { continue };
            let output = self.window_output(id).and_then(|output| self.outputs.rect(output));
            let Some((window, output)) = self.desktop.layout().window(id).zip(output) else { continue };
            let rect = window.rect;
            // It can have got another size meanwhile.
            if !minimized && self.waits_for_picture(id) {
                self.stretch_until_answered(id, self.moment());
            }
            // One as large as its output only fades.
            let away = if rect.size() == output.size() || self.settings.motion.reduced {
                Pose::GONE
            } else {
                // It is in what is stretched.
                let (across, down) = self.desktop.stretch_of(id);
                Pose { size: (0., 0.), by: ((output.x - rect.x) / across, (output.y - rect.y) / down), opacity: 1. }
            };
            let (from, to) = match minimized {
                _ if !self.has_effects(id) => (Some(Pose::OWN), Pose::OWN),
                true => (None, away),
                false => ((!going).then_some(away), Pose::OWN),
            };
            self.pose(inside, (from, to), Point::default(), rect, MINIMIZES);
            if to == away {
                self.desktop.show_minimized(&mut self.scene, id, true);
                self.after(MINIMIZES.duration, move |state| state.is_away(id));
            }
        }
    }

    /// A minimized window is out of sight when it has arrived. One that turned on its way takes longer than the curve.
    fn is_away(&mut self, id: WindowId) {
        let now = self.now();
        let Some(node) = self.desktop.going(id).and_then(|inside| self.scene.node(inside)) else { return };
        let goes = |value: &Value| matches!(value, Value::Own(motion) if !motion.is_settled(now));
        if goes(&node.opacity) || goes(&node.transform.stretch.0) {
            self.after(MINIMIZES.duration, move |state| state.is_away(id));
        } else {
            self.desktop.show_minimized(&mut self.scene, id, false);
            self.redraw_all();
        }
    }
}
