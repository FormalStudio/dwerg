//! What keeps a fullscreen window's own buffer from the screen: the closed list of `docs/ARCHITECTURE.md`, "What ends scanout
//! of a game", with a value for each row that can. The backend knows nodes only, so what they are is found here.

use std::collections::BTreeSet;

use dwerg_layout::OutputId;
use dwerg_scene::{Frame, Fullscreen, NodeId, Quad};
use serde::{Deserialize, Serialize};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;

use crate::{State, backend::Way, desktop::Layer, fifo::may_tear};

/// Whether a frame is a client's own buffer, or why it was drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Scanout {
    /// It was drawn, and there is no fullscreen window.
    Desktop,
    /// It is the buffer.
    Shown,
    /// The pointer found no plane.
    Cursor,
    /// An overlay, a banner or the OSD found no plane.
    Overlay,
    /// The user asked for something else: the overview, the switcher, a popup, a dialog, the lock.
    Asked,
    /// The display cannot scale the buffer, or the window is smaller than the screen.
    Size,
    /// The display does not take the buffer: it is ordinary memory, can be seen through, or has the wrong format.
    Buffer,
    /// The window is more than one picture, by its own subsurfaces, popups or dialogs.
    Several,
    /// Another display was given a mode at that moment, which the driver would have had this one wait for.
    Busy,
    /// Something is over the window that is not on the list. A mistake of ours.
    Unlisted,
}

impl State {
    /// How many frames of each output there were for each row, for the backend's report.
    pub fn scanouts(&self) -> impl Iterator<Item = (OutputId, Scanout, u64)> {
        self.frames.scanouts.iter().map(|((output, row), frames)| (*output, *row, *frames))
    }

    pub(crate) fn below(&self, node: NodeId) -> BTreeSet<NodeId> {
        let mut all = BTreeSet::from([node]);
        let mut next = vec![node];
        while let Some(node) = next.pop() {
            let children = self.scene.children(node);
            all.extend(children);
            next.extend(children);
        }
        all
    }

    /// The fullscreen window of a frame and its surface, if there is one.
    pub(crate) fn fullscreen_in(&self, output: OutputId, frame: &Frame) -> Option<(Fullscreen, Option<WlSurface>)> {
        // The layer has a node for each workspace, with the windows in it.
        let spaces = self.scene.children(self.desktop.layer(output, Layer::Fullscreen)?);
        let mut windows = spaces.iter().flat_map(|space| self.scene.children(*space)).copied();
        let seen = |window: NodeId| {
            let own = self.below(window);
            let is_own = |quad: &Quad| own.contains(&quad.node);
            Some((window, frame.quads.iter().position(is_own)?..frame.quads.iter().rposition(is_own)? + 1))
        };
        // The lowest one. Over it are its dialogs.
        let (window, quads) = windows.find_map(seen)?;
        let id = self.desktop.layout().used().map(|it| it.id).find(|id| self.window_node(*id) == Some(window));
        let root = id.and_then(|id| self.xdg.surface(id));
        let (game, app) = root.map(|root| self.game_profile(root)).unwrap_or_default();
        let tears = root.is_some_and(may_tear);
        use dwerg_settings::{GameRefresh, OverlayPlane, Tearing};
        let variable = match app.and_then(|app| app.vrr) {
            Some(GameRefresh::On) => Some(true),
            Some(GameRefresh::Off) => Some(false),
            _ => None,
        };
        let tears = match app.and_then(|app| app.tearing) {
            Some(Tearing::Always) => true,
            Some(Tearing::Never) => false,
            _ => tears,
        };
        let overlays = app.and_then(|app| app.overlay_plane) != Some(OverlayPlane::Off);
        Some((Fullscreen { quads, game, tears, variable, overlays }, root.cloned()))
    }

    /// Which row of the list a frame is.
    pub(crate) fn scanout(&self, output: OutputId, frame: &Frame, way: Way) -> Scanout {
        match way {
            Way::Drawn => {
                let layout = self.desktop.layout();
                let shown = layout.active_workspace(output);
                let mut windows = layout.workspaces(output).filter(|w| Some(w.id) == shown).flat_map(|w| &w.windows);
                let has_one = windows.any(|id| layout.window(*id).is_some_and(|window| window.state.fullscreen));
                let asked = self.desktop.has_overview() || self.is_locked();
                if has_one && asked { Scanout::Asked } else { Scanout::Desktop }
            }
            Way::Scanout => Scanout::Shown,
            // Its first and last frames can have the window in its place, with a corner still round.
            Way::Place | Way::Size | Way::Buffer | Way::Several if self.desktop.has_overview() => Scanout::Asked,
            Way::Place if frame.moving => Scanout::Asked,
            Way::Place | Way::Size => Scanout::Size,
            Way::Buffer => Scanout::Buffer,
            Way::Several => Scanout::Several,
            Way::Busy => Scanout::Busy,
            Way::Over(node) if frame.cursor.is_some_and(|cursor| self.below(cursor).contains(&node)) => Scanout::Cursor,
            Way::Over(node) if self.switcher_node().is_some_and(|switcher| self.below(switcher).contains(&node)) => {
                Scanout::Asked
            }
            Way::Over(node) => {
                let is_in =
                    |layer| self.desktop.layer(output, layer).is_some_and(|top| self.below(top).contains(&node));
                let rows = [
                    (Layer::OverFullscreen, Scanout::Overlay),
                    (Layer::LayerOverlay, Scanout::Overlay),
                    (Layer::Banner, Scanout::Overlay),
                    (Layer::Osd, Scanout::Overlay),
                    (Layer::Popup, if self.game_panel.active() { Scanout::Overlay } else { Scanout::Asked }),
                    (Layer::Drag, Scanout::Asked),
                    (Layer::Dialog, Scanout::Asked),
                    (Layer::Saver, Scanout::Asked),
                    (Layer::Fullscreen, Scanout::Several),
                ];
                rows.into_iter().find(|(layer, _)| is_in(*layer)).map_or(Scanout::Unlisted, |(_, row)| row)
            }
        }
    }
}
