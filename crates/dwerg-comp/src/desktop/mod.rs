//! The layout as scene nodes, the overview, the switch between workspaces, and the wallpaper.

mod across;
mod grip;
mod hands;
mod message;
mod nodes;
mod number;
mod overview;
mod upload;
mod wallpaper;
mod worker;

use std::collections::{BTreeMap, BTreeSet};

use dwerg_anim::Motion;
use dwerg_layout::{Change, Command, Desktop, Level, OutputId, Size, View, WindowId, WindowState};
use dwerg_scene::{NodeId, ProgressId, Scene, Snap};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;

pub(crate) use grip::Hand;
pub(crate) use hands::{DRAGS, FLING, Swiped};
pub(crate) use message::{Text, write};
pub(crate) use nodes::Seen;
#[cfg(feature = "test-control")]
pub use upload::Uploads;
pub(crate) use upload::{Pixels, Room};

use self::wallpaper::Ground;
use crate::{State, TimerId, strip::LongPress};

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
    /// The lock, over the whole session.
    Lock,
    /// The screensaver, over everything.
    Saver,
}

impl Layer {
    pub(crate) const ALL: [Self; 16] = [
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
        Self::Saver,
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

/// The layout, its nodes, and where the overview is.
#[derive(Debug)]
pub struct DesktopState {
    layout: Desktop,
    /// What the outputs show, or are on their way to.
    view: View,
    /// What they showed when nothing moved last.
    rested: View,
    /// From the desktop at 0 over the window previews at 1 to the app grid at 2. Everything follows this one.
    overview: ProgressId,
    /// The nodes know their places in the overview. They do from its first step until the desktop is at rest again.
    play: bool,
    /// With reduced motion things are at their next place at once, and a cover hides that.
    still: bool,
    /// What the layout changes now is there at once, because it follows a hand or a display.
    jumps: bool,
    /// That cover is there now.
    covered: bool,
    /// The shell heard that the overview goes somewhere, and not yet that it is there.
    goes: bool,
    cover: overview::Cover,
    screens: BTreeMap<OutputId, nodes::Screen>,
    windows: BTreeMap<WindowId, nodes::Shown>,
    /// The nodes of windows on outputs beside their own.
    across: BTreeMap<WindowId, BTreeMap<OutputId, NodeId>>,
    /// Windows that the screen has somewhere else on the desktop than the layout.
    seen: BTreeMap<WindowId, Seen>,
    /// A fullscreen client keeps its configured size while its caret is above the keyboard.
    pub(crate) pan: Option<(WindowId, f64)>,
    /// The size of the picture of each window that has not answered since its border was let go. It is stretched for as
    /// long.
    stretched: BTreeMap<WindowId, Size>,
    /// Those whose node is a new one, without their surfaces.
    bare: Vec<WindowId>,
    /// The window whose preview is pointed at.
    hovered: Option<WindowId>,
    /// The previews that a hand carries.
    lifted: BTreeSet<WindowId>,
    hands: hands::Hands,
    pub(crate) long_press: Option<LongPress>,
    wallpaper: wallpaper::Wallpaper,
    sent: upload::Sent,
    worker: worker::Worker,
    rests: Option<TimerId>,
}

impl DesktopState {
    pub(crate) fn new(scene: &mut Scene) -> Self {
        Self {
            layout: Desktop::new(),
            view: View::Desktop,
            rested: View::Desktop,
            overview: scene.add_progress(Motion::at(0.)),
            play: false,
            still: false,
            jumps: false,
            covered: false,
            goes: false,
            cover: overview::Cover::default(),
            screens: BTreeMap::new(),
            windows: BTreeMap::new(),
            across: BTreeMap::new(),
            seen: BTreeMap::new(),
            pan: None,
            stretched: BTreeMap::new(),
            bare: Vec::new(),
            hovered: None,
            lifted: BTreeSet::new(),
            hands: hands::Hands::default(),
            long_press: None,
            wallpaper: wallpaper::Wallpaper::default(),
            sent: upload::Sent::default(),
            worker: worker::Worker::default(),
            rests: None,
        }
    }

    /// Has the layout go on from the last session, before it knows of any output.
    pub(crate) fn go_on(&mut self, layout: Desktop) {
        self.layout = layout;
    }

    /// Outputs, workspaces and windows. Changed with [`State::apply`] only.
    pub fn layout(&self) -> &Desktop {
        &self.layout
    }

    /// What the outputs show, or are on their way to.
    pub fn view(&self) -> View {
        self.view
    }

    /// Whether anything of the overview is in the picture, or can be with the next frame.
    pub(crate) fn has_overview(&self) -> bool {
        self.play
    }

    /// Whether the shell is to hear yet that the overview is there.
    pub(crate) fn overview_moves(&self) -> bool {
        self.goes
    }

    /// The node of a layer of an output.
    pub fn layer(&self, output: OutputId, layer: Layer) -> Option<NodeId> {
        self.screens.get(&output).map(|screen| screen.layers[layer as usize])
    }

    /// What everything in the overview follows.
    pub(crate) fn overview(&self) -> ProgressId {
        self.overview
    }

    /// Which workspace an output shows, counted as the shell knows them.
    pub(crate) fn switch(&self, output: OutputId) -> Option<ProgressId> {
        self.screens.get(&output).map(|screen| screen.dots)
    }
}

impl State {
    /// Does something to the layout, and brings the scene, the focus and the shell's model up to it. The one way to change
    /// where windows are.
    pub fn apply(&mut self, command: Command) {
        // Windows that open and close by themselves have other commands.
        let goes = matches!(
            command,
            Command::ActivateWindow(_)
                | Command::Press(_)
                | Command::Focus(_)
                | Command::Scroll { .. }
                | Command::ActivateWorkspace(_)
        );
        let from = self.desktop.layout.focus();
        self.apply_for_an_app(command);
        if goes {
            self.user_went(from, self.desktop.layout.focus());
        }
    }

    /// The same for what an app has asked for, which the user need not have wanted.
    pub(crate) fn apply_for_an_app(&mut self, mut command: Command) {
        if let Command::ActivateWindow(id) = command {
            self.restore_player(id);
        }
        self.command_is_aimed(&command);
        self.keep_video(&mut command);
        // The user picks a window, which may be the one in use beside a layer surface that has the keyboard.
        let picked = matches!(command, Command::ActivateWindow(id) | Command::Press(id) if self.desktop.layout.window(id).is_some());
        if picked {
            self.layers.window_used();
        }
        self.desktop.jumps = matches!(
            command,
            Command::Pull { .. } | Command::Drift { .. } | Command::SetOutputs(_) | Command::SetOutput(_)
        );
        let form = |state: WindowState| (state.minimized, state.maximized, state.fullscreen);
        if let Command::SetState { window, state } = command
            && self.desktop.layout.window(window).is_some_and(|window| form(window.state) != form(state))
        {
            self.window_leaves_hand(window);
        }
        let new = if let Command::AddWindow(new) = &command { Some(new.id) } else { None };
        self.keep_inherited_privacy(&command);
        let changes = self.desktop.layout.apply(command);
        self.layout_may_have_changed();
        self.session_changed();
        if changes.is_empty() {
            // A workspace without windows can have got another layout.
            self.tell_shell(&[]);
            return if picked {
                self.refresh_focus()
            };
        }
        let now = self.moment();
        let before = self.frames_before(&changes, now);
        self.desktop.still = self.settings.motion.reduced;
        self.desktop.follow(&mut self.scene, &changes, now);
        if changes.iter().any(|change| matches!(change, Change::Window(_))) {
            self.follow_minimized();
        }
        if changes.iter().any(|change| matches!(change, Change::Window(_) | Change::WindowRemoved(_))) {
            self.dim_behind_dialogs();
        }
        self.stack_leaving();
        self.stack_mark();
        self.follow_switch();
        self.arranged();
        std::mem::take(&mut self.desktop.bare).into_iter().for_each(|id| {
            self.show_window(id);
            self.darken(id, 0);
        });
        // A workspace that goes to another display takes along windows whose place on the desktop may be the same as before.
        if changes.iter().any(|change| matches!(change, Change::Output(_) | Change::Workspace(_) | Change::Focus(_))) {
            self.windows_placed();
        } else {
            for change in &changes {
                if let Change::Window(id) | Change::Place(id) = change {
                    self.window_placed(*id);
                }
            }
            // A quarter can go away while its neighbour keeps its geometry, focus and tiled edges.
            if changes
                .iter()
                .any(|change| matches!(change, Change::WindowRemoved(_) | Change::Window(_) | Change::Place(_)))
            {
                self.refresh_tile_corners(&changes);
            }
        }
        self.follow_sizes(&changes, before);
        new.into_iter().for_each(|window| self.opened_out_of_view(window));
        self.look_at_place_of_held();
        self.tell_shell(&changes);
        if changes.iter().any(|change| matches!(change, Change::Focus(_))) {
            self.layers.window_used();
        }
        self.fit_videos();
        self.focus_beside_player();
        self.refresh_focus();
        self.holds_changed();
        self.redraw_all();
    }

    pub(crate) fn add_output_nodes(&mut self, output: OutputId, size: (i32, i32), scale: f64) {
        let plain = Ground::of(&self.settings).color();
        let root = self.scene.set_output(output, size, scale, plain);
        let logical = |pixels: i32| (f64::from(pixels) / scale).round();
        self.desktop.add_layers(&mut self.scene, output, root, Size::new(logical(size.0), logical(size.1)), plain);
        self.add_cursor(output, root);
        self.show_backdrops();
        self.want_wallpaper();
    }

    /// An output has another size or scale. Its workspaces follow with the layout.
    pub(crate) fn resize_output_nodes(&mut self, output: OutputId, size: (i32, i32), scale: f64) {
        let plain = Ground::of(&self.settings).color();
        self.scene.set_output(output, size, scale, plain);
        let logical = |pixels: i32| (f64::from(pixels) / scale).round();
        self.desktop.resize_layers(&mut self.scene, output, Size::new(logical(size.0), logical(size.1)));
    }

    /// The node a window's surfaces are laid into, at its upper left corner.
    pub(crate) fn window_inside(&self, window: WindowId) -> Option<NodeId> {
        self.desktop.windows.get(&window).map(|shown| shown.inside)
    }

    /// The node a window has among the others.
    pub(crate) fn window_node(&self, window: WindowId) -> Option<NodeId> {
        self.desktop.windows.get(&window).map(|shown| shown.node)
    }

    pub(crate) fn pan_for_keyboard(&mut self, pan: Option<(WindowId, f64)>) {
        if self.desktop.pan != pan {
            let now = self.now();
            let before = std::mem::replace(&mut self.desktop.pan, pan);
            let changed = before.into_iter().chain(pan).map(|(id, _)| id);
            self.desktop.show_again(&mut self.scene, changed, now);
            self.refresh_pointer();
            self.redraw_all();
        }
    }

    /// Shows windows somewhere else on the desktop than where the layout has them, and all others where they belong.
    pub(crate) fn show_windows_at(&mut self, seen: BTreeMap<WindowId, Seen>) {
        if self.desktop.seen != seen {
            let now = self.now();
            let before = std::mem::replace(&mut self.desktop.seen, seen);
            self.desktop.show_again(&mut self.scene, before.into_keys(), now);
            self.refresh_pointer();
            self.redraw_all();
        }
    }

    /// The corner of a window that stays on its pixel when it gets another size: the upper left one, or the right or the
    /// lower edge in its place.
    pub(crate) fn keep_corner(&mut self, window: WindowId, right: bool, bottom: bool) {
        let node = self.window_node(window).and_then(|node| self.scene.node_mut(node));
        if let Some(node) = node.filter(|node| node.snap != Snap::Edges) {
            node.snap = if right || bottom { Snap::SizeFrom { right, bottom } } else { Snap::Size };
        }
    }

    /// A window's picture has this size now.
    pub(crate) fn resized(&mut self, id: WindowId, size: Size) {
        // A player can grow out of its corner into an ordinary window in one commit.
        if self.xdg.video(id).is_some()
            && !self.is_in_hand(id)
            && let Some(window) = self.desktop.layout().window(id)
            && window.rect.size() != size
            && let Some(output) = self.window_output(id).and_then(|on| self.desktop.layout().output(on))
        {
            let rect = dwerg_layout::Rect { width: size.width, height: size.height, ..window.rect };
            return self.apply(Command::SetRect { window: id, rect: rect.moved_into(output.beside_bar()) });
        }
        self.apply(Command::SetSize { window: id, size });
    }

    /// The scale a tree of surfaces is drawn at and how its display is turned, sent when it is known.
    pub(crate) fn scale_for(&self, root: &WlSurface) {
        let output = self.output_of(root).or_else(|| self.output_in_use());
        if let Some(info) = output.and_then(|output| self.outputs.info(output)) {
            self.set_scale(root, info.scale, info.transform);
        }
    }

    /// A button was pressed on a tree of surfaces, or on none.
    pub(crate) fn pressed_on(&mut self, root: Option<&WlSurface>) {
        if let Some(window) = root.and_then(|root| self.xdg.window(root).or_else(|| self.window_of_dialog(root))) {
            self.window_pressed(window);
        }
    }

    /// A strip goes to the column that was pressed when nothing is down any more, so that a selection stays under the
    /// pointer.
    pub(crate) fn press_ends(&mut self) {
        if self.has_hand_down() {
            return;
        }
        self.raise_pressed();
        if self.desktop.layout.is_pressed() {
            self.apply(Command::EndPress);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]
mod tests {
    use dwerg_anim::Time;
    use dwerg_layout::{Insets, NewWindow, Output, Point, Rect, Spot, Standing, Tile, WindowState};
    use dwerg_scene::{Color, Content, Node};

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
            Layer::Saver,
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
            let mut scene = Scene::new();
            let mut desktop = DesktopState::new(&mut scene);
            let black = Color { r: 0., g: 0., b: 0., a: 1. };
            let root = scene.set_output(output(), (1920, 1080), 1., black);
            desktop.add_layers(&mut scene, output(), root, Size::new(1920., 1080.), black);
            let mut panel = Node::new(Rect::new(0., 0., 1920., 32.), Content::Color(black.into()));
            panel.input = true;
            let panel = scene.insert(desktop.layer(output(), Layer::Panel).unwrap(), panel).unwrap();
            let mut shown = Self { desktop, scene, panel };
            let rect = Rect::new(0., 0., 1920., 1080.);
            let reserved = Insets { top: 32., ..Insets::default() };
            shown.apply(Command::SetOutputs(vec![Output { id: output(), rect, reserved, bar: reserved, notch: None }]));
            shown
        }

        fn apply(&mut self, command: Command) {
            let changes = self.desktop.layout.apply(command);
            self.desktop.follow(&mut self.scene, &changes, Time::ZERO);
        }

        fn open(&mut self, raw: u32, parent: Option<u32>, fullscreen: bool) {
            self.apply(Command::AddWindow(NewWindow {
                id: id(raw),
                output: None,
                workspace: None,
                place: None,
                parent: parent.map(id),
                size: Size::new(800., 600.),
                min_size: Size::default(),
                max_size: None,
                state: WindowState { fullscreen, ..WindowState::default() },
                focus: true,
                standing: Standing::Listed,
                sized: false,
                floats: None,
                modal: false,
            }));
            let node = self.scene.node_mut(self.desktop.windows[&id(raw)].node).unwrap();
            node.content = Content::Color(Color { r: 1., g: 1., b: 1., a: 1. }.into());
            node.input = true;
        }

        /// What is in front in the middle of the output, and at its top edge: a window's number, or 0 for the panel.
        fn in_front(&self) -> (u32, u32) {
            let at = |y| {
                let (node, _) = self.scene.hit(output(), Time::ZERO, Point::new(960., y), |_, _| true).unwrap();
                let window = self.desktop.windows.iter().find(|(_, shown)| shown.node == node).map(|(id, _)| id.raw());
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
        let snap = |shown: &Shown| shown.scene.node(shown.desktop.windows[&id(1)].node).unwrap().snap;
        assert_eq!(snap(&shown), Snap::Size);
        let on = shown.desktop.layout.window(id(1)).unwrap().workspace;
        let put = |spot| Command::Put { window: id(1), on, spot };
        let maximized = WindowState { maximized: true, ..WindowState::default() };
        for command in [Command::SetState { window: id(1), state: maximized }, put(Spot::Edge(Tile::Left))] {
            shown.apply(command);
            assert_eq!(snap(&shown), Snap::Edges);
            shown.apply(put(Spot::Own));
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
