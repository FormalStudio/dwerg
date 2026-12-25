//! Previews that a hand takes out of their workspace. Their places stay as they are, and they go back to those from where
//! the hand leaves them.

use dwerg_anim::{Sample, Time};
use dwerg_layout::{Point, Rect, WindowId};
use dwerg_scene::{NodeId, RectValue, Scene, Transform};

use super::{DesktopState, Number};

impl DesktopState {
    /// Where the corner of a preview is on its output, and how large it is drawn, as a share of the window.
    pub(crate) fn preview_at(&self, scene: &Scene, id: WindowId, now: Time) -> Option<(Point, f64)> {
        let shown = self.windows.get(&id)?;
        let screen = self.screens.get(&shown.output)?;
        let slide = scene.progress(screen.slide)?.sample(now);
        let space = screen.spaces.iter().find(|space| space.id == shown.workspace)?;
        let view = self.view as usize;
        let at = |number: &Number| number.at(view, slide, now);
        let [x, y, scale] = space.place.out(view, [at(&shown.x)?, at(&shown.y)?, at(&shown.scale)?], slide, now)?;
        Some((Point::new(x.value, y.value), scale.value))
    }

    /// Puts a window with its rectangle on the desktop into a node that is as large as this one. Until it is
    /// [set down](Self::set_down) nothing else moves it.
    pub(crate) fn lift(&mut self, scene: &mut Scene, id: WindowId, into: NodeId, within: Rect) {
        let Some((rect, shown)) = self.seen(id).map(|seen| seen.rect).zip(self.windows.get(&id)) else { return };
        scene.reparent(shown.node, into);
        if let Some(node) = scene.node_mut(shown.node) {
            let (x, y) = ((rect.x - within.x).into(), (rect.y - within.y).into());
            node.rect = RectValue { x, y, ..node.rect.clone() };
            // A picture that is stretched to the rectangle begins at its corner.
            let (stretch, origin) = (node.transform.stretch.clone(), Point::default());
            node.transform = Transform { stretch, origin, ..Transform::default() };
        }
        self.lifted.insert(id);
    }

    /// A window goes to its place from this point of its output, where it is drawn in this size.
    pub(crate) fn set_down(&mut self, scene: &mut Scene, id: WindowId, (at, scale): (Point, f64), now: Time) {
        if !self.lifted.remove(&id) {
            return;
        }
        let Some(shown) = self.windows.get_mut(&id) else { return };
        let Some(screen) = self.screens.get(&shown.output) else { return };
        let Some(space) = screen.spaces.iter().find(|space| space.id == shown.workspace) else { return };
        scene.reparent(shown.node, space.nodes[shown.layer]);
        let Some(slide) = scene.progress(screen.slide).map(|slide| slide.sample(now)) else { return };
        let view = self.view as usize;
        let out = [at.x, at.y, scale].map(|value| Sample { value, speed: 0. });
        let Some(within) = space.place.within(view, out, slide, now) else { return };
        for (number, from) in [&mut shown.x, &mut shown.y, &mut shown.scale].into_iter().zip(within) {
            let aims = (0..).map_while(|view| number.aim(view).cloned()).collect();
            *number = Number::glide(aims, |other| (other == view).then_some(from), slide, now);
        }
    }

    /// A window is gone.
    pub(crate) fn forget_lifted(&mut self, id: WindowId) {
        self.lifted.remove(&id);
    }

    pub(crate) fn is_lifted(&self, id: WindowId) -> bool {
        self.lifted.contains(&id)
    }
}
