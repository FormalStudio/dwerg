//! Every window is a rounded shape with a shadow and a hairline, whoever drew it (`docs/ARCHITECTURE.md`, "Window frames").
//! What an app has drawn itself is left as it is, which [`read`] finds out. The app never notices.

mod bar;
mod border;
mod pieces;
mod read;

use std::{collections::BTreeMap, time::Duration};

use dwerg_anim::Time;
use dwerg_layout::{Edges, Rect, WindowId};
use dwerg_scene::{Color, Content, Corners, Node, NodeId, Shadow, Value};
use dwerg_settings::Scheme;
use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel;

use self::{
    bar::{Bar, Hands},
    border::REACH,
    read::{Corner, Drawn, Key, Seen, covered, is_left_out},
};
use crate::{State, TimerId, surface::geometry};

/// A window with a side under this has no frame.
const LEAST: f64 = 100.;

/// How long a window can wait to be seen until it is known what its app drew.
const PATIENCE: Duration = Duration::from_millis(50);

/// How often a window without anything to see in it is looked at again.
const TRIES: u8 = 30;

/// The frames of all windows.
#[derive(Default)]
pub(crate) struct Framing {
    windows: BTreeMap<WindowId, Framed>,
    hands: Hands,
    tint_serial: u64,
    /// How often the corners of a window were read, which is the number of the last time as well.
    pub reads: u64,
    /// The GPU has to read them all, and whether it answers.
    #[cfg(feature = "test-control")]
    pub by_gpu: Option<bool>,
}

/// What is around a window. Its nodes go with the window's.
struct Framed {
    /// At the window's place and of its size, with the other two in it.
    node: NodeId,
    shadow: NodeId,
    seams: [Option<NodeId>; 4],
    /// What clips the window's surfaces, which are in it.
    content: NodeId,
    drawn: Option<Drawn>,
    /// The corners of the picture that are cut off now.
    cut: Cut,
    bar: Option<Bar>,
    tint: Option<read::Tint>,
    /// What `drawn` is of, or what is being read.
    key: Option<Key>,
    /// The number of the reading that is under way.
    reading: Option<u64>,
    /// When it is seen without an answer.
    waits: Option<TimerId>,
    /// It was made larger or smaller by hand since.
    stale: bool,
    /// `drawn` is of the size and the scale it has now, and not of those before.
    current: bool,
    seen: Seen,
    /// Its app has drawn over what was read since the last reading, which began at `read_at`.
    over: bool,
    read_at: Time,
    /// When its app last drew at each edge that lies between two pixels, from the left one, clockwise.
    touched: [Option<Time>; 4],
    /// The reading that is under way, or the last one, does not tell that such an edge is still filled.
    unsure: [bool; 4],
    /// When it is read again because of that.
    again: Option<TimerId>,
    tries: u8,
}

/// What an app was told of its window when it drew what is seen of it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Told {
    /// It is maximised or fullscreen.
    covers: bool,
    /// Some side of it touches an edge or a neighbour.
    tiled: bool,
    /// It is under a title bar.
    barred: bool,
}

/// What of a window's picture is not shown.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Cut {
    /// The radius of each corner that is cut off, or 0. From the upper left one, clockwise.
    pub corners: [f64; 4],
    /// How far what is shown goes beyond each edge, in points. Less than 0 where the outermost pixels are left out. From the
    /// left one, clockwise.
    pub beyond: [f64; 4],
}

/// The frame of a window.
#[derive(Debug, Default, PartialEq)]
struct Look {
    cut: Cut,
    /// The shape that casts the shadow.
    around: [f64; 4],
    shadows: Vec<Shadow>,
    hairline: Option<Color>,
}

/// By GNOME's measures: `window-frame-*` in `docs/research/gnome/geometry.json`. The one in front first.
fn shadows(focused: bool) -> Vec<Shadow> {
    let black = |blur, spread, a| Shadow { offset: 0., blur, spread, color: Color { a, ..Color::default() } };
    let line = black(0., 1., 0.05);
    if focused { vec![line, black(5., 2., 0.1), black(14., 5., 0.15)] } else { vec![line, black(10., 5., 0.08)] }
}

/// Around a window that is tiled.
fn edge(dark: bool) -> Shadow {
    let color = Color::from_argb(if dark { 0x26ff_ffff } else { 0x1f00_0006 });
    Shadow { offset: 0., blur: 0., spread: 1., color }
}

fn rounded(radius: [f64; 4]) -> Corners<Value> {
    let [top_left, top_right, bottom_right, bottom_left] = radius.map(Value::from);
    Corners { top_left, top_right, bottom_right, bottom_left }
}

impl Look {
    fn new(drawn: &Drawn, told: Told, radius: f64, focused: bool, dark: bool) -> Self {
        let Drawn { mut corners, mut edges, whole, .. } = *drawn;
        if told.barred {
            // The two at the top are the bar's. An app that asked for it leaves the shadow to it as well.
            edges = true;
            (corners[0], corners[1]) = (Corner::Square, Corner::Square);
            corners[2..].iter_mut().filter(|corner| **corner == Corner::Empty).for_each(|c| *c = Corner::Rounded);
        }
        let cut = corners.map(|corner| if corner == Corner::Square { radius } else { 0. });
        if !whole {
            // The app's shadow is that of the window it drew, so it goes with the first corner that is cut. In the notch of one
            // that the app rounded is a piece of it too, so that one is cut as well, and further in if its arc is wider.
            if told.tiled || cut == [0.; 4] || corners.contains(&Corner::Empty) {
                return Self::default();
            }
            let cut = Cut { corners: drawn.round.map(|own| own.max(radius)), ..Cut::default() };
            return Self { cut, around: cut.corners, shadows: shadows(focused), hairline: None };
        }
        if !edges || corners.contains(&Corner::Empty) {
            return Self::default();
        }
        if told.tiled {
            return Self { shadows: vec![edge(dark)], ..Self::default() };
        }
        let hairline = (corners == [Corner::Square; 4]).then(|| Color::from_argb(0x12ff_ffff));
        let cut = Cut { corners: cut, ..Cut::default() };
        Self { cut, around: [radius; 4], shadows: shadows(focused), hairline }
    }
}

impl State {
    /// The node that a window's surfaces are laid into, in a new frame when the window's node is a new one.
    pub(crate) fn frame_of(&mut self, id: WindowId, inside: NodeId) -> Option<NodeId> {
        let bare = || Node::new(Rect::default(), Content::None);
        let node = self.scene.insert(inside, bare())?;
        let (shadow, content) = (self.scene.insert(node, bare())?, self.scene.insert(node, bare())?);
        // The nodes of its bar went with the ones before.
        let pictures = self.leave_bar(id);
        pictures.into_iter().for_each(|picture| self.remove_picture(picture));
        let nodes = |framed: &mut Framed| {
            framed.seams = [None; 4];
            (framed.node, framed.shadow, framed.content, framed.bar) = (node, shadow, content, None);
        };
        self.framing.windows.entry(id).and_modify(nodes).or_insert(Framed {
            node,
            shadow,
            seams: [None; 4],
            content,
            drawn: None,
            cut: Cut::default(),
            bar: None,
            tint: None,
            key: None,
            reading: None,
            waits: None,
            stale: false,
            current: false,
            seen: Seen::new(),
            over: false,
            read_at: Time::default(),
            touched: [None; 4],
            unsure: [false; 4],
            again: None,
            tries: 0,
        });
        Some(content)
    }

    pub(crate) fn forget_frame(&mut self, id: WindowId) {
        let pictures = self.leave_bar(id);
        pictures.into_iter().for_each(|picture| self.remove_picture(picture));
        let timers = self.framing.windows.remove(&id).map(|framed| [framed.waits, framed.again]);
        timers.into_iter().flatten().flatten().for_each(|timer| self.cancel(timer));
    }

    /// The settings are different.
    pub(crate) fn frames_changed(&mut self) {
        let windows: Vec<_> = self.framing.windows.keys().copied().collect();
        windows.into_iter().for_each(|id| self.frame_window(id));
    }

    /// Whether a window gets anything around it that its app did not draw.
    fn takes_frame(&self, id: WindowId, told: Told, size: Rect) -> bool {
        let game = || self.xdg.surface(id).is_some_and(|root| self.is_game(root));
        !told.covers && !self.xdg.is_bare(id) && size.width >= LEAST && size.height >= LEAST && !game()
    }

    /// Brings the frame of a window up to its last commit and to what the layout and the settings say of it.
    pub(crate) fn frame_window(&mut self, id: WindowId) {
        let Some(root) = self.xdg.surface(id).filter(|_| self.framing.windows.contains_key(&id)).cloned() else {
            return;
        };
        let Some((own, size)) = geometry(&root).zip(self.window_geometry(id)) else { return };
        let told = self.told_when_drawn(id);
        let scale = self.window_output(id).and_then(|output| self.outputs.info(output)).map_or(1., |info| info.scale);
        let app = self.xdg.info(id).app_id;
        let radius = self.settings.corner_radius(&app);
        let matching = told.barred && self.settings.apps.get(&app).and_then(|app| app.match_title_bar) == Some(true);
        self.match_bar(id, matching);
        let radius = radius.filter(|_| told.barred || self.takes_frame(id, told, size));
        // One with a bar has a frame in any case.
        let radius = radius.or(told.barred.then_some(0.)).filter(|_| !told.covers);
        if radius.is_some() {
            self.look_at_corners(id, &root, own, told, scale);
        }
        let focused = self.desktop.layout().focus() == Some(id);
        let dark = self.settings.appearance.style == Scheme::Dark;
        let Some(framed) = self.framing.windows.get(&id) else { return };
        let is_current = framed.current && !framed.stale;
        let drawn = framed.drawn.clone().map(|drawn| if is_current { drawn } else { drawn.at_another_size(scale) });
        let look = drawn.as_ref().zip(radius);
        let look = look.map(|(drawn, radius)| Look::new(drawn, told, radius, focused, dark)).unwrap_or_default();
        let cut = look.cut;
        // An app can leave any of the outermost pixels of an edge to its shadow when its window covers only a part of them.
        let covered = covered(self.with_bar(id, own), scale);
        let own_shadow = drawn.as_ref().filter(|drawn| !drawn.whole && cut != Cut::default());
        let is_shadow = |side: usize| {
            // The top is the bar's.
            !(told.barred && side == 1)
                && own_shadow.is_some_and(|drawn| is_left_out(covered[side], drawn.filled[side]))
        };
        let beyond: [f64; 4] = std::array::from_fn(|side| if is_shadow(side) { -1. / scale } else { 0. });
        let cut = Cut { beyond, ..cut };
        let visible = radius.is_none() || framed.drawn.is_some();
        let all = Rect::new(0., 0., size.width, size.height);
        if let Some(node) = self.scene.node_mut(framed.node) {
            (node.rect, node.visible, node.beyond) = (all.into(), visible, beyond);
        }
        if let Some(node) = self.scene.node_mut(framed.shadow) {
            let [left, top, right, bottom] = beyond;
            let around = Rect::new(-left, -top, size.width + left + right, size.height + top + bottom);
            node.rect = around.into();
            node.radius = rounded(look.around);
            node.reach = if look.shadows.is_empty() { 0. } else { REACH };
            node.shadows = look.shadows.into_iter().map(Into::into).collect();
        }
        if let Some(node) = self.scene.node_mut(framed.content) {
            node.rect = all.into();
            (node.clip, node.beyond) = (cut.corners != [0.; 4], beyond);
            node.radius = rounded(cut.corners);
            node.hairline = look.hairline.map(|color| (color, 1.));
        }
        let seams = framed
            .drawn
            .as_ref()
            .filter(|drawn| {
                told.tiled
                    && !told.barred
                    && radius.is_some()
                    && drawn.whole
                    && drawn.edges
                    && drawn.corners.contains(&Corner::Rounded)
            })
            .and_then(|drawn| self.seams(id, drawn, own, size))
            .unwrap_or_default();
        if let Some(framed) = self.framing.windows.get_mut(&id) {
            framed.cut = cut;
            for (slot, backing) in framed.seams.iter_mut().zip(seams) {
                if let Some(backing) = backing {
                    if let Some(node) = slot.and_then(|key| self.scene.node_mut(key)) {
                        *node = backing;
                    } else {
                        // Keep sampled pixels inside the same privacy cover as the original surface.
                        let first = self.scene.children(framed.content).first().copied();
                        *slot = self.scene.insert(framed.content, backing);
                        if let Some(key) = *slot {
                            self.scene.restack(key, first);
                        }
                    }
                } else if let Some(key) = slot.take() {
                    self.scene.remove(key);
                }
            }
        }
        self.lay_title_bar(id, told.barred.then_some(size.width), focused);
        self.lay_previews(&root);
    }

    /// Refresh only rounded tiled clients that did not already receive a placement.
    pub(crate) fn refresh_tile_corners(&mut self, changes: &[dwerg_layout::Change]) {
        use dwerg_layout::Change;
        let ids = self
            .framing
            .windows
            .iter()
            .filter_map(|(&id, frame)| {
                let drawn = frame.drawn.as_ref()?;
                (drawn.corners.contains(&Corner::Rounded)
                    && self.desktop.layout().window(id).is_some()
                    && self.desktop.layout().tiled(id) != Edges::default()
                    && !changes.iter().any(|change| matches!(change, Change::Window(w) | Change::Place(w) if *w == id)))
                .then_some(id)
            })
            .collect::<Vec<_>>();
        for id in ids {
            self.frame_window(id);
        }
    }

    /// Some clients keep transparent corners despite the tiled configure. Extend a small piece of
    /// the live picture behind each notch on an interior edge. A gap or a vacant tile has no such edge.
    fn seams(&self, id: WindowId, drawn: &Drawn, own: Rect, size: Rect) -> Option<[Option<Node>; 4]> {
        let layout = self.desktop.layout();
        let area = layout.work_area(self.window_output(id)?)?;
        let window = layout.window(id)?;
        let rect = window.rect;
        let edges = layout.tiled(id);
        let left = edges.left && rect.x > area.x;
        let top = edges.top && rect.y > area.y;
        let right = edges.right && rect.x + rect.width < area.x + area.width;
        let bottom = edges.bottom && rect.y + rect.height < area.y + area.height;
        if !(left || top || right || bottom) {
            return None;
        }
        // A split on the other side can leave half an edge vacant. Count the end of the edge
        // only if the neighbouring tile reaches it, excluding a tile that merely meets it diagonally.
        let (x, y) = (rect.x + rect.width, rect.y + rect.height);
        let mut joins = [false; 4];
        for other in layout.all_windows() {
            if other.workspace != window.workspace || other.id == id || other.state.minimized {
                continue;
            }
            let beside = other.rect;
            let (end, foot) = (beside.x + beside.width, beside.y + beside.height);
            let west = left && end == rect.x;
            let east = right && beside.x == x;
            let north = top && foot == rect.y;
            let south = bottom && beside.y == y;
            if !(west || east || north || south) || layout.tiled(other.id) == Edges::default() {
                continue;
            }
            let at_top = beside.y <= rect.y && rect.y < foot;
            let at_bottom = beside.y < y && y <= foot;
            let at_left = beside.x <= rect.x && rect.x < end;
            let at_right = beside.x < x && x <= end;
            joins[0] |= west && at_top || north && at_left;
            joins[1] |= east && at_top || north && at_right;
            joins[2] |= east && at_bottom || south && at_right;
            joins[3] |= west && at_bottom || south && at_left;
        }
        let (pictures, root) = self.surfaces.laid(self.xdg.surface(id)?);
        let picture = pictures.get(root?)?;
        if picture.rect != own {
            return None;
        }
        Some(std::array::from_fn(|i| {
            if !joins[i] || drawn.corners[i] != Corner::Rounded || !drawn.solid[i] {
                return None;
            }
            let (east, south) = (i == 1 || i == 2, i >= 2);
            let across = |end: bool, length: f64| if end { length - read::INNER - 1. } else { read::INNER };
            let x = own.x + across(east, own.width);
            let y = own.y + across(south, own.height);
            let source = Rect::new(x, y, 1., 1.).mapped(own, picture.source);
            let side = 2. * read::INNER;
            let at = |end: bool, length: f64| if end { length - side } else { 0. };
            let rect = Rect::new(at(east, size.width), at(south, size.height), side, side);
            Some(Node::new(rect, Content::Picture { id: picture.content, source: source.into() }))
        }))
    }

    /// A window as it is framed, in the coordinates of its root: the title bar that Dwerg draws is above what the app says.
    fn with_bar(&self, id: WindowId, own: Rect) -> Rect {
        let bar = self.bar_height(id);
        Rect { y: own.y - bar, height: own.height + bar, ..own }
    }

    /// The corners that are cut off a window, for what shows its picture elsewhere.
    pub(crate) fn cut_of(&self, id: WindowId) -> Cut {
        self.framing.windows.get(&id).map(|framed| framed.cut).unwrap_or_default()
    }

    /// The node that a window's surfaces are in, for what is drawn in their place.
    pub(crate) fn window_content(&self, id: WindowId) -> Option<NodeId> {
        self.framing.windows.get(&id).map(|framed| framed.content)
    }

    fn told_when_drawn(&self, id: WindowId) -> Told {
        let barred = self.bar_height(id) > 0.;
        if self.xdg.x11_window(id).is_some() {
            // Its app is told of a size, and never says which state it has drawn.
            let layout = self.desktop.layout();
            let state = layout.window(id).map(|window| window.state).unwrap_or_default();
            let tiled = layout.tiled(id) != Edges::default();
            return Told { covers: state.maximized || state.fullscreen, tiled, barred };
        }
        use xdg_toplevel::State::{Fullscreen, Maximized, TiledBottom, TiledLeft, TiledRight, TiledTop};
        self.xdg.drawn_as(id, |states| {
            let has = |all: &[xdg_toplevel::State]| all.iter().any(|state| states.contains(*state));
            let tiled = has(&[TiledLeft, TiledRight, TiledTop, TiledBottom]);
            Told { covers: has(&[Maximized, Fullscreen]), tiled, barred }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SQUARE: Drawn = Drawn {
        corners: [Corner::Square; 4],
        solid: [true; 4],
        edges: true,
        whole: true,
        filled: [false; 4],
        round: [0.; 4],
    };

    #[test]
    fn a_window_gets_what_its_app_did_not_draw() {
        use Corner::{Empty, Rounded, Square};
        let look = |drawn: &Drawn, tiled| Look::new(drawn, Told { tiled, ..Told::default() }, 15., true, true);
        let square = look(&SQUARE, false);
        assert_eq!((square.cut.corners, square.shadows.len()), ([15.; 4], 3));
        assert!(square.hairline.is_some());

        let own = look(&Drawn { corners: [Rounded; 4], ..SQUARE }, false);
        assert_eq!((own.cut.corners, own.around, own.shadows.len(), own.hairline), ([0.; 4], [15.; 4], 3, None));

        let gtk3 = look(&Drawn { corners: [Rounded, Rounded, Square, Square], whole: false, ..SQUARE }, false);
        assert_eq!((gtk3.cut.corners, gtk3.around), ([15.; 4], [15.; 4]));
        assert_eq!((gtk3.shadows, gtk3.hairline), (shadows(true), None));
        let round = [27., 9., 0., 0.];
        let wide = look(&Drawn { corners: [Rounded, Rounded, Square, Square], whole: false, round, ..SQUARE }, false);
        assert_eq!((wide.cut.corners, wide.around), ([27., 15., 15., 15.], [27., 15., 15., 15.]));
        for corners in [[Rounded; 4], [Empty, Square, Square, Square]] {
            assert_eq!(look(&Drawn { corners, whole: false, ..SQUARE }, false), Look::default(), "{corners:?}");
        }

        assert_eq!(look(&Drawn { edges: false, ..SQUARE }, false), Look::default(), "it has a shadow of its own");
        assert_eq!(look(&Drawn { corners: [Empty, Square, Square, Square], ..SQUARE }, false), Look::default());
        let tiled = look(&SQUARE, true);
        assert_eq!((tiled.cut.corners, tiled.shadows, tiled.hairline), ([0.; 4], vec![edge(true)], None));
    }
}
