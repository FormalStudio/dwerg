//! The shell's dialogs about one window: they lie in the middle of it and go wherever it goes.

use dwerg_layout::{OutputId, WindowId};
use dwerg_protocol::server::{dwerg_shell_v1::Role, dwerg_surface_v1::Reason};
use dwerg_scene::NodeId;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;

use super::{RoleSurface, place};
use crate::State;

impl RoleSurface {
    /// A modal dialog stays in the private dialog layer, even when its frame names a window.
    pub(super) fn caller(&self) -> Option<WindowId> {
        if self.role != Role::Dialog {
            return None;
        }
        let frame =
            self.parts.iter().find(|part| part.kind == dwerg_protocol::server::dwerg_surface_v1::Kind::Frame)?;
        WindowId::new(frame.target)
    }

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
            Role::Osd if s.is_input() && s.name == "keyboard" => {
                self.desktop.layer(s.on, crate::desktop::Layer::Dialog)
            }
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

    /// Whether a window has a dialog of the shell over it.
    pub(crate) fn has_shell_dialog(&self, window: WindowId) -> bool {
        self.shell.surfaces.iter().any(|s| s.open && s.window() == Some(window))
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
