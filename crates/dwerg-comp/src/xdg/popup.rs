//! Popups of windows, of the shell's surfaces and of layer surfaces.
//!
//! Smithay's `PopupManager` is not used: it walks from a popup to its parents without an end, so a client that makes a
//! popup its own grandparent would stop the compositor. Here a popup hangs from a surface that was there before it.

mod unfold;

use std::collections::{BTreeSet, HashSet};

use dwerg_layout::{Point, Rect, WindowId};
use dwerg_scene::{Content, Node, NodeId};
use smithay::{
    reexports::{
        wayland_protocols::xdg::shell::server::{
            xdg_popup::{self, XdgPopup},
            xdg_wm_base::{self, XdgWmBase},
        },
        wayland_server::{Client, Resource, protocol::wl_surface::WlSurface},
    },
    utils::{Logical, Rectangle},
    wayland::{
        compositor::with_states,
        shell::xdg::{PopupSurface, PositionerState, XdgPopupSurfaceData},
    },
};

pub(super) use unfold::Leaving;

use super::Xdg;
use crate::{
    State,
    surface::{DEEPEST, geometry, root_of},
};

pub struct Popup {
    popup: PopupSurface,
    /// What it hangs from: a window, a surface of the shell or another popup that is older. None until a surface that is
    /// no `xdg_surface` takes it.
    parent: Option<WlSurface>,
    /// Where it asked to be. Smithay forgets it when the popup is hidden, and it may be shown again.
    positioner: PositionerState,
    /// At its place, and holds its tree. There while it is shown.
    node: Option<NodeId>,
    look: unfold::Look,
    /// The middle of what it hangs from, as a share of its rectangle.
    anchor: Point,
    /// It is a menu: it gets the keys, and a press beside it closes it.
    grabs: bool,
    /// It was told to go. It stays here until the client destroys it.
    dismissed: bool,
}

impl Xdg {
    fn popup(&self, surface: &WlSurface) -> Option<usize> {
        self.popups.iter().position(|popup| popup.popup.wl_surface() == surface)
    }

    pub(super) fn popup_of(&self, surface: &WlSurface) -> Option<&PopupSurface> {
        self.popup(surface).map(|i| &self.popups[i].popup)
    }

    /// The popups that hang from a surface and from one another, those that others hang from first.
    fn popups_of(&self, base: &WlSurface) -> Vec<usize> {
        #[allow(clippy::mutable_key_type, reason = "its hash is made of its number")]
        let mut above = HashSet::from([base]);
        let mut all = Vec::new();
        // What a popup hangs from is older, so it comes before it.
        for (i, popup) in self.popups.iter().enumerate() {
            if popup.parent.as_ref().is_some_and(|parent| above.contains(parent)) {
                above.insert(popup.popup.wl_surface());
                all.push(i);
            }
        }
        all
    }

    /// The surface that a popup and the popups under it hang from. For every other surface, that surface.
    pub(crate) fn base(&self, root: &WlSurface) -> WlSurface {
        let mut base = root.clone();
        while let Some(parent) = self.popup(&base).and_then(|i| self.popups[i].parent.clone()) {
            base = parent;
        }
        base
    }
}

impl State {
    pub(crate) fn private_popups<'a>(&'a self, private: &'a BTreeSet<WindowId>) -> impl Iterator<Item = NodeId> + 'a {
        self.xdg.popups.iter().filter_map(|popup| {
            let base = self.xdg.base(popup.popup.wl_surface());
            popup.node.filter(|_| self.xdg.window(&base).is_some_and(|id| private.contains(&id)))
        })
    }

    /// Whether a popup hangs from the one that types into the focused app. A menu that does gets its keys as that one does,
    /// and leaves the app its focus and its own menus.
    fn is_typists(&self, popup: &Popup) -> bool {
        self.shell_typist().is_some_and(|typist| self.xdg.base(popup.popup.wl_surface()) == *typist)
    }

    fn innermost(&self, typists: bool) -> Option<&WlSurface> {
        let open = |popup: &&Popup| popup.grabs && popup.node.is_some() && self.is_typists(popup) == typists;
        self.xdg.popups.iter().rfind(open).map(|popup| popup.popup.wl_surface())
    }

    /// The menu that has the focus, which is the innermost one.
    pub(crate) fn menu(&self) -> Option<&WlSurface> {
        self.innermost(false)
    }

    /// The menu of the popup that types into the focused app.
    pub(crate) fn typists_menu(&self) -> Option<&WlSurface> {
        self.innermost(true)
    }

    /// Whether a press on a surface, or on none, is beside the open menus. For a menu of an app only one on another app is,
    /// since the app closes its own menus, and a popup that types into that app is not. The shell's close on their own
    /// surface as well.
    pub(crate) fn is_beside_menus(&self, pressed: Option<&WlSurface>) -> bool {
        let Some(menu) = self.typists_menu().or_else(|| self.menu()) else { return false };
        let Some(pressed) = pressed else { return true };
        if self.shell_output(&self.xdg.base(menu)).is_none() {
            let types = self.shell_typist() == Some(&self.xdg.base(&root_of(pressed)));
            return !types && !pressed.id().same_client_as(&menu.id());
        }
        self.xdg.popup(&root_of(pressed)).is_none_or(|i| !self.xdg.popups[i].grabs)
    }

    pub(super) fn add_popup(&mut self, popup: PopupSurface, positioner: PositionerState) {
        let parent = popup.get_parent_surface();
        let mut dismissed = false;
        if let Some(parent) = &parent {
            let above = self.xdg.popup(parent);
            if above.is_none() && self.xdg.window(parent).is_none() {
                let error = xdg_wm_base::Error::InvalidPopupParent;
                let message = "the parent is neither a window nor an older popup";
                return self.end_client::<XdgWmBase>(popup.xdg_popup(), error, message);
            }
            dismissed = above.is_some_and(|i| self.xdg.popups[i].dismissed);
        }
        let place = self.popup_place(parent.as_ref(), &positioner);
        popup.with_pending_state(|state| (state.geometry, state.positioner) = (place, positioner));
        if dismissed {
            popup.send_popup_done();
        }
        self.xdg.popups.push(Popup {
            popup,
            parent,
            positioner,
            node: None,
            look: Default::default(),
            anchor: Point::default(),
            grabs: false,
            dismissed,
        });
        let mut depth = 0;
        let mut at = Some(self.xdg.popups.len() - 1);
        while let Some(i) = at {
            depth += 1;
            at = self.xdg.popups[i].parent.as_ref().and_then(|parent| self.xdg.popup(parent));
        }
        if depth > DEEPEST
            && let Some(last) = self.xdg.popups.last()
        {
            let error = xdg_wm_base::Error::InvalidPopupParent;
            let message = format!("over {DEEPEST} popups in each other");
            self.end_client::<XdgWmBase>(last.popup.xdg_popup(), error, &message);
        }
    }

    /// Hangs a popup that was made without a parent from a surface that is no `xdg_surface`. False when it has a parent or
    /// was committed already.
    pub(crate) fn adopt_popup(&mut self, popup: &XdgPopup, parent: &WlSurface) -> bool {
        let known = self.xdg.state.get_popup(popup).and_then(|popup| self.xdg.popup(popup.wl_surface()));
        let Some(i) = known.filter(|i| self.xdg.popups[*i].parent.is_none()) else { return false };
        let popup = self.xdg.popups[i].popup.clone();
        if popup.is_initial_configure_sent() {
            return false;
        }
        set_parent(popup.wl_surface(), parent);
        self.xdg.popups[i].parent = Some(parent.clone());
        let place = self.popup_place(Some(parent), &self.xdg.popups[i].positioner);
        popup.with_pending_state(|state| state.geometry = place);
        true
    }

    /// Where a popup goes, from the corner of its parent's geometry: where it asked to be, or beside that where it is on
    /// the output.
    fn popup_place(&self, parent: Option<&WlSurface>, positioner: &PositionerState) -> Rectangle<i32, Logical> {
        let room = parent.and_then(|parent| {
            let base = self.xdg.base(parent);
            let output = self.output_of(&base)?;
            let window = self.xdg.window(&base).and_then(|id| self.desktop.layout().window(id));
            let room = match window {
                Some(window) => self.room(output, window.state.fullscreen)?,
                None => self.outputs.rect(output)?,
            };
            let anchor = positioner.anchor_rect;
            let (corner, by) = (self.geometry_corner(parent)?, self.shell_shift(parent, of(anchor)));
            let corner = Point::new(corner.x + by.x, corner.y + by.y);
            Some(Rect::new(room.x - corner.x, room.y - corner.y, room.width, room.height))
        });
        let Some(room) = room else { return positioner.get_geometry() };
        let corner = (room.x.round() as i32, room.y.round() as i32);
        let size = (room.width.round() as i32, room.height.round() as i32);
        positioner.get_unconstrained_geometry(Rectangle::new(corner.into(), size.into()))
    }

    /// The corner of the geometry of a window, a popup or a surface of the shell, on the desktop and at rest.
    pub(crate) fn geometry_corner(&self, root: &WlSurface) -> Option<Point> {
        let base = self.xdg.base(root);
        let window = self.xdg.window(&base).and_then(|id| self.desktop.layout().window(id));
        let under_bar = |rect: Rect, bar: f64| Rect { y: rect.y + bar, ..rect };
        let window = window.map(|window| {
            let lift = self.desktop.pan.filter(|(id, _)| *id == window.id).map_or(0., |(_, lift)| lift);
            under_bar(window.rect, self.bar_height(window.id) - lift)
        });
        let rect = window.or_else(|| self.shell_rect(&base)).or_else(|| self.layer_rect(&base));
        let corner = rect.map(|rect| Point::new(rect.x, rect.y));
        let mut corner = corner.or_else(|| self.method_popup_corner(&base))?;
        let mut at = self.xdg.popup(root);
        while let Some(i) = at {
            let place = self.xdg.popups[i].popup.with_pending_state(|state| state.geometry.loc);
            corner = Point::new(corner.x + f64::from(place.x), corner.y + f64::from(place.y));
            at = self.xdg.popups[i].parent.as_ref().and_then(|parent| self.xdg.popup(parent));
        }
        Some(corner)
    }

    pub(super) fn reposition_popup(&mut self, popup: &PopupSurface, positioner: PositionerState, token: u32) {
        let Some(i) = self.xdg.popup(popup.wl_surface()) else { return };
        let place = self.popup_place(self.xdg.popups[i].parent.as_ref(), &positioner);
        self.xdg.popups[i].positioner = positioner;
        popup.with_pending_state(|state| (state.geometry, state.positioner) = (place, positioner));
        popup.send_repositioned(token);
    }

    /// The popups of a window or a surface of the shell go to another output with it.
    pub(crate) fn popups_on_output(&mut self, base: &WlSurface) {
        for i in self.xdg.popups_of(base) {
            self.tree_on_output(&self.xdg.popups[i].popup.wl_surface().clone());
        }
    }

    /// Finds a place again for the popups that want one when what they hang from moves.
    pub(crate) fn place_popups_again(&mut self, base: &WlSurface) {
        for i in self.xdg.popups_of(base) {
            let Popup { popup, parent, positioner, node, .. } = &self.xdg.popups[i];
            if node.is_none() || !positioner.reactive {
                continue;
            }
            let place = self.popup_place(parent.as_ref(), positioner);
            popup.with_pending_state(|state| state.geometry = place);
            if let Err(error) = popup.send_pending_configure() {
                tracing::debug!(%error, "a popup keeps its place");
            }
        }
    }

    /// Handles a commit in the tree of a popup. False when the root is none.
    pub(crate) fn commit_popup(&mut self, root: &WlSurface) -> bool {
        let Some(i) = self.xdg.popup(root) else { return false };
        let popup = self.xdg.popups[i].popup.clone();
        let Some(parent) = self.xdg.popups[i].parent.clone() else { return true };
        let Some(geometry) = geometry(root) else {
            if self.xdg.popups[i].node.is_some() {
                self.hide_popup(i);
                // Smithay forgets all of this with the picture, and a popup may be shown again.
                set_parent(root, &parent);
                let positioner = self.xdg.popups[i].positioner;
                let place = self.popup_place(Some(&parent), &positioner);
                popup.with_pending_state(|state| (state.geometry, state.positioner) = (place, positioner));
                self.refresh_focus();
            } else if !popup.is_initial_configure_sent() {
                self.scale_for(root);
                if let Err(error) = popup.send_configure() {
                    tracing::debug!(%error, "a popup without a first configure");
                }
            }
            return true;
        };
        if self.xdg.popups[i].dismissed {
            return true;
        }
        let (place, hangs) = popup
            .with_committed_state(|state| state.map(|state| (state.geometry.loc, state.positioner.anchor_rect)))
            .unwrap_or_default();
        let (rect, hangs) = (Rect::new(place.x.into(), place.y.into(), geometry.width, geometry.height), of(hangs));
        self.xdg.popups[i].anchor = unfold::anchor(rect, hangs);
        if self.xdg.popups[i].node.is_none() {
            let Some((above, at)) = self.popup_layer(&parent, hangs) else {
                self.dismiss(i);
                return true;
            };
            let laid = Rect::new(at.x + rect.x, at.y + rect.y, rect.width, rect.height);
            let Some(node) = self.scene.insert(above, Node::new(laid, Content::None)) else { return true };
            self.xdg.popups[i].node = Some(node);
            self.show_tree(root, node);
            self.unfold(i);
            self.refresh_focus();
        } else if let Some((_, at)) = self.popup_layer(&parent, hangs)
            && let Some(node) = self.xdg.popups[i].node.and_then(|node| self.scene.node_mut(node))
        {
            node.rect = Rect::new(at.x + rect.x, at.y + rect.y, rect.width, rect.height).into();
        }
        self.move_tree(root, Point::new(-geometry.x, -geometry.y));
        true
    }

    /// The node that holds the popups of a surface, and where in it the corner is that their places count from, for one
    /// that hangs from `rect`.
    fn popup_layer(&self, parent: &WlSurface, rect: Rect) -> Option<(NodeId, Point)> {
        if let Some(i) = self.xdg.popup(parent) {
            return Some((self.xdg.popups[i].node?, Default::default()));
        }
        let id = self.xdg.window(parent);
        let window = id.and_then(|id| self.window_inside(id));
        match window.or_else(|| self.layers.node(parent)) {
            Some(node) => Some((node, Point::new(0., id.map_or(0., |id| self.bar_height(id))))),
            None => self.shell_popup_layer(parent, rect),
        }
    }

    /// A popup asks for the keyboard and for presses beside it. Only a client that the user is at gets that,
    /// and none beside the lock or a dialog.
    pub(super) fn grab_popup(&mut self, popup: &PopupSurface) {
        let Some(i) = self.xdg.popup(popup.wl_surface()).filter(|i| !self.xdg.popups[*i].dismissed) else { return };
        let above = self.xdg.popups[i].parent.as_ref().and_then(|parent| self.xdg.popup(parent));
        if above.is_some_and(|above| !self.xdg.popups[above].grabs) {
            let error = xdg_popup::Error::InvalidGrab;
            return popup.xdg_popup().post_error(error, "the parent is a popup without a grab");
        }
        let base = self.xdg.base(popup.wl_surface());
        let kept_out = !self.modal_lets(&base);
        if kept_out || !popup.wl_surface().client().is_some_and(|client| self.is_used(&client)) {
            return self.dismiss(i);
        }
        // Another menu of the same or of another client closes for this one, but not what this one hangs from, nor what the
        // app has open for one that types into it.
        let mut keep = vec![i];
        while let Some(above) = keep.last().and_then(|i| self.xdg.popups[*i].parent.as_ref()) {
            let Some(above) = self.xdg.popup(above) else { break };
            keep.push(above);
        }
        let typists = self.is_typists(&self.xdg.popups[i]);
        for other in (0..self.xdg.popups.len()).rev() {
            let popup = &self.xdg.popups[other];
            if popup.grabs && !keep.contains(&other) && self.is_typists(popup) == typists {
                self.dismiss(other);
            }
        }
        self.xdg.popups[i].grabs = true;
    }

    /// Closes the menus of the popup that types into the focused app, or all others, and says whether there was one.
    pub(crate) fn dismiss_menus(&mut self, typists: bool) -> bool {
        let mut any = false;
        for i in (0..self.xdg.popups.len()).rev() {
            let popup = &self.xdg.popups[i];
            if popup.grabs && !popup.dismissed && self.is_typists(popup) == typists {
                self.dismiss(i);
                any = true;
            }
        }
        any
    }

    /// Closes the popups of a surface that is hidden or gone, the innermost first.
    pub(crate) fn dismiss_popups_of(&mut self, base: &WlSurface) {
        for i in self.xdg.popups_of(base).into_iter().rev() {
            if !std::mem::replace(&mut self.xdg.popups[i].dismissed, true) {
                self.take_off(i);
                self.xdg.popups[i].popup.send_popup_done();
            }
        }
    }

    /// Closes a popup and those that hang from it.
    fn dismiss(&mut self, i: usize) {
        if !std::mem::replace(&mut self.xdg.popups[i].dismissed, true) {
            self.hide_popup(i);
            self.xdg.popups[i].popup.send_popup_done();
        }
    }

    /// Takes a popup out of the picture, and closes those that hang from it.
    fn hide_popup(&mut self, i: usize) {
        self.dismiss_popups_of(&self.xdg.popups[i].popup.wl_surface().clone());
        self.take_off(i);
    }

    fn take_off(&mut self, i: usize) {
        if let Some(node) = self.xdg.popups[i].node.take() {
            self.fold(i, node);
        }
        let had_keys = std::mem::take(&mut self.xdg.popups[i].grabs) && self.is_typists(&self.xdg.popups[i]);
        if had_keys {
            self.may_have_given_back();
        }
    }

    pub(super) fn remove_popup(&mut self, popup: &PopupSurface) {
        let Some(i) = self.xdg.popup(popup.wl_surface()) else { return };
        let hangs = |child: &Popup| child.node.is_some() && child.parent.as_ref() == Some(popup.wl_surface());
        if let Some(child) = self.xdg.popups.iter().find(|child| hangs(child)) {
            let error = xdg_wm_base::Error::NotTheTopmostPopup;
            let message = "a popup was destroyed before the one that hangs from it";
            self.end_client::<XdgWmBase>(child.popup.xdg_popup(), error, message);
        }
        self.hide_popup(i);
        self.xdg.popups.remove(i);
        // The surface can become a popup again, also one that hangs from a child it has now.
        let children = self.xdg.popups.iter_mut().filter(|child| child.parent.as_ref() == Some(popup.wl_surface()));
        children.for_each(|child| child.parent = None);
        self.refresh_focus();
        self.redraw_all();
    }

    /// Whether the user has just done something with a client: it has the keyboard, borrows it, or got the last press.
    fn is_used(&self, client: &Client) -> bool {
        let typist = self.shell_typist().filter(|_| self.borrows_keys()).and_then(Resource::client);
        self.last_used().is_some_and(|last| *last == client.id())
            || self.keyboard_focus().and_then(|focus| focus.client()).is_some_and(|focused| focused.id() == client.id())
            || typist.is_some_and(|typist| typist.id() == client.id())
    }
}

fn of(rect: Rectangle<i32, Logical>) -> Rect {
    Rect::new(rect.loc.x.into(), rect.loc.y.into(), rect.size.w.into(), rect.size.h.into())
}

fn set_parent(popup: &WlSurface, parent: &WlSurface) {
    with_states(popup, |states| {
        if let Some(mut data) = states.data_map.get::<XdgPopupSurfaceData>().and_then(|data| data.lock().ok()) {
            data.parent = Some(parent.clone());
        }
    });
}
