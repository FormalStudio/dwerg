//! Windows behind a dialog that has to be answered first are darker.

use dwerg_anim::{Curve, Style};
use dwerg_layout::WindowId;
use dwerg_scene::Value;

use crate::State;

const DARK: f64 = 0.3;
/// How long a window takes to get dark behind a dialog of its app, and to come back, in milliseconds.
const DIMS: u32 = 500;
const COMES_BACK: u32 = 250;

impl State {
    /// A window opened or closed, or is something else now.
    pub(crate) fn dim_behind_dialogs(&mut self) {
        let layout = self.desktop.layout();
        let shown = layout.all_windows().filter(|window| layout.is_shown(window.id));
        let behind = shown.filter_map(|window| layout.attached_to(window.id)).collect();
        let before = std::mem::replace(&mut self.wm.behind, behind);
        for window in before.symmetric_difference(&self.wm.behind).copied().collect::<Vec<_>>() {
            self.darken(window, if before.contains(&window) { COMES_BACK } else { DIMS });
        }
    }

    /// Has a window as dark as it has to be now.
    pub(crate) fn darken(&mut self, window: WindowId, time: u32) {
        let dark = self.wm.behind.contains(&window) || self.has_shell_dialog(window);
        let now = self.now();
        let inside = self.window_inside(window).and_then(|inside| self.scene.node_mut(inside));
        if let Some(Value::Own(shade)) = inside.map(|node| &mut node.shade) {
            shade.to(now, if dark { DARK } else { 0. }, Style::new(time, Curve::EaseOutQuad));
        }
    }
}
