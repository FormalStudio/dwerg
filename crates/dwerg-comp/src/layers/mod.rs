//! Layer-shell for every app: overlays, wallpapers and bars that are not the shell's. They are below the lock and the
//! authentication dialogs, and cannot take the keyboard from either.

mod place;

#[cfg(feature = "test-control")]
use dwerg_layout::Point;
use dwerg_layout::{OutputId, Rect, Size, View};
use dwerg_scene::{Content, Node, NodeId, Snap};
use smithay::{
    reexports::{
        wayland_protocols::xdg::shell::server::xdg_wm_base::{self, XdgWmBase},
        wayland_protocols_wlr::layer_shell::v1::server::zwlr_layer_shell_v1::{self, ZwlrLayerShellV1},
        wayland_server::{
            DisplayHandle,
            protocol::{wl_output::WlOutput, wl_surface::WlSurface},
        },
    },
    wayland::shell::{
        wlr_layer::{KeyboardInteractivity, Layer, LayerSurface, WlrLayerShellHandler, WlrLayerShellState},
        xdg::PopupSurface,
    },
};

use self::place::{Item, Wish, arrange};
use crate::{
    State,
    access::{Access, Restricted},
    desktop,
    output::Reserver,
    surface::surface_size,
};

struct Entry {
    layer: LayerSurface,
    /// None when the output is gone, and then all that is left to do for the client is to destroy it.
    on: Option<OutputId>,
    /// What its last commit asked for, from the one on that waits for a configure.
    wish: Option<Wish>,
    /// The size of its picture and what holds it, while it has one.
    shown: Option<(Size, NodeId)>,
    /// Where a test wants its corner, whatever it is anchored to.
    #[cfg(feature = "test-control")]
    put: Option<Point>,
}

/// The surfaces there are.
pub struct Layers {
    state: WlrLayerShellState,
    /// In the order in which they were made or came into their layer, so the last one of a layer is in front.
    all: Vec<Entry>,
    /// The one that has the keyboard on demand, since it appeared or was pressed on last.
    pressed: Option<WlSurface>,
}

impl Layers {
    pub(crate) fn new(display: &DisplayHandle, access: &Access) -> Self {
        let state = WlrLayerShellState::new_with_filter::<State, _>(display, access.filter(Restricted::LayerShell));
        Self { state, all: Vec::new(), pressed: None }
    }

    fn index(&self, root: &WlSurface) -> Option<usize> {
        self.all.iter().position(|entry| entry.layer.wl_surface() == root)
    }

    /// The output a layer surface is on.
    pub(crate) fn output(&self, root: &WlSurface) -> Option<OutputId> {
        self.all[self.index(root)?].on
    }

    /// What holds a layer surface and its popups, with its corner at the surface's.
    pub(crate) fn node(&self, root: &WlSurface) -> Option<NodeId> {
        self.all[self.index(root)?].shown.map(|(_, node)| node)
    }

    /// A window was picked, so it has the keyboard and not the surface that was pressed on.
    pub(crate) fn window_used(&mut self) {
        self.pressed = None;
    }
}

fn layer_of(layer: Layer) -> desktop::Layer {
    match layer {
        Layer::Background | Layer::Bottom => desktop::Layer::LayerBottom,
        Layer::Top => desktop::Layer::LayerTop,
        Layer::Overlay => desktop::Layer::LayerOverlay,
    }
}

impl State {
    /// Handles a commit in the tree of a layer surface. False when the root is none.
    pub(crate) fn commit_layer(&mut self, root: &WlSurface) -> bool {
        let Some(i) = self.layers.index(root) else { return false };
        let entry = &mut self.layers.all[i];
        let Some(on) = entry.on else { return true };
        let wish = entry.layer.with_cached_state(|state| Wish::from(state));
        let before = entry.wish.replace(wish);
        match (surface_size(root), entry.shown) {
            (None, Some(_)) => {
                // It begins again with a commit that asks for a configure.
                entry.wish = None;
                self.hide_layer(i);
            }
            (None, None) => {
                self.scale_for(root);
                self.arrange_layers(on);
                return true;
            }
            (Some(size), Some((old, _))) if old == size && before == Some(wish) => return true,
            (Some(size), Some((_, node))) => {
                entry.shown = Some((size, node));
                if before.is_none_or(|before| before.layer != wish.layer) {
                    self.put_in_layer(i, on, wish.layer);
                }
            }
            (Some(size), None) => {
                let Some(layer) = self.desktop.layer(on, layer_of(wish.layer)) else { return true };
                let node = Node { snap: Snap::Edges, ..Node::new(Rect::default(), Content::None) };
                let Some(node) = self.scene.insert(layer, node) else { return true };
                self.layers.all[i].shown = Some((size, node));
                self.put_in_layer(i, on, wish.layer);
                self.show_tree(root, node);
                self.layer_appeared(root, on, wish);
            }
        }
        self.arrange_layers(on);
        self.refresh_focus();
        true
    }

    /// A launcher asks for the keyboard on demand and has it at once. It does not get it later when somebody else has it
    /// now: the lock, the shell, a menu or a surface that wants it always.
    fn layer_appeared(&mut self, root: &WlSurface, on: OutputId, wish: Wish) {
        let taken = self.is_locked()
            || self.shell_focus().is_some()
            || self.menu().is_some()
            || self.exclusive_layer().is_some();
        if wish.keyboard == KeyboardInteractivity::OnDemand && self.is_over_windows(on, wish.layer) && !taken {
            self.layers.pressed = Some(root.clone());
        }
    }

    /// Whether a layer is in front of the windows of an output, a fullscreen one included.
    fn is_over_windows(&self, on: OutputId, layer: Layer) -> bool {
        layer == Layer::Overlay || layer == Layer::Top && !self.is_covered(on)
    }

    /// Takes the keyboard on demand from a surface that a fullscreen window covers. It is not given back afterwards.
    pub(crate) fn leave_covered_layer(&mut self) {
        let entry = self.layers.pressed.as_ref().and_then(|root| self.layers.index(root)).map(|i| &self.layers.all[i]);
        if let Some(Entry { on: Some(on), wish: Some(wish), .. }) = entry
            && wish.layer != Layer::Overlay
            && self.is_covered(*on)
        {
            self.layers.pressed = None;
        }
    }

    /// Puts a surface in front of the others of a layer.
    fn put_in_layer(&mut self, i: usize, on: OutputId, layer: Layer) {
        let entry = self.layers.all.remove(i);
        if let (Some((_, node)), Some(to)) = (entry.shown, self.desktop.layer(on, layer_of(layer))) {
            self.scene.reparent(node, to);
            // `background` and `bottom` share one.
            if layer == Layer::Background {
                let others = self.layers.all.iter().filter(|other| other.on == Some(on));
                let bottom = others.filter(|other| other.wish.is_some_and(|wish| wish.layer == Layer::Bottom));
                for (_, node) in bottom.filter_map(|other| other.shown).collect::<Vec<_>>() {
                    self.scene.restack(node, None);
                }
            }
        }
        self.layers.all.push(entry);
    }

    /// Places all layer surfaces of an output, keeps windows out of what they reserve, and tells each the size to draw at.
    pub(crate) fn arrange_layers(&mut self, on: OutputId) {
        let Some(output) = self.outputs.rect(on) else { return };
        let those: Vec<_> = self.layers.all.iter().filter(|entry| entry.on == Some(on)).collect();
        let (those, items): (Vec<_>, Vec<_>) = those
            .into_iter()
            .filter_map(|entry| Some((entry, Item { wish: entry.wish?, picture: entry.shown.map(|(size, _)| size) })))
            .unzip();
        let (placed, kept) = arrange(output.size(), self.outputs.reserved(on, Reserver::Panel), &items);
        let mut moved = Vec::new();
        #[cfg(feature = "test-control")]
        let placed = those.iter().zip(placed).map(|(entry, mut placed)| {
            if let Some(at) = entry.put {
                (placed.rect.x, placed.rect.y) = (at.x - output.x, at.y - output.y);
            }
            placed
        });
        for (entry, placed) in those.iter().zip(placed) {
            let size = (placed.size.width.round() as i32, placed.size.height.round() as i32);
            entry.layer.with_pending_state(|state| state.size = Some(size.into()));
            entry.layer.send_pending_configure();
            if let Some(node) = entry.shown.and_then(|(_, node)| self.scene.node_mut(node))
                && node.rect.at_rest() != placed.rect
            {
                node.rect = placed.rect.into();
                moved.push(entry.layer.wl_surface().clone());
            }
        }
        self.reserve(on, Reserver::Layers, kept);
        moved.iter().for_each(|root| self.place_popups_again(root));
    }

    /// Takes a surface out of the picture. The keyboard is still to be given to whom it belongs then.
    fn hide_layer(&mut self, i: usize) {
        let entry = &mut self.layers.all[i];
        let root = entry.layer.wl_surface().clone();
        let Some((_, node)) = entry.shown.take() else { return };
        self.layers.pressed.take_if(|pressed| *pressed == root);
        self.dismiss_popups_of(&root);
        self.drop_tree(&root);
        self.scene.remove(node);
    }

    /// A surface is gone, or is no layer surface any more.
    pub(crate) fn layer_lost(&mut self, root: &WlSurface) {
        let Some(i) = self.layers.index(root) else { return };
        self.hide_layer(i);
        if let Some(on) = self.layers.all.remove(i).on {
            self.arrange_layers(on);
        }
        self.refresh_focus();
        self.redraw_all();
    }

    /// An output is gone. Its surfaces are not put on another one, since only their client knows what they are for.
    pub(crate) fn finish_layers(&mut self, output: OutputId) {
        for i in 0..self.layers.all.len() {
            if self.layers.all[i].on == Some(output) {
                self.hide_layer(i);
                self.layers.all[i].on = None;
                self.layers.all[i].layer.send_close();
            }
        }
        self.refresh_focus();
    }

    /// Moves the upper left corner of the layer surface that is the one looked for.
    #[cfg(feature = "test-control")]
    pub(crate) fn put_layer(&mut self, at: Point, is_it: impl Fn(&WlSurface) -> bool) {
        let Some(entry) = self.layers.all.iter_mut().find(|entry| is_it(entry.layer.wl_surface())) else { return };
        entry.put = Some(at);
        if let Some(on) = entry.on {
            self.arrange_layers(on);
            self.refresh_pointer();
        }
    }

    /// Where a layer surface is on the desktop.
    pub(crate) fn layer_rect(&self, root: &WlSurface) -> Option<Rect> {
        let output = self.outputs.rect(self.layers.output(root)?)?;
        let rect = self.scene.node(self.layers.node(root)?)?.rect.at_rest();
        Some(Rect::new(output.x + rect.x, output.y + rect.y, rect.width, rect.height))
    }

    /// The layer surface that has the keyboard, when neither the lock nor a surface of the shell wants it: the frontmost one
    /// that asks for it always, else the one that has it on demand.
    pub(crate) fn layer_focus(&self) -> Option<WlSurface> {
        let pressed = || {
            let entry = &self.layers.all[self.layers.index(self.layers.pressed.as_ref()?)?];
            entry.wish.filter(|wish| wish.keyboard != KeyboardInteractivity::None).map(|_| entry)
        };
        self.exclusive_layer().or_else(pressed).map(|entry| entry.layer.wl_surface().clone())
    }

    /// The frontmost surface that wants the keyboard always. One that a fullscreen window covers does not count.
    fn exclusive_layer(&self) -> Option<&Entry> {
        let wanting = |entry: &&Entry| {
            let Entry { on: Some(on), wish: Some(wish), shown: Some(_), .. } = entry else { return false };
            wish.keyboard == KeyboardInteractivity::Exclusive && self.is_over_windows(*on, wish.layer)
        };
        self.layers.all.iter().filter(wanting).max_by_key(|entry| entry.wish.map(|wish| wish.layer as u8))
    }

    /// Whether a fullscreen window is over the panel and the `top` layer of an output.
    fn is_covered(&self, output: OutputId) -> bool {
        let layout = self.desktop.layout();
        let shown = layout.active_workspace(output);
        let mut windows = layout.workspaces(output).filter(|w| Some(w.id) == shown).flat_map(|w| &w.windows);
        self.desktop.view() == View::Desktop && windows.any(|id| layout.is_over_panel(*id) && layout.is_visible(*id))
    }

    /// A press on a tree of surfaces, or on none, that closed nothing.
    pub(crate) fn layer_pressed(&mut self, root: Option<&WlSurface>) {
        let entry = root.and_then(|root| self.layers.index(root)).map(|i| &self.layers.all[i]);
        self.layers.pressed = match entry.map(|entry| entry.wish.map(|wish| wish.keyboard)) {
            // Somebody who types into one of them may use another that has no use for keys.
            Some(None | Some(KeyboardInteractivity::None)) => return,
            Some(_) => root.cloned(),
            None if root.is_some_and(|root| self.shell_output(root).is_some()) => return,
            None => None,
        };
        self.refresh_focus();
    }
}

impl WlrLayerShellHandler for State {
    fn shell_state(&mut self) -> &mut WlrLayerShellState {
        &mut self.layers.state
    }

    fn new_layer_surface(&mut self, layer: LayerSurface, output: Option<WlOutput>, _: Layer, _: String) {
        let root = layer.wl_surface();
        let error = if self.layers.index(root).is_some() {
            Some((zwlr_layer_shell_v1::Error::Role, "the wl_surface is a layer surface already"))
        } else if surface_size(root).is_some() {
            Some((zwlr_layer_shell_v1::Error::AlreadyConstructed, "the wl_surface has a buffer"))
        } else {
            None
        };
        if let Some((error, message)) = error {
            return self.end_client::<ZwlrLayerShellV1>(layer.shell_surface(), error, message);
        }
        let focused = || self.window_output(self.desktop.layout().focus()?);
        let on = match output {
            // It may have gone a moment ago.
            Some(output) => self.outputs.from_resource(&output),
            None => focused().or_else(|| self.output_in_use()),
        };
        if on.is_none() {
            layer.send_close();
        }
        self.layers.all.push(Entry {
            layer,
            on,
            wish: None,
            shown: None,
            #[cfg(feature = "test-control")]
            put: None,
        });
    }

    fn new_popup(&mut self, parent: LayerSurface, popup: PopupSurface) {
        if !self.adopt_popup(popup.xdg_popup(), parent.wl_surface()) {
            let error = xdg_wm_base::Error::InvalidPopupParent;
            self.end_client::<XdgWmBase>(popup.xdg_popup(), error, "it has a parent, or was committed already");
        }
    }

    fn layer_destroyed(&mut self, layer: LayerSurface) {
        self.layer_lost(layer.wl_surface());
    }
}
