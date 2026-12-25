//! How the menus of the shell, and the names of what the pointer is on, come and go. The menus of apps have no motion.

use dwerg_anim::{Motion, Spring, Time};
use dwerg_layout::{Point, Rect};
use dwerg_scene::{ContentId, NodeId, Value};
use smithay::{
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{Logical, Rectangle},
};

use super::Popup;
use crate::{State, shell::rests_at, surface::geometry};

/// How much of a popup there is to see, on its way.
#[derive(Clone, Copy, Default)]
pub(super) struct Look {
    opacity: Motion,
    scale: Motion,
    /// The point it grows from, as a share of its rectangle. Another one would make it jump while it is not at its size.
    origin: Point,
}

impl Look {
    /// It grows from here if it is at its size now.
    fn hang(&mut self, anchor: Point, now: Time) {
        if self.scale.is_settled(now) {
            self.origin = anchor;
        }
    }
}

/// The middle of what a popup hangs from, as a share of the rectangle of the popup.
pub(super) fn anchor(popup: Rect, hangs: Rect) -> Point {
    let share = |at: f64, from: f64, length: f64| ((at - from) / length.max(1.)).clamp(0., 1.);
    let middle = (hangs.x + hangs.width / 2., hangs.y + hangs.height / 2.);
    Point::new(share(middle.0, popup.x, popup.width), share(middle.1, popup.y, popup.height))
}

/// One popup takes the place of another of its kind.
#[derive(PartialEq)]
struct Kind {
    parent: Option<WlSurface>,
    /// What a menu hangs from. The name of one thing takes the place of the name of any other.
    menu: Option<Rectangle<i32, Logical>>,
}

impl Kind {
    fn of(popup: &Popup) -> Self {
        Self { parent: popup.parent.clone(), menu: popup.grabs.then_some(popup.positioner.anchor_rect) }
    }
}

/// The last picture of a popup that is closed and can still be seen.
pub(in crate::xdg) struct Leaving {
    kind: Kind,
    look: Look,
    node: NodeId,
    pictures: Vec<ContentId>,
}

impl State {
    fn is_shells(&self, popup: &Popup) -> bool {
        self.shell_output(&self.xdg.base(popup.popup.wl_surface())).is_some()
    }

    /// Where the corner of a menu or a popup of the shell is on its output when it has unfolded. The pointer is told where
    /// it is from there: from the corner that is drawn, one that rests would move over a menu that grows, and take it from
    /// the keys.
    pub(crate) fn unfolded_corner(&self, root: &WlSurface) -> Option<Point> {
        let Some(menu) = self.xdg.popup(root) else { return self.shell_popup_corner(root) };
        let mut at = Some(menu);
        let inside = geometry(root)?;
        let mut corner = Point::new(-inside.x, -inside.y);
        while let Some(i) = at {
            let popup = &self.xdg.popups[i];
            let rect = self.scene.node(popup.node?).filter(|_| self.is_shells(popup))?.rect.at_rest();
            corner = Point::new(corner.x + rect.x, corner.y + rect.y);
            at = popup.parent.as_ref().and_then(|parent| self.xdg.popup(parent));
        }
        Some(corner)
    }

    /// Its size before it opens and after it closed.
    fn folded(&self) -> f64 {
        if self.settings.motion.reduced { 1. } else { 0.96 }
    }

    /// A popup is in the picture now. It grows from what it hangs from, or goes on from how the one that it replaces looks.
    pub(super) fn unfold(&mut self, i: usize) {
        let popup = &self.xdg.popups[i];
        let Some(node) = popup.node.filter(|_| self.is_shells(popup)) else { return };
        let (kind, anchor) = (Kind::of(popup), popup.anchor);
        let mut look = Look { opacity: Motion::at(0.), scale: Motion::at(self.folded()), origin: anchor };
        for left in self.xdg.leaving.iter().filter(|left| left.kind == kind) {
            look = left.look;
            self.scene.remove(left.node);
        }
        self.forget_left();
        if let Some(shown) = self.xdg.popups.iter().find(|p| p.node.is_some_and(|n| n != node) && Kind::of(p) == kind) {
            look = shown.look;
        }
        look.hang(anchor, self.now());
        self.pull(node, &mut look, (1., 1.), Spring::OPEN);
        self.xdg.popups[i].look = look;
    }

    /// Takes the node of a popup out of the picture, by and by when it is one of the shell that nothing has replaced.
    pub(super) fn fold(&mut self, i: usize, node: NodeId) {
        let popup = &self.xdg.popups[i];
        let (root, kind, mut look) = (popup.popup.wl_surface().clone(), Kind::of(popup), popup.look);
        look.hang(popup.anchor, self.now());
        let replaced = || self.xdg.popups.iter().any(|other| other.node.is_some() && Kind::of(other) == kind);
        if !self.is_shells(popup) || replaced() {
            self.drop_tree(&root);
            self.scene.remove(node);
            return self.forget_left();
        }
        let pictures = self.leave_tree(&root);
        self.pull(node, &mut look, (0., self.folded()), Spring::CLOSE);
        let rests = rests_at(self.now(), |time| look.opacity.is_settled(time) && look.scale.is_settled(time));
        self.xdg.leaving.push(Leaving { kind, look, node, pictures });
        self.at(rests, move |state| {
            state.scene.remove(node);
            state.forget_left();
        });
    }

    /// Sends a popup to an opacity and a scale.
    fn pull(&mut self, node: NodeId, look: &mut Look, (opacity, scale): (f64, f64), spring: Spring) {
        let now = self.now();
        look.opacity.pull(now, opacity, spring);
        look.scale.pull(now, scale, spring);
        if let Some(node) = self.scene.node_mut(node) {
            (node.opacity, node.transform.scale) = (Value::Own(look.opacity), Value::Own(look.scale));
            node.transform.origin = look.origin;
        }
    }

    /// Frees the pictures of the popups whose node is gone, which goes with what it is in as well.
    pub(crate) fn forget_left(&mut self) {
        let gone: Vec<_> = self.xdg.leaving.extract_if(.., |left| self.scene.node(left.node).is_none()).collect();
        gone.into_iter().flat_map(|left| left.pictures).for_each(|picture| self.remove_picture(picture));
    }
}
