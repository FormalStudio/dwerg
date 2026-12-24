//! The layout as scene nodes, the overview, and the switch between workspaces.
//!
//! Until WP 1F lands nothing moves: a window is where the layout says, the overview shows the shell's part of it over the
//! windows as they are, and there is no wallpaper.

use std::collections::BTreeMap;

use dwerg_layout::{Change, Command, Desktop, Level, OutputId, Rect, Size, View, WindowId, WorkspaceId};
use dwerg_scene::{Color, Content, Node, NodeId, Scene, Snap};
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
    /// Layer-shell's `top`: bars and docks, which a fullscreen window covers.
    LayerTop,
    /// The fullscreen window in use, with its dialogs.
    Fullscreen,
    /// Windows that stay over a fullscreen one, [`Level::OverFullscreen`]: a notification an app draws itself.
    OverFullscreen,
    /// Layer-shell's `overlay`: what is drawn over a game.
    LayerOverlay,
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
    const ALL: [Self; 15] = [
        Self::Background,
        Self::LayerBottom,
        Self::Windows,
        Self::Overview,
        Self::Panel,
        Self::LayerTop,
        Self::Fullscreen,
        Self::OverFullscreen,
        Self::LayerOverlay,
        Self::Banner,
        Self::Popup,
        Self::Osd,
        Self::Drag,
        Self::Dialog,
        Self::Lock,
    ];

    /// Where a window belongs. In the overview all of them are previews, under the dash and the search.
    fn of_window(level: Level, over_panel: bool, view: View) -> Self {
        match (view, level) {
            (View::Windows | View::Apps, _) => Self::Windows,
            (View::Desktop, Level::OverFullscreen) => Self::OverFullscreen,
            (View::Desktop, _) if over_panel => Self::Fullscreen,
            (View::Desktop, _) => Self::Windows,
        }
    }
}

/// The layout, and its nodes.
#[derive(Debug)]
pub struct DesktopState {
    layout: Desktop,
    view: View,
    layers: BTreeMap<OutputId, [NodeId; Layer::ALL.len()]>,
    /// Each window's node, and the layer it is in.
    windows: BTreeMap<WindowId, (NodeId, NodeId)>,
    /// Those whose node is a new one, without their surfaces.
    bare: Vec<WindowId>,
}

impl Default for DesktopState {
    fn default() -> Self {
        Self {
            layout: Desktop::new(),
            view: View::Desktop,
            layers: BTreeMap::new(),
            windows: BTreeMap::new(),
            bare: Vec::new(),
        }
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

    fn add_layers(&mut self, scene: &mut Scene, output: OutputId, root: NodeId) {
        // They go with their output, which may come back under the same number.
        if self.layers.get(&output).is_some_and(|layers| scene.node(layers[0]).is_some()) {
            return;
        }
        let layers = Layer::ALL.map(|_| scene.insert(root, Node::new(Rect::default(), Content::None)));
        if layers.iter().all(Option::is_some) {
            self.layers.insert(output, layers.map(|node| node.unwrap_or(root)));
        }
    }

    /// Brings the windows' nodes up to what changed in the layout.
    fn follow(&mut self, scene: &mut Scene, changes: &[Change]) {
        for change in changes {
            match change {
                Change::Window(id) | Change::Place(id) => self.place_window(scene, *id),
                Change::WindowRemoved(id) => {
                    if let Some((node, _)) = self.windows.remove(id) {
                        scene.remove(node);
                    }
                }
                Change::Workspace(id) | Change::Stacking(id) => self.restack(scene, *id),
                _ => {}
            }
        }
    }

    /// Puts the windows of a workspace into their layers, and into their order there.
    fn restack(&mut self, scene: &mut Scene, id: WorkspaceId) {
        let layout = &self.layout;
        let workspace = layout.outputs().flat_map(|o| layout.workspaces(o.id)).find(|w| w.id == id);
        for window in workspace.map(|w| w.windows.clone()).unwrap_or_default() {
            self.place_window(scene, window);
            if let Some((node, _)) = self.windows.get(&window) {
                scene.restack(*node, None);
            }
        }
    }

    /// Puts a window where the layout has it. Its node is a new one when the last went away with the last output.
    fn place_window(&mut self, scene: &mut Scene, id: WindowId) {
        let layout = &self.layout;
        let Some(window) = layout.window(id) else { return };
        let on = layout.outputs().find(|o| layout.workspaces(o.id).any(|w| w.id == window.workspace));
        let Some(on) = on else { return };
        let rect =
            Rect::new(window.rect.x - on.rect.x, window.rect.y - on.rect.y, window.rect.width, window.rect.height);
        let layer = Layer::of_window(layout.level(id), layout.is_over_panel(id), self.view);
        let Some(layer) = self.layer(on.id, layer) else { return };
        let visible = layout.is_visible(id);
        // One that the desktop gave its place touches an edge or a neighbour. Another keeps its size while it is dragged.
        let snap = if layout.is_placed(id) { Snap::Edges } else { Snap::Size };
        let known = self.windows.get(&id).copied().filter(|(node, _)| scene.node(*node).is_some());
        let Some((node, before)) = known else {
            if let Some(node) = scene.insert(layer, Node { visible, snap, ..Node::new(rect, Content::None) }) {
                self.windows.insert(id, (node, layer));
                self.bare.push(id);
            }
            return;
        };
        if let Some(node) = scene.node_mut(node) {
            node.rect = rect.into();
            node.visible = visible;
            node.snap = snap;
        }
        if before != layer {
            scene.reparent(node, layer);
            self.windows.insert(id, (node, layer));
        }
    }
}

impl State {
    /// Does something to the layout, and brings the scene, the focus and the shell's model up to it. The one way to change
    /// where windows are.
    pub fn apply(&mut self, command: Command) {
        // The user picks a window, which may be the one in use beside a layer surface that has the keyboard.
        let picked = matches!(command, Command::ActivateWindow(id) if self.desktop.layout.window(id).is_some());
        if picked {
            self.layers.window_used();
        }
        let changes = self.desktop.layout.apply(command);
        if changes.is_empty() {
            return if picked {
                self.refresh_focus()
            };
        }
        self.desktop.follow(&mut self.scene, &changes);
        std::mem::take(&mut self.desktop.bare).into_iter().for_each(|id| self.show_window(id));
        // A workspace that goes to another display takes along windows whose place on the desktop may be the same as before.
        if changes.iter().any(|change| matches!(change, Change::Output(_) | Change::Workspace(_) | Change::Focus(_))) {
            self.windows_placed();
        } else {
            for change in &changes {
                if let Change::Window(id) | Change::Place(id) = change {
                    self.window_placed(*id);
                }
            }
        }
        self.tell_shell(&changes);
        if changes.iter().any(|change| matches!(change, Change::Focus(_))) {
            self.layers.window_used();
        }
        self.refresh_focus();
        self.redraw_all();
    }

    pub(crate) fn add_output_nodes(&mut self, output: OutputId, size: (i32, i32), scale: f64) {
        let root = self.scene.set_output(output, size, scale, Color { r: 0.14, g: 0.14, b: 0.16, a: 1. });
        self.desktop.add_layers(&mut self.scene, output, root);
        self.add_cursor(output, root);
    }

    /// The node a window's surfaces are laid into, at its upper left corner.
    pub(crate) fn window_node(&self, window: WindowId) -> Option<NodeId> {
        self.desktop.windows.get(&window).map(|(node, _)| *node)
    }

    /// A window's picture has this size now.
    pub(crate) fn resized(&mut self, id: WindowId, size: Size) {
        self.apply(Command::SetSize { window: id, size });
    }

    /// Opens, changes or closes the overview.
    pub fn show(&mut self, view: View) {
        if self.desktop.view == view {
            return;
        }
        self.desktop.view = view;
        let layout = &self.desktop.layout;
        let workspaces: Vec<_> = layout.outputs().flat_map(|o| layout.workspaces(o.id)).map(|w| w.id).collect();
        workspaces.into_iter().for_each(|workspace| self.desktop.restack(&mut self.scene, workspace));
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

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]
mod tests {
    use dwerg_anim::Time;
    use dwerg_layout::{Insets, NewWindow, Output, Point, Tile, WindowState};

    use super::*;

    #[test]
    fn what_belongs_over_a_game_is_over_it_and_under_the_shell() {
        let layer = |over_panel, level| Layer::of_window(level, over_panel, View::Desktop);
        let order = [
            layer(false, Level::Above),
            Layer::Panel,
            Layer::LayerTop,
            layer(true, Level::Normal),
            layer(true, Level::OverFullscreen),
            Layer::LayerOverlay,
            Layer::Banner,
            Layer::Dialog,
            Layer::Lock,
        ];
        assert!(order.is_sorted_by(|below, above| below < above), "{order:?}");
        assert!(Layer::ALL.iter().enumerate().all(|(i, layer)| *layer as usize == i));
    }

    #[test]
    fn every_window_is_a_preview_in_the_overview() {
        assert_eq!(Layer::of_window(Level::OverFullscreen, true, View::Windows), Layer::Windows);
    }

    /// An output with a panel, and windows that the scene can find.
    struct Shown {
        desktop: DesktopState,
        scene: Scene,
        panel: NodeId,
    }

    fn output() -> OutputId {
        OutputId::new(1).unwrap()
    }

    fn id(raw: u32) -> WindowId {
        WindowId::new(raw).unwrap()
    }

    impl Shown {
        fn new() -> Self {
            let (mut desktop, mut scene) = (DesktopState::default(), Scene::new());
            let black = Color { r: 0., g: 0., b: 0., a: 1. };
            let root = scene.set_output(output(), (1920, 1080), 1., black);
            desktop.add_layers(&mut scene, output(), root);
            let mut panel = Node::new(Rect::new(0., 0., 1920., 32.), Content::Color(black.into()));
            panel.input = true;
            let panel = scene.insert(desktop.layer(output(), Layer::Panel).unwrap(), panel).unwrap();
            let mut shown = Self { desktop, scene, panel };
            let rect = Rect::new(0., 0., 1920., 1080.);
            let reserved = Insets { top: 32., ..Insets::default() };
            shown.apply(Command::SetOutputs(vec![Output { id: output(), rect, reserved, notch: None }]));
            shown
        }

        fn apply(&mut self, command: Command) {
            let changes = self.desktop.layout.apply(command);
            self.desktop.follow(&mut self.scene, &changes);
        }

        fn open(&mut self, raw: u32, parent: Option<u32>, fullscreen: bool) {
            self.apply(Command::AddWindow(NewWindow {
                id: id(raw),
                output: None,
                place: None,
                parent: parent.map(id),
                size: Size::new(800., 600.),
                min_size: Size::default(),
                max_size: None,
                state: WindowState { fullscreen, ..WindowState::default() },
                focus: true,
                listed: true,
            }));
            let node = self.scene.node_mut(self.desktop.windows[&id(raw)].0).unwrap();
            node.content = Content::Color(Color { r: 1., g: 1., b: 1., a: 1. }.into());
            node.input = true;
        }

        /// What is in front in the middle of the output, and at its top edge: a window's number, or 0 for the panel.
        fn in_front(&self) -> (u32, u32) {
            let at = |y| {
                let (node, _) = self.scene.hit(output(), Time::ZERO, Point::new(960., y), |_, _| true).unwrap();
                let window = self.desktop.windows.iter().find(|(_, (of, _))| *of == node).map(|(id, _)| id.raw());
                window.unwrap_or_else(|| {
                    assert_eq!(node, self.panel);
                    0
                })
            };
            (at(540.), at(10.))
        }
    }

    #[test]
    fn a_window_used_after_a_game_is_in_front_of_it_and_so_is_the_panel() {
        let mut shown = Shown::new();
        shown.open(1, None, false);
        shown.open(2, None, true);
        assert_eq!(shown.in_front(), (2, 2));
        shown.apply(Command::ActivateWindow(id(1)));
        assert_eq!(shown.in_front(), (1, 0));
        assert!(shown.desktop.layout.window(id(2)).unwrap().state.fullscreen);
        shown.apply(Command::ActivateWindow(id(2)));
        assert_eq!(shown.in_front(), (2, 2));
    }

    #[test]
    fn the_dialog_of_a_fullscreen_window_is_over_it() {
        let mut shown = Shown::new();
        shown.open(1, None, true);
        shown.open(2, Some(1), false);
        assert_eq!(shown.in_front(), (2, 1));
        shown.open(3, None, false);
        assert_eq!(shown.in_front(), (3, 0));
        // Its parent is set on the way, as xdg-shell allows.
        shown.apply(Command::SetParent { window: id(3), parent: Some(id(1)) });
        assert_eq!(shown.in_front(), (3, 1));
    }

    #[test]
    fn only_a_window_with_a_place_of_the_desktop_is_fitted_to_its_neighbours() {
        let mut shown = Shown::new();
        shown.open(1, None, false);
        let snap = |shown: &Shown| shown.scene.node(shown.desktop.windows[&id(1)].0).unwrap().snap;
        assert_eq!(snap(&shown), Snap::Size);
        for (maximized, tile) in [(true, None), (false, Some(Tile::Left))] {
            let state = WindowState { maximized, tile, ..WindowState::default() };
            shown.apply(Command::SetState { window: id(1), state });
            assert_eq!(snap(&shown), Snap::Edges);
            shown.apply(Command::SetState { window: id(1), state: WindowState::default() });
            assert_eq!(snap(&shown), Snap::Size);
        }
    }

    #[test]
    fn a_dialog_goes_with_its_minimized_parent() {
        let mut shown = Shown::new();
        shown.open(1, None, false);
        shown.open(2, None, false);
        shown.open(3, Some(2), false);
        assert_eq!(shown.in_front(), (3, 0));
        let state = |minimized| WindowState { minimized, ..WindowState::default() };
        shown.apply(Command::SetState { window: id(2), state: state(true) });
        assert_eq!(shown.in_front(), (1, 0));
        shown.apply(Command::SetState { window: id(2), state: state(false) });
        assert_eq!(shown.in_front(), (3, 0));
    }
}
