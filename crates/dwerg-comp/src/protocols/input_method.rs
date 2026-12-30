//! The windows that an input method shows at the caret: what it has to choose from while somebody types. They hang from no
//! window. The caret says where they are, and they are over everything but the lock, since a field can be in a dialog.

use dwerg_layout::{OutputId, Point, Rect, Size, View};
use dwerg_scene::{Content, Node, NodeId};
use smithay::{
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{Logical, Rectangle},
    wayland::input_method::{InputMethodHandler, PopupSurface},
};

use crate::{
    State,
    desktop::Layer,
    input::hotkeys::is_shells,
    surface::{root_of, surface_size},
};

/// Between the line with the caret and one of these.
const GAP: f64 = 4.;

struct Candidates {
    popup: PopupSurface,
    /// The input method has a field to show it for.
    wanted: bool,
    shown: Option<Shown>,
}

/// Where one is.
struct Shown {
    output: OutputId,
    node: NodeId,
    /// On the desktop.
    rect: Rect,
    /// The caret, as the input method knows it: from the corner of the popup. None once Smithay has told it another one.
    caret: Option<Rect>,
}

/// Those there are.
#[derive(Default)]
pub(super) struct Methods(Vec<Candidates>);

/// Where one of this size goes for a caret, on an output: under it, or over it when there is no room below.
fn beside(caret: Rect, size: Size, output: Rect) -> Rect {
    let (right, bottom) = (output.x + output.width, output.y + output.height);
    let (below, above) = (caret.y + caret.height + GAP, caret.y - GAP - size.height);
    let y = if below + size.height > bottom && above >= output.y { above } else { below };
    let within = |at: f64, least: f64, most: f64| at.min(most).max(least).round();
    let (x, y) = (within(caret.x, output.x, right - size.width), within(y, output.y, bottom - size.height));
    Rect::new(x, y, size.width, size.height)
}

impl State {
    /// Whether a surface is one of these.
    pub(crate) fn is_method_popup(&self, root: &WlSurface) -> bool {
        self.protocols.methods.0.iter().any(|one| one.popup.wl_surface() == root)
    }

    fn shown_method_popup(&self, root: &WlSurface) -> Option<&Shown> {
        self.protocols.methods.0.iter().find(|one| one.popup.wl_surface() == root)?.shown.as_ref()
    }

    pub(crate) fn output_of_method_popup(&self, root: &WlSurface) -> Option<OutputId> {
        self.shown_method_popup(root).map(|shown| shown.output)
    }

    /// Its corner on the desktop.
    pub(crate) fn method_popup_corner(&self, root: &WlSurface) -> Option<Point> {
        self.shown_method_popup(root).map(|shown| Point::new(shown.rect.x, shown.rect.y))
    }

    /// A surface was committed. Says whether it is one of these.
    pub(crate) fn commit_method_popup(&mut self, root: &WlSurface) -> bool {
        let is_one = self.is_method_popup(root);
        if is_one {
            self.place_method_popups();
        }
        is_one
    }

    /// A surface is destroyed.
    pub(crate) fn method_popup_lost(&mut self, surface: &WlSurface) {
        for one in self.protocols.methods.0.extract_if(.., |one| one.popup.wl_surface() == surface).collect::<Vec<_>>()
        {
            self.take_off_method_popup(surface, one.shown);
        }
    }

    /// The caret that they are for, or none while nobody sees it.
    fn caret_for_methods(&self) -> Option<Rect> {
        if self.is_locked() || self.is_private() {
            return None;
        }
        let focus = self.keyboard_focus()?;
        // Behind the overview a window is a preview, and its caret is nowhere near where the app has it.
        let is_seen = self.desktop.view() == View::Desktop && !self.desktop.overview_moves() || is_shells(&focus);
        self.text_field()?.caret.filter(|_| is_seen)
    }

    /// Puts each of them to the caret, or takes it away. Once for each turn of the event loop, since a caret moves with its
    /// window as well.
    pub(crate) fn place_method_popups(&mut self) {
        if self.protocols.methods.0.is_empty() {
            return;
        }
        let caret = self.caret_for_methods();
        let place = |state: &Self, caret: Rect, root: &WlSurface| {
            let output = state.output_at(Point::new(caret.x, caret.y))?;
            let rect = beside(caret, surface_size(root)?, state.outputs.rect(output)?);
            let caret = Rect { x: caret.x - rect.x, y: caret.y - rect.y, ..caret };
            Some((output, rect, caret))
        };
        let mut all = std::mem::take(&mut self.protocols.methods.0);
        for one in &mut all {
            let root = one.popup.wl_surface().clone();
            let caret = caret.filter(|_| one.wanted && one.popup.alive());
            let Some((output, rect, caret)) = caret.and_then(|caret| place(self, caret, &root)) else {
                self.take_off_method_popup(&root, one.shown.take());
                continue;
            };
            let before = one.shown.take().filter(|shown| self.scene.node(shown.node).is_some());
            let same = before.as_ref().is_some_and(|shown| (shown.output, shown.rect) == (output, rect));
            if before.as_ref().is_none_or(|shown| !same || shown.caret != Some(caret)) {
                let [x, y, width, height] =
                    [caret.x, caret.y, caret.width, caret.height].map(|side| side.round() as i32);
                one.popup.surface_role.text_input_rectangle(x, y, width, height);
            }
            if same {
                one.shown = before.map(|shown| Shown { caret: Some(caret), ..shown });
                continue;
            }
            let Some(origin) = self.outputs.rect(output) else { continue };
            let own = Rect { x: rect.x - origin.x, y: rect.y - origin.y, ..rect };
            let node = match before {
                Some(shown) if shown.output == output => {
                    if let Some(node) = self.scene.node_mut(shown.node) {
                        node.rect = own.into();
                    }
                    Some(shown.node)
                }
                before => {
                    self.take_off_method_popup(&root, before);
                    let layer = self.desktop.layer(output, Layer::Dialog);
                    let node = layer.and_then(|layer| self.scene.insert(layer, Node::new(own, Content::None)));
                    if let Some(node) = node {
                        self.show_tree(&root, node);
                    }
                    node
                }
            };
            one.shown = node.map(|node| Shown { output, node, rect, caret: Some(caret) });
            self.forget_below_pointer();
            self.redraw(output);
        }
        self.protocols.methods.0 = all;
        // Which output each is on is known only now.
        let shown = self.protocols.methods.0.iter().filter(|one| one.shown.is_some());
        let roots: Vec<_> = shown.map(|one| one.popup.wl_surface().clone()).collect();
        for root in roots.into_iter().filter(|root| self.is_tree_elsewhere(root)).collect::<Vec<_>>() {
            self.tree_on_output(&root);
        }
    }

    fn take_off_method_popup(&mut self, root: &WlSurface, shown: Option<Shown>) {
        if let Some(shown) = shown {
            self.drop_tree(root);
            self.scene.remove(shown.node);
            self.forget_below_pointer();
            self.redraw_all();
        }
    }

    fn method_popup_is_wanted(&mut self, popup: PopupSurface, wanted: bool) {
        let all = &mut self.protocols.methods.0;
        match all.iter_mut().find(|one| one.popup == popup) {
            Some(one) => (one.popup, one.wanted) = (popup, wanted),
            None => all.push(Candidates { popup, wanted, shown: None }),
        }
    }
}

/// Smithay calls these while it holds what it knows of the input method, so nothing here may ask for that.
impl InputMethodHandler for State {
    fn keyboard_is_private(&self) -> bool {
        self.is_private()
    }

    fn new_popup(&mut self, popup: PopupSurface) {
        self.method_popup_is_wanted(popup, true);
    }

    fn dismiss_popup(&mut self, popup: PopupSurface) {
        self.method_popup_is_wanted(popup, false);
    }

    /// Smithay has told it the caret from the corner of the app's surface. The end of the turn puts it where the caret is
    /// now, and tells it that from its own corner.
    fn popup_repositioned(&mut self, popup: PopupSurface) {
        let all = self.protocols.methods.0.iter_mut().filter(|one| one.popup == popup);
        all.filter_map(|one| one.shown.as_mut()).for_each(|shown| shown.caret = None);
    }

    fn parent_geometry(&self, parent: &WlSurface) -> Rectangle<i32, Logical> {
        let Some((corner, size)) = self.surface_corner(parent).zip(surface_size(&root_of(parent))) else {
            return Rectangle::default();
        };
        let [x, y, width, height] = [corner.x, corner.y, size.width, size.height].map(|side| side.round() as i32);
        Rectangle::new((x, y).into(), (width, height).into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_under_the_caret_or_over_it_and_never_past_the_output() {
        let output = Rect::new(100., 0., 640., 480.);
        let size = Size::new(200., 100.);
        let at = |x, y| beside(Rect::new(x, y, 1., 20.), size, output);
        assert_eq!(at(150., 50.), Rect::new(150., 74., 200., 100.));
        assert_eq!(at(150., 440.), Rect::new(150., 336., 200., 100.));
        assert_eq!(at(700., 50.).x, 540.);
        assert_eq!(
            beside(Rect::new(110., 50., 1., 20.), Size::new(900., 700.), output),
            Rect::new(100., 0., 900., 700.)
        );
    }
}
