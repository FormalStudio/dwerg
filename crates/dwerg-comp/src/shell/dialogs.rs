//! The shell's dialogs about one window: they lie in the middle of it and go wherever it goes.

use dwerg_anim::{Curve, Style};
use dwerg_layout::{OutputId, WindowId};
use dwerg_protocol::server::{dwerg_shell_v1::Role, dwerg_surface_v1::Reason};
use dwerg_scene::{NodeId, Value};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;

use super::{RoleSurface, place};
use crate::State;

/// How dark a window is behind its dialog.
const DARK: f64 = 0.3;

impl RoleSurface {
    /// The window that a dialog is about.
    pub(super) fn window(&self) -> Option<WindowId> {
        if self.role == Role::WindowDialog { self.name.parse().ok().and_then(WindowId::new) } else { None }
    }
}

impl State {
    /// The window of a dialog, by the surface of that.
    pub(crate) fn window_of_dialog(&self, root: &WlSurface) -> Option<WindowId> {
        self.shell.surfaces[self.shell.index(root)?].window()
    }

    /// The output a dialog is on with its window.
    pub(super) fn output_of_dialog(&self, i: usize) -> Option<OutputId> {
        self.shell.surfaces[i].window().and_then(|window| self.window_output(window))
    }

    /// The node that a surface is laid into. None for a dialog whose window is gone.
    pub(super) fn holder(&self, i: usize) -> Option<NodeId> {
        let s = &self.shell.surfaces[i];
        match s.role {
            Role::WindowDialog => self.window_node(s.window()?),
            role => self.desktop.layer(s.on, place::layer(role)),
        }
    }

    /// Puts the dialogs to where their windows are now.
    pub(super) fn place_window_dialogs(&mut self) {
        for i in 0..self.shell.surfaces.len() {
            if self.shell.surfaces[i].role != Role::WindowDialog {
                continue;
            }
            match self.output_of_dialog(i).filter(|output| *output != self.shell.surfaces[i].on) {
                Some(output) => self.move_to(i, output),
                None => self.place_again(i),
            }
        }
    }

    /// Darkens the window of a dialog that opens or closes.
    pub(super) fn dim_window(&mut self, i: usize) {
        let s = &self.shell.surfaces[i];
        let to = if s.open { DARK } else { 0. };
        let Some(inside) = s.window().and_then(|window| self.window_inside(window)) else { return };
        let now = self.now();
        if let Some(Value::Own(shade)) = self.scene.node_mut(inside).map(|node| &mut node.shade) {
            shade.to(now, to, Style::new(150, Curve::EaseOutQuad));
        }
    }

    /// A window goes, and what is laid into it with it.
    pub(crate) fn leave_window(&mut self, window: WindowId) {
        self.forget_asked(window);
        for i in 0..self.shell.surfaces.len() {
            if self.shell.surfaces[i].window() == Some(window) {
                self.set_open(i, false, Reason::Desktop);
                self.unmap(i);
            }
        }
    }
}
