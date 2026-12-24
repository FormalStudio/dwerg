//! The layout as scene nodes, the overview, and the switch between workspaces.
//!
//! Until WP 1F lands nothing moves: a window is where the layout says, the overview shows the shell's part of it over the
//! windows as they are, and there is no wallpaper.

use std::collections::BTreeMap;

use dwerg_layout::{Change, Command, Desktop, OutputId, Rect, Size, View, WindowId};
use dwerg_scene::{Color, Content, Node, NodeId};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;

use crate::State;

/// What is drawn over what on every output, the lowest first. A module puts its nodes into a layer and nowhere else.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Layer {
    /// The wallpaper, and the overview's backdrop.
    Background,
    /// Layer-shell's `background` and `bottom`.
    LayerBottom,
    /// The windows of all workspaces.
    Windows,
    /// The dash, the app grid, the search and the labels, which are over the previews.
    Overview,
    /// The top bar and its items.
    Panel,
    /// Layer-shell's `top` and `overlay`.
    LayerTop,
    /// A window that covers the output.
    Fullscreen,
    /// Notifications.
    Banner,
    /// Popups of the shell.
    Popup,
    /// The switcher and the OSD.
    Osd,
    /// What the pointer carries.
    Drag,
    /// Modal questions with the dimming behind them.
    Dialog,
    /// The lock, over everything.
    Lock,
}

impl Layer {
    const ALL: [Self; 13] = [
        Self::Background,
        Self::LayerBottom,
        Self::Windows,
        Self::Overview,
        Self::Panel,
        Self::LayerTop,
        Self::Fullscreen,
        Self::Banner,
        Self::Popup,
        Self::Osd,
        Self::Drag,
        Self::Dialog,
        Self::Lock,
    ];
}

/// The layout, and its nodes.
#[derive(Debug)]
pub struct DesktopState {
    layout: Desktop,
    view: View,
    layers: BTreeMap<OutputId, [NodeId; Layer::ALL.len()]>,
    windows: BTreeMap<WindowId, NodeId>,
}

impl Default for DesktopState {
    fn default() -> Self {
        Self { layout: Desktop::new(), view: View::Desktop, layers: BTreeMap::new(), windows: BTreeMap::new() }
    }
}

impl DesktopState {
    /// Outputs, workspaces and windows. Changed with [`State::apply`] only.
    pub fn layout(&self) -> &Desktop {
        &self.layout
    }

    /// What the outputs show, or are on their way to.
    pub fn view(&self) -> View {
        self.view
    }

    /// The node of a layer of an output.
    pub fn layer(&self, output: OutputId, layer: Layer) -> Option<NodeId> {
        self.layers.get(&output).map(|layers| layers[layer as usize])
    }
}

impl State {
    /// Does something to the layout, and brings the scene, the focus and the shell's model up to it. The one way to change
    /// where windows are.
    pub fn apply(&mut self, command: Command) {
        let changes = self.desktop.layout.apply(command);
        if changes.is_empty() {
            return;
        }
        for change in &changes {
            match change {
                Change::Window(id) => {
                    self.place_window(*id);
                    self.window_placed(*id);
                }
                Change::WindowRemoved(id) => {
                    if let Some(node) = self.desktop.windows.remove(id) {
                        self.scene.remove(node);
                    }
                }
                Change::Stacking(id) => {
                    let layout = &self.desktop.layout;
                    let workspace = layout.outputs().flat_map(|o| layout.workspaces(o.id)).find(|w| w.id == *id);
                    for window in workspace.iter().flat_map(|w| &w.windows) {
                        if let Some(node) = self.desktop.windows.get(window) {
                            self.scene.restack(*node, None);
                        }
                    }
                }
                Change::Focus(_) => self.focus_changed(),
                _ => {}
            }
        }
        self.tell_shell(&changes);
        self.refresh_focus();
        self.redraw_all();
    }

    pub(crate) fn add_output_nodes(&mut self, output: OutputId, size: (i32, i32), scale: f64) {
        let root = self.scene.set_output(output, size, scale, Color { r: 0.14, g: 0.14, b: 0.16, a: 1. });
        if self.desktop.layers.contains_key(&output) {
            return;
        }
        let layers = Layer::ALL.map(|_| self.scene.insert(root, Node::new(Rect::default(), Content::None)));
        if layers.iter().all(Option::is_some) {
            self.desktop.layers.insert(output, layers.map(|node| node.unwrap_or(root)));
        }
    }

    /// The node a window's surfaces are laid into, at its upper left corner.
    pub(crate) fn window_node(&self, window: WindowId) -> Option<NodeId> {
        self.desktop.windows.get(&window).copied()
    }

    fn place_window(&mut self, id: WindowId) {
        let layout = &self.desktop.layout;
        let Some(window) = layout.window(id) else { return };
        let on = layout.outputs().find(|o| layout.workspaces(o.id).any(|w| w.id == window.workspace));
        let Some(on) = on else { return };
        let rect =
            Rect::new(window.rect.x - on.rect.x, window.rect.y - on.rect.y, window.rect.width, window.rect.height);
        if let Some(node) = self.desktop.windows.get(&id).and_then(|node| self.scene.node_mut(*node)) {
            node.rect = rect.into();
            return;
        }
        let Some(layer) = self.desktop.layer(on.id, Layer::Windows) else { return };
        if let Some(node) = self.scene.insert(layer, Node::new(rect, Content::None)) {
            self.desktop.windows.insert(id, node);
        }
    }

    /// A window's picture has this size now.
    pub(crate) fn resized(&mut self, id: WindowId, size: Size) {
        let Some(rect) = self.desktop.layout.window(id).map(|window| window.rect) else { return };
        self.apply(Command::SetRect { window: id, rect: Rect::new(rect.x, rect.y, size.width, size.height) });
    }

    /// Opens, changes or closes the overview.
    pub fn show(&mut self, view: View) {
        if self.desktop.view == view {
            return;
        }
        self.desktop.view = view;
        self.overview_changed();
        self.refresh_focus();
        self.redraw_all();
    }

    /// The scale a tree of surfaces is drawn at, sent when it is known.
    pub(crate) fn scale_for(&self, root: &WlSurface) {
        let output = self.output_of(root).or_else(|| self.output_in_use());
        if let Some(info) = output.and_then(|output| self.outputs.info(output)) {
            self.set_scale(root, info.scale);
        }
    }

    /// A button was pressed on a tree of surfaces, or on none.
    pub(crate) fn pressed_on(&mut self, root: Option<&WlSurface>) {
        if let Some(window) = root.and_then(|root| self.xdg.window(root)) {
            self.apply(Command::ActivateWindow(window));
        }
    }
}
