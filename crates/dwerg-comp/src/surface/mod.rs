//! `wl_surface` trees as pictures and scene nodes. Windows, shell surfaces and the cursor all come through here.

pub(crate) mod across;
mod gpus;
pub(crate) mod mapped;
mod of_x11;
pub(crate) mod upload;
mod vulkan;
mod ways;

use std::{
    collections::HashMap,
    ffi::CString,
    sync::{Arc, PoisonError},
    time::Duration,
};

use dwerg_layout::{OutputId, Point, Rect, Size, WindowId};
use dwerg_render::{DeviceId, Picture};
use dwerg_scene::{Content, ContentId, Node, NodeId, RectValue};
use smithay::{
    backend::renderer::{
        ContextId, Renderer as _,
        gles::{GlesTexture, ffi},
        utils::{
            CommitCounter, RendererSurfaceState, import_surface, on_commit_buffer_handler, with_renderer_surface_state,
        },
    },
    desktop::utils::bbox_from_surface_tree,
    output::Output,
    reexports::wayland_server::{
        Client, DisplayHandle, Resource,
        protocol::{
            wl_buffer::WlBuffer,
            wl_shm::Format,
            wl_subcompositor::{self, WlSubcompositor},
            wl_surface::{self, WlSurface},
        },
    },
    utils::{IsAlive, Logical, Transform},
    wayland::{
        buffer::BufferHandler,
        compositor::{
            BufferAssignment, CompositorClientState, CompositorHandler, CompositorState, SurfaceAttributes,
            SurfaceData, TraversalAction, get_children, get_parent, is_sync_subsurface, send_surface_state,
            with_states, with_surface_tree_upward,
        },
        dmabuf::get_dmabuf,
        fractional_scale::{FractionalScaleHandler, FractionalScaleManagerState, with_fractional_scale},
        presentation::PresentationState,
        shell::xdg::SurfaceCachedState,
        shm::{ShmHandler, ShmState, with_buffer_contents},
        viewporter::ViewporterState,
    },
    xwayland::XWaylandClientData,
};

pub(crate) use self::of_x11::{OfX11, limits_of, of_x11, points, set_of_x11, size_in_x11};
pub use self::ways::{Buffers, ByVulkan, Found, Took, Tried, Way};
use self::{
    upload::{Piece, few},
    ways::Faults,
};
use crate::{State, desktop::Pixels, fifo::has_turn, state::ClientState};

struct Tree {
    root: WlSurface,
    /// What the surfaces are laid into, with its corner at the root's.
    node: NodeId,
    /// The output the surfaces have entered.
    on: Option<Output>,
    /// The others they have entered beside it.
    beyond: Vec<Output>,
    /// The ones that have a picture, the root among them, the lowest first.
    surfaces: Vec<Shown>,
    /// It has to be laid again.
    committed: bool,
    /// Nodes that show pieces of the root's picture in place of the whole.
    pieces: Option<Vec<NodeId>>,
    /// Nodes that show the root's picture a second time, and take no input.
    previews: Vec<NodeId>,
}

impl Tree {
    fn each_alive(&self, tell: impl Fn(&WlSurface)) {
        self.surfaces.iter().map(|shown| &shown.surface).filter(|surface| surface.is_alive()).for_each(tell);
    }
}

/// A surface of a tree that has a picture.
pub(crate) struct Shown {
    pub surface: WlSurface,
    node: NodeId,
    content: ContentId,
    /// Which of its commits that is, when every device has it.
    commit: Option<CommitCounter>,
    /// The piece of the picture that is the whole surface, and the surface's size.
    source: Rect,
    /// From the corner of the root.
    rect: Rect,
    /// Points of the surface for each of the desktop's.
    points: f64,
}

impl Shown {
    /// A point of the picture as a point of the surface.
    pub fn at(&self, point: Point) -> Point {
        let Self { source, rect, points, .. } = self;
        let x = (point.x - source.x) * rect.width * points / source.width;
        let y = (point.y - source.y) * rect.height * points / source.height;
        Point::new(x, y)
    }

    /// Its corner, from that of the root.
    pub fn corner(&self) -> Point {
        Point::new(self.rect.x, self.rect.y)
    }
}

impl Tree {
    fn own(&self) -> Option<&Shown> {
        self.surfaces.iter().find(|shown| shown.surface == self.root)
    }

    /// The nodes that show a picture of the tree.
    fn nodes(&self) -> Vec<NodeId> {
        let pieces = self.pieces.iter().flatten();
        self.surfaces.iter().map(|shown| &shown.node).chain(pieces).chain(&self.previews).copied().collect()
    }
}

/// One picture of a tree, to lay it into other nodes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Laid {
    /// The node of the tree itself, which moves with the surface.
    pub node: NodeId,
    pub content: ContentId,
    /// The piece of the picture that the surface shows.
    pub source: Rect,
    /// From the corner of the root.
    pub rect: Rect,
}

/// Pictures that a tree has left behind.
pub(crate) struct Parted {
    /// The node of the tree, which has nothing in it now.
    pub tree: NodeId,
    /// What they are in.
    pub left: NodeId,
    pub pictures: Vec<ContentId>,
}

/// How many surfaces can hang from one another, popups and subsurfaces alike. Every walk over a tree recurses, and the
/// stack is everybody's, so a client that goes deeper is ended.
pub(crate) const DEEPEST: usize = 64;

/// How many surfaces a tree can have. Every commit in it goes through all of them, and the time is everybody's.
const MOST: usize = 2000;

/// Every surface tree that is in the scene.
pub struct Surfaces {
    compositor: CompositorState,
    shm: ShmState,
    trees: Vec<Tree>,
    last_content: u64,
    /// The longest side a picture can have on every GPU in use.
    largest: i32,
    pub(crate) uploads: upload::Uploads,
    guests: gpus::Guests,
    /// The pixels of small pictures of the compositor's own, for each GPU that is to show them.
    pub(crate) kept: HashMap<ContentId, Arc<Pixels>>,
    /// What a test has the GPUs do wrong.
    pub(crate) faults: Faults,
    _viewporter: ViewporterState,
    _fractional_scale: FractionalScaleManagerState,
    _presentation: PresentationState,
}

impl Surfaces {
    pub(crate) fn new(display: &DisplayHandle) -> Self {
        Self {
            compositor: CompositorState::new_v6::<State>(display),
            shm: ShmState::new::<State>(display, []),
            trees: Vec::new(),
            last_content: 0,
            largest: i32::MAX,
            uploads: upload::Uploads::default(),
            guests: gpus::Guests::default(),
            kept: HashMap::new(),
            faults: Faults::default(),
            _viewporter: ViewporterState::new::<State>(display),
            _fractional_scale: FractionalScaleManagerState::new::<State>(display),
            _presentation: PresentationState::new::<State>(display, rustix::time::ClockId::Monotonic as u32),
        }
    }

    /// A number for a picture of the compositor's own.
    pub(crate) fn new_content(&mut self) -> ContentId {
        self.last_content += 1;
        ContentId(self.last_content)
    }

    /// The root of every tree in the scene, with the nodes that show its pictures.
    pub(crate) fn trees(&self) -> impl Iterator<Item = (&WlSurface, Vec<NodeId>)> {
        self.trees.iter().map(|tree| (&tree.root, tree.nodes()))
    }

    /// The pictures of a tree, the lowest first, and which one is the root's.
    pub(crate) fn laid(&self, root: &WlSurface) -> (Vec<Laid>, Option<usize>) {
        let Some(tree) = self.trees.iter().find(|tree| tree.root == *root) else { return Default::default() };
        let laid =
            |shown: &Shown| Laid { node: shown.node, content: shown.content, source: shown.source, rect: shown.rect };
        let own = tree.surfaces.iter().position(|shown| shown.surface == tree.root);
        (tree.surfaces.iter().map(laid).collect(), own)
    }

    /// The surfaces of a tree that have a picture, the lowest first, with their nodes and where they are.
    pub(crate) fn seen_in(&self, root: &WlSurface) -> impl Iterator<Item = (&WlSurface, NodeId, Rect)> {
        let tree = self.trees.iter().find(|tree| tree.root == *root);
        tree.into_iter().flat_map(|tree| &tree.surfaces).map(|shown| (&shown.surface, shown.node, shown.rect))
    }

    /// The node that holds the pictures of a tree, with its corner at the root's.
    pub(crate) fn tree_node(&self, root: &WlSurface) -> Option<NodeId> {
        self.trees.iter().find(|tree| tree.root == *root).map(|tree| tree.node)
    }

    /// Says which nodes show the root's picture a second time.
    pub(crate) fn set_previews(&mut self, root: &WlSurface, nodes: Vec<NodeId>) {
        if let Some(tree) = self.tree(root) {
            tree.previews = nodes;
        }
    }

    /// The surface with this picture, after the root of its tree.
    fn of_content(&self, content: ContentId) -> Option<(WlSurface, WlSurface)> {
        self.trees.iter().find_map(|tree| {
            let shown = tree.surfaces.iter().find(|shown| shown.content == content)?;
            Some((tree.root.clone(), shown.surface.clone()))
        })
    }

    /// The picture of a surface.
    fn content_of(&self, surface: &WlSurface) -> Option<ContentId> {
        let mut all = self.trees.iter().flat_map(|tree| &tree.surfaces);
        all.find(|shown| shown.surface == *surface).map(|shown| shown.content)
    }

    /// The pictures of a tree.
    fn contents(&self, root: &WlSurface) -> Vec<ContentId> {
        let tree = self.trees.iter().find(|tree| tree.root == *root);
        tree.into_iter().flat_map(|tree| &tree.surfaces).map(|shown| shown.content).collect()
    }

    /// Has a tree laid again at the end of the turn.
    fn note_commit(&mut self, root: &WlSurface) {
        if let Some(tree) = self.tree(root) {
            tree.committed = true;
        }
    }

    /// Whether a surface is the root of a tree in the scene.
    pub(crate) fn has_tree(&self, root: &WlSurface) -> bool {
        self.trees.iter().any(|tree| tree.root == *root)
    }

    /// Whether the surfaces of a tree are in the scene with the places and sizes they have now.
    fn is_laid(&self, root: &WlSurface) -> bool {
        let Some(tree) = self.trees.iter().find(|tree| tree.root == *root) else { return false };
        let now = corners(root);
        now.len() == tree.surfaces.len()
            && now.iter().zip(&tree.surfaces).all(|((surface, at), shown)| {
                let size = with_renderer_surface_state(surface, |state| state.view()).flatten();
                let size = size.map(|view| size_of(surface, view.dst));
                let rect = size.map(|size| Rect::new(f64::from(at.x), f64::from(at.y), size.width, size.height));
                *surface == shown.surface && rect == Some(shown.rect)
            })
    }

    fn tree(&mut self, root: &WlSurface) -> Option<&mut Tree> {
        self.trees.iter_mut().find(|tree| tree.root == *root)
    }

    /// What each node shows, with the root of its tree.
    pub(crate) fn by_node(&self) -> HashMap<NodeId, (&WlSurface, &Shown)> {
        let mut all = HashMap::new();
        for tree in &self.trees {
            all.extend(tree.surfaces.iter().map(|shown| (shown.node, (&tree.root, shown))));
            if let Some((pieces, own)) = tree.pieces.as_ref().zip(tree.own()) {
                all.extend(pieces.iter().map(|piece| (*piece, (&tree.root, own))));
            }
        }
        all
    }

    /// The root of the tree a surface is in, with a point of the surface as a point of the root.
    pub(crate) fn in_root(&self, surface: &WlSurface, point: Point) -> Option<(WlSurface, Point)> {
        self.trees.iter().find_map(|tree| {
            let Shown { rect, points, .. } = tree.surfaces.iter().find(|shown| shown.surface == *surface)?;
            Some((tree.root.clone(), Point::new(point.x / points + rect.x, point.y / points + rect.y)))
        })
    }
}

/// The surface that a surface belongs to: itself, or the one its subsurfaces hang from.
pub(crate) fn root_of(surface: &WlSurface) -> WlSurface {
    let mut root = surface.clone();
    while let Some(parent) = get_parent(&root) {
        root = parent;
    }
    root
}

/// Whether a point of a surface is in its input region.
pub(crate) fn takes_input(surface: &WlSurface, point: Point) -> bool {
    with_states(surface, |states| {
        let mut attributes = states.cached_state.get::<SurfaceAttributes>();
        let region = &attributes.current().input_region;
        region.as_ref().is_none_or(|region| region.contains((point.x.floor() as i32, point.y.floor() as i32)))
    })
}

/// All that a surface shows with its subsurfaces, from its corner.
pub(crate) fn tree_bounds(root: &WlSurface) -> Rect {
    let (all, points) = (bbox_from_surface_tree(root, (0, 0)), points(root));
    let [x, y, width, height] = [all.loc.x, all.loc.y, all.size.w, all.size.h].map(|side| f64::from(side) / points);
    Rect::new(x, y, width, height)
}

/// The size of that.
pub(crate) fn tree_size(root: &WlSurface) -> Size {
    tree_bounds(root).size()
}

/// The part of a window or popup that counts, in the coordinates of its root surface: without its shadow. None while it
/// has no picture.
pub(crate) fn geometry(root: &WlSurface) -> Option<Rect> {
    if let Some(of) = of_x11(root) {
        return of_x11::inner(root, of);
    }
    surface_size(root)?;
    let all = bbox_from_surface_tree(root, (0, 0));
    let set = with_states(root, |states| states.cached_state.get::<SurfaceCachedState>().current().geometry);
    let part = set.and_then(|set| set.intersection(all)).filter(|part| !part.is_empty()).unwrap_or(all);
    Some(Rect::new(part.loc.x.into(), part.loc.y.into(), part.size.w.into(), part.size.h.into()))
}

/// The height of the tree of subsurfaces under a surface, itself included.
fn height(surface: &WlSurface) -> usize {
    1 + get_children(surface).iter().filter(|child| *child != surface).map(height).max().unwrap_or(0)
}

/// How many surfaces a tree of subsurfaces has, the root included.
fn size(root: &WlSurface) -> usize {
    1 + get_children(root).iter().filter(|child| *child != root).map(size).sum::<usize>()
}

/// The pixels of a surface's picture, or nothing before it has one.
pub fn picture_size(surface: &WlSurface) -> Option<(u32, u32)> {
    with_renderer_surface_state(surface, |state| {
        let (size, scale) = (state.buffer_size()?, state.buffer_scale());
        Some(((size.w * scale) as u32, (size.h * scale) as u32))
    })
    .flatten()
}

/// Whether a buffer is one pixel that is transparent, as an overlay leaves it that hides itself.
fn is_blank(buffer: &WlBuffer) -> bool {
    let pixel = with_buffer_contents(buffer, |memory, length, data| {
        let one = (data.width, data.height, data.format) == (1, 1, Format::Argb8888);
        let from = usize::try_from(data.offset).ok().filter(|from| one && from + 4 <= length)?;
        // SAFETY: the four bytes are in the pool, whose length Smithay says, and are read one by one without a reference.
        Some([0, 1, 2, 3].map(|i| unsafe { memory.add(from + i).read_volatile() }))
    });
    pixel.is_ok_and(|pixel| pixel == Some([0; 4]))
}

/// The size of a surface's picture in the surface's points, or none while it has none.
fn pixels_wide(surface: &WlSurface) -> Option<(i32, i32)> {
    with_renderer_surface_state(surface, |state| state.surface_size()).flatten().map(Into::into)
}

/// The size of a surface's picture on the screen, or none while it has none.
pub fn surface_size(surface: &WlSurface) -> Option<Size> {
    let (width, height) = pixels_wide(surface)?;
    Some(of_x11::shrunk(Size::new(width.into(), height.into()), points(surface)))
}

/// Smithay skips unmapped surfaces when sending frames. Complete callbacks already committed by
/// the window and its children, or EGL can still be waiting for one when the app tries to reopen.
pub(crate) fn finish_frames(root: &WlSurface, time: Duration) {
    with_surface_tree_upward(
        root,
        (),
        |_, _, ()| TraversalAction::DoChildren(()),
        |_, states, ()| {
            for callback in states.cached_state.get::<SurfaceAttributes>().current().frame_callbacks.drain(..) {
                callback.done(time.as_millis() as u32);
            }
        },
        |_, _, ()| true,
    );
}

/// Whether a surface of the tree waits for a frame callback, or a commit for the one before to have been seen.
pub(crate) fn wants_frame(root: &WlSurface) -> bool {
    let mut wants = false;
    with_surface_tree_upward(
        root,
        (),
        |_, _, ()| TraversalAction::DoChildren(()),
        |_, states, ()| {
            wants |= !states.cached_state.get::<SurfaceAttributes>().current().frame_callbacks.is_empty();
            wants |= has_turn(states);
        },
        |_, _, ()| true,
    );
    wants
}

/// What a surface shows.
struct Imported {
    /// Its picture on each device that could read the buffer.
    pictures: Vec<(DeviceId, Picture)>,
    /// The commit it is of. None when a device could not read it, which has the one before then.
    commit: Option<CommitCounter>,
    /// Where it is different from the commit that was shown last, or none for everywhere.
    damage: Option<Vec<Piece>>,
    /// The piece of the picture to show.
    source: Rect,
    /// How large on the screen.
    size: Size,
}

impl State {
    /// Lays a tree of surfaces into a node, in front of what is there. The tree follows its surfaces from then on: every
    /// commit updates pictures and places.
    pub(crate) fn show_tree(&mut self, root: &WlSurface, parent: NodeId) {
        let Some(node) = self.scene.insert(parent, Node::new(Rect::default(), Content::None)) else { return };
        self.surfaces.trees.push(Tree {
            root: root.clone(),
            node,
            on: None,
            beyond: Vec::new(),
            surfaces: Vec::new(),
            committed: false,
            pieces: None,
            previews: Vec::new(),
        });
        self.update_tree(root);
    }

    /// Puts the corner of a tree's root somewhere else in the node that the tree was laid into.
    pub(crate) fn move_tree(&mut self, root: &WlSurface, to: Point) {
        let node = self.surfaces.tree(root).map(|tree| tree.node);
        if let Some(node) = node.and_then(|node| self.scene.node_mut(node)) {
            node.rect = Rect::new(to.x, to.y, 0., 0.).into();
        }
    }

    /// Forgets a tree and leaves its last pictures where they are. Whoever asks for that removes them later, with the
    /// node the tree was laid into.
    pub(crate) fn leave_tree(&mut self, root: &WlSurface) -> Vec<ContentId> {
        let Some(index) = self.surfaces.trees.iter().position(|tree| tree.root == *root) else { return Vec::new() };
        self.surfaces.trees.remove(index).surfaces.into_iter().map(|shown| shown.content).collect()
    }

    /// Moves the pictures that a tree in this node shows now into one of their own behind it. The tree gets new ones when it
    /// is laid the next time.
    pub(crate) fn part_from_pictures(&mut self, root: &WlSurface, parent: NodeId) -> Option<Parted> {
        let tree = self.surfaces.tree(root)?;
        let (node, shown) = (tree.node, std::mem::take(&mut tree.surfaces));
        let laid = Node::new(self.scene.node(node)?.rect.at_rest(), Content::None);
        let left = self.scene.insert(parent, laid)?;
        self.scene.restack(left, Some(node));
        for shown in &shown {
            self.scene.reparent(shown.node, left);
        }
        Some(Parted { tree: node, left, pictures: shown.into_iter().map(|shown| shown.content).collect() })
    }

    /// Takes a tree out of the scene.
    pub(crate) fn drop_tree(&mut self, root: &WlSurface) {
        let Some(index) = self.surfaces.trees.iter().position(|tree| tree.root == *root) else { return };
        let tree = self.surfaces.trees.remove(index);
        self.scene.remove(tree.node);
        tree.surfaces.into_iter().for_each(|shown| self.remove_picture(shown.content));
    }

    /// Has nodes show pieces of a root's picture in place of the whole, or the whole again.
    pub(crate) fn show_pieces(&mut self, root: &WlSurface, pieces: Option<Vec<NodeId>>) {
        let Some(tree) = self.surfaces.tree(root) else { return };
        tree.pieces = pieces;
        self.update_tree(root);
    }

    /// Has no GPU show anything of a tree before it is imported again.
    pub(crate) fn forget_pictures_of(&mut self, root: &WlSurface) {
        let Some(tree) = self.surfaces.tree(root) else { return };
        tree.surfaces.iter_mut().for_each(|shown| shown.commit = None);
        let contents: Vec<_> = tree.surfaces.iter().map(|shown| shown.content).collect();
        contents.into_iter().for_each(|content| self.remove_picture(content));
    }

    pub(crate) fn update_tree(&mut self, root: &WlSurface) {
        let Some(tree) = self.surfaces.tree(root) else { return };
        let whole = tree.pieces.is_none();
        let (parent, old) = (tree.node, std::mem::take(&mut tree.surfaces));
        let found = corners(root);
        #[allow(clippy::mutable_key_type, reason = "its hash is made of its number")]
        let mut old: HashMap<_, _> =
            old.into_iter().map(|shown| (shown.surface, (shown.node, shown.content, shown.commit))).collect();
        let mut surfaces = Vec::with_capacity(found.len());
        let mut grown = false;
        for (surface, at) in found {
            let known = old.get(&surface).copied();
            let content = known.map_or_else(|| self.surfaces.new_content(), |(_, content, _)| content);
            let before = known.and_then(|(.., commit)| commit);
            let gpus = self.gpus_for(root, content);
            let Some(Imported { pictures, commit, damage, source, size }) = self.import(&surface, before, &gpus) else {
                continue;
            };
            for (device, picture) in pictures {
                if let Some(renderer) = self.backend.renderer(device) {
                    match &damage {
                        Some(damage) => renderer.update_picture(content, picture, damage),
                        None => renderer.set_picture(content, picture),
                    }
                }
            }
            let rect = Rect::new(f64::from(at.x), f64::from(at.y), size.width, size.height);
            let content_of_node = Content::Picture { id: content, source: source.into() };
            let node = match known.and_then(|(node, ..)| Some((node, self.scene.node_mut(node)?))) {
                Some((id, node)) => {
                    node.rect = rect.into();
                    node.content = content_of_node;
                    Some(id)
                }
                None => self.scene.insert(parent, Node { input: true, ..Node::new(rect, content_of_node) }),
            };
            let Some(node) = node else { continue };
            if let Some(node) = self.scene.node_mut(node) {
                node.visible = whole || surface != *root;
            }
            grown |= old.remove(&surface).is_none();
            let points = points(&surface);
            surfaces.push(Shown { surface, node, content, commit, source, rect, points });
        }
        self.scene.remove_all(&old.values().map(|(node, ..)| *node).collect::<Vec<_>>());
        old.into_values().for_each(|(_, content, _)| self.remove_picture(content));
        self.scene.restack_all(parent, &surfaces.iter().map(|shown| shown.node).collect::<Vec<_>>());
        if let Some(tree) = self.surfaces.tree(root) {
            tree.surfaces = surfaces;
        }
        if grown {
            self.tree_on_output(root);
        }
        self.lay_blur_of(root);
        self.lay_children(root);
    }

    /// Lays the trees that something was committed in since the last time, or taken out of. Once for each turn of the
    /// event loop and before a frame, since a client can commit each of its surfaces in one turn.
    pub(crate) fn lay_committed(&mut self) {
        let trees = self.surfaces.trees.iter_mut();
        let committed = trees.filter_map(|tree| std::mem::take(&mut tree.committed).then(|| tree.root.clone()));
        for root in committed.collect::<Vec<_>>() {
            self.update_tree(&root);
            if let Some(id) = self.xdg.window(&root) {
                self.bar_committed(id);
                self.frame_window(id);
            }
            self.lay_previews(&root);
            if self.is_cursor(&root) {
                self.place_cursor();
            }
            self.frame_soon(&root);
        }
    }

    /// Tells the surfaces of a tree the output they are on and its scale, which is also what a root that has no picture
    /// yet should be drawn at.
    pub(crate) fn tree_on_output(&mut self, root: &WlSurface) {
        let before = self.tree_enters(root);
        self.tree_leaves(root, before.as_ref());
    }

    /// Whether the surfaces of a tree are still on another output than theirs is now.
    pub(crate) fn is_tree_elsewhere(&self, root: &WlSurface) -> bool {
        let on = self.output_of(root).and_then(|id| self.outputs.output(id));
        let tree = self.surfaces.trees.iter().find(|tree| tree.root == *root);
        on.zip(tree).is_some_and(|(on, tree)| tree.on.as_ref() != Some(on))
    }

    /// The first half of [`Self::tree_on_output`]. Gives the output the surfaces were on, which they leave once they were
    /// told their size on the new one: a surface that is on no output is drawn at scale 1 by some toolkits. With no output
    /// left they stay on the last.
    pub(crate) fn tree_enters(&mut self, root: &WlSurface) -> Option<Output> {
        let on = self.output_of(root).and_then(|id| self.outputs.output(id)).cloned();
        let tree = self.surfaces.trees.iter_mut().find(|tree| tree.root == *root);
        let before = on.zip(tree).and_then(|(on, tree)| {
            tree.each_alive(|surface| [&on].into_iter().chain(&tree.beyond).for_each(|on| on.enter(surface)));
            tree.on.replace(on.clone()).filter(|before| *before != on)
        });
        if before.is_some() {
            self.home_moves(root);
        }
        self.scale_for(root);
        self.tell_feedback(root);
        before
    }

    /// The second half.
    pub(crate) fn tree_leaves(&mut self, root: &WlSurface, output: Option<&Output>) {
        let output = output.filter(|output| !self.outputs.is_last(output));
        if let Some((output, tree)) = output.zip(self.surfaces.tree(root)) {
            tree.each_alive(|surface| output.leave(surface));
        }
    }

    /// Has the surfaces of a tree be on these outputs beside their own, and on no others.
    pub(crate) fn tree_spreads(&mut self, root: &WlSurface, beyond: Vec<OutputId>) {
        let beyond: Vec<_> = beyond.into_iter().filter_map(|id| self.outputs.output(id)).cloned().collect();
        let Some(tree) = self.surfaces.tree(root) else { return };
        let before = std::mem::replace(&mut tree.beyond, beyond);
        for on in tree.beyond.iter().filter(|on| !before.contains(on)) {
            tree.each_alive(|surface| on.enter(surface));
        }
        for left in before.iter().filter(|left| !tree.beyond.contains(left) && tree.on.as_ref() != Some(left)) {
            tree.each_alive(|surface| left.leave(surface));
        }
    }

    /// The outputs of those that still hold.
    pub(crate) fn tree_shrinks(&mut self, root: &WlSurface, beyond: Vec<OutputId>) {
        let is_on = |id: &OutputId| {
            let tree = self.surfaces.trees.iter().find(|tree| tree.root == *root);
            tree.zip(self.outputs.output(*id)).is_some_and(|(tree, on)| tree.beyond.contains(on))
        };
        let stays = beyond.into_iter().filter(is_on).collect();
        self.tree_spreads(root, stays);
    }

    /// The corner of a surface on the desktop, where it is at rest.
    pub(crate) fn surface_corner(&self, surface: &WlSurface) -> Option<Point> {
        let root = root_of(surface);
        let tree = self.surfaces.trees.iter().find(|tree| tree.root == root)?;
        let own = tree.surfaces.iter().find(|shown| shown.surface == *surface)?.rect;
        let corner = self.geometry_corner(&root)?;
        let tree = self.scene.node(tree.node)?.rect.at_rest();
        // The surfaces of a window are laid from the corner of its title bar.
        let bar = self.xdg.window(&root).map_or(0., |id| self.bar_height(id));
        Some(Point::new(corner.x + tree.x + own.x, corner.y - bar + tree.y + own.y))
    }

    /// The output a tree of surfaces is on, or none when it is not known yet.
    pub(crate) fn output_of(&self, root: &WlSurface) -> Option<OutputId> {
        if self.is_cursor(root) {
            return self.output_in_use();
        }
        if self.is_icon(root) {
            return self.output_of_icon(root);
        }
        if self.is_method_popup(root) {
            return self.output_of_method_popup(root);
        }
        let base = self.xdg.base(root);
        let of_window = || self.window_output(self.xdg.window(&base)?);
        self.shell_output(&base).or_else(|| self.layers.output(&base)).or_else(of_window)
    }

    /// Lets go of a picture on every device.
    pub(crate) fn remove_picture(&mut self, content: ContentId) {
        self.surfaces.guests.forget(content);
        self.surfaces.kept.remove(&content);
        for device in self.backend.devices() {
            if let Some(renderer) = self.backend.renderer(device) {
                renderer.remove_picture(content);
            }
        }
        self.free_textures_later();
    }

    fn import(&mut self, surface: &WlSurface, before: Option<CommitCounter>, gpus: &[DeviceId]) -> Option<Imported> {
        let largest = self.surfaces.largest;
        if picture_size(surface).is_some_and(|(width, height)| width.max(height) > largest as u32) {
            surface.post_error(wl_surface::Error::InvalidSize, format!("no side of a buffer can be over {largest}"));
            return None;
        }
        let pictures: Vec<_> =
            gpus.iter().filter_map(|device| Some((*device, self.picture_on(*device, surface)?))).collect();
        let whole = pictures.len() == gpus.len();
        let (view, commit, damage) = with_renderer_surface_state(surface, |state| {
            let damage = before.map(|before| few(state.damage_since(Some(before)).into_iter().collect()));
            Some((state.view()?, state.current_commit(), damage))
        })
        .flatten()?;
        let source = Rect::new(view.src.loc.x, view.src.loc.y, view.src.size.w, view.src.size.h);
        let size = size_of(surface, view.dst);
        Some(Imported { pictures, commit: whole.then_some(commit), damage, source, size })
    }

    /// How pictures went from one GPU to another, and what was found of the memory between them.
    pub fn copies_found(&self) -> Vec<Found> {
        self.surfaces.uploads.found.lock().unwrap_or_else(PoisonError::into_inner).values().cloned().collect()
    }

    /// What a surface shows, on a GPU that can read its buffer. None when that cannot.
    fn read_on(&mut self, device: DeviceId, surface: &WlSurface) -> Option<Picture> {
        if self.surfaces.faults.unread == Some(device) {
            return None;
        }
        // The thread works for the first one.
        let is_first = self.backend.devices().first() == Some(&device);
        let uploaded = is_first.then(|| self.uploaded(surface)).flatten();
        let gles = self.backend.renderer(device)?.gles();
        let buffer =
            with_renderer_surface_state(surface, |state| state.buffer().map(|it| WlBuffer::clone(it))).flatten();
        if buffer.is_some_and(|buffer| get_dmabuf(&buffer).is_ok_and(|dmabuf| !mapped::can_reach(gles, dmabuf))) {
            return None;
        }
        if uploaded.is_none()
            && let Err(error) = with_states(surface, |states| import_surface(gles, states))
        {
            tracing::debug!(%error, ?device, "a buffer could not be read");
        }
        let context = gles.context_id();
        with_renderer_surface_state(surface, |state| {
            let texture = uploaded.or_else(|| state.texture(context.clone()).cloned())?;
            shown(state, texture, context)
        })
        .flatten()
    }

    fn place_of_tree(&self, root: &WlSurface) -> Option<RectValue> {
        Some(self.scene.node(self.surfaces.tree_node(root)?)?.rect.clone())
    }

    /// The outputs that a commit in a window concerns, when it left every surface of it where it was. None when others can
    /// look different as well. One that is drawn without need takes this thread into the driver of its GPU, which can hold
    /// it for as long as another program has that driver busy.
    fn only_shown_on(&self, root: &WlSurface, lay: Option<RectValue>) -> Option<Vec<OutputId>> {
        let id = self.xdg.window(root)?;
        let lies = lay.is_some() && lay == self.place_of_tree(root);
        let is_in_preview = || self.surfaces.trees.iter().any(|tree| tree.root == *root && !tree.previews.is_empty());
        if !lies || !self.surfaces.is_laid(root) || self.desktop.has_overview() || is_in_preview() {
            return None;
        }
        let shown = Some(self.shown_on(root)).filter(|outputs| !outputs.is_empty())?;
        let is_taken = |output: &OutputId| self.zoom_of(*output) > 1. || self.wants_capture(*output);
        let is_more = |output: &OutputId| !shown.contains(output) && is_taken(output) && self.is_on(root, id, *output);
        let more: Vec<_> = self.outputs.ids().into_iter().filter(is_more).collect();
        Some([shown, more].concat())
    }

    /// Whether an output has a part of a window, also one that its frame leaves out.
    fn is_on(&self, root: &WlSurface, id: WindowId, output: OutputId) -> bool {
        let Some(screen) = self.outputs.rect(output) else { return false };
        let whole = self.desktop.layout().window(id).map(|window| window.rect);
        let tree = self.surfaces.trees.iter().find(|tree| tree.root == *root);
        let parts = tree.into_iter().flat_map(|tree| &tree.surfaces).filter_map(|shown| {
            let corner = self.surface_corner(&shown.surface)?;
            Some(Rect::new(corner.x, corner.y, shown.rect.width, shown.rect.height))
        });
        // A recording of the window itself is made with the display of its workspace, wherever it lies.
        let is_recorded_with = || self.is_captured(root) && self.window_output(id) == Some(output);
        is_recorded_with() || whole.into_iter().chain(parts).any(|part| part.meets(screen))
    }

    /// Sees to the callback of a tree that no output shows.
    pub(crate) fn frame_soon(&mut self, root: &WlSurface) {
        if let Some(nodes) = self.surfaces.trees.iter().find(|tree| tree.root == *root).map(Tree::nodes) {
            self.frame_unseen(root, &nodes, self.unseen_wait(root));
        }
    }

    /// How long a tree of surfaces that is in no frame waits for its callback.
    pub(crate) fn unseen_wait(&self, root: &WlSurface) -> Duration {
        if let Some(wait) = self.held_wait(root) {
            return wait;
        }
        match self.shell_waits_for(root) {
            Some(true) => Duration::ZERO,
            Some(false) => Duration::from_millis(100),
            None if self.is_game(root) => self.hidden_game_waits(root),
            // As often as a display of 60 Hz: whoever records it sees it all the time.
            None if self.is_captured(root) => Duration::from_micros(16_667),
            None => Duration::from_secs(1),
        }
    }

    /// Tells a tree of surfaces the scale to draw at, and how a plane would have to turn what is drawn upright.
    pub(crate) fn set_scale(&self, root: &WlSurface, scale: f64, transform: Transform) {
        with_surface_tree_upward(
            root,
            (),
            |_, _, ()| TraversalAction::DoChildren(()),
            |surface, states, ()| {
                send_surface_state(surface, states, scale.ceil() as i32, transform);
                with_fractional_scale(states, |fractional| fractional.set_preferred_scale(scale));
            },
            |_, _, ()| true,
        );
    }
}

/// The surfaces of a tree that have a picture, the lowest first, and where they are from the corner of the root.
fn corners(root: &WlSurface) -> Vec<(WlSurface, smithay::utils::Point<i32, Logical>)> {
    let mut found = Vec::new();
    with_surface_tree_upward(
        root,
        smithay::utils::Point::default(),
        |surface, states, at| match offset(states).filter(|_| surface.alive()) {
            Some(by) => TraversalAction::DoChildren(*at + by),
            None => TraversalAction::SkipChildren,
        },
        |surface, states, at| {
            if let Some(by) = offset(states).filter(|_| surface.alive()) {
                found.push((surface.clone(), *at + by));
            }
        },
        |_, _, _| true,
    );
    found
}

/// The size of a surface on the desktop.
fn size_of(surface: &WlSurface, size: smithay::utils::Size<i32, Logical>) -> Size {
    of_x11::shrunk(Size::new(f64::from(size.w), f64::from(size.h)), points(surface))
}

/// Where a surface is from its parent, or none while it has no picture.
fn offset(states: &SurfaceData) -> Option<smithay::utils::Point<i32, Logical>> {
    let data = states.data_map.get::<smithay::backend::renderer::utils::RendererSurfaceStateUserData>()?;
    let view = data.lock().ok()?.view()?;
    Some(view.offset)
}

/// A texture as the picture of what a surface shows.
fn shown(state: &RendererSurfaceState, texture: GlesTexture, context: ContextId<GlesTexture>) -> Option<Picture> {
    let view = state.view()?;
    Some(Picture {
        texture,
        context,
        size: state.buffer_size().unwrap_or(view.dst),
        transform: state.buffer_transform(),
        opaque: Picture::regions(state.opaque_regions().unwrap_or_default(), view.src, view.dst),
        buffer: state.buffer().cloned(),
        memory: None,
        blank: state.buffer().is_some_and(|buffer| is_blank(buffer)),
    })
}

/// What Smithay keeps of a client's commits. Xwayland's client has data of Smithay's own in place of ours.
pub(crate) fn compositor_state(client: &Client) -> Option<&CompositorClientState> {
    let own = client.get_data::<ClientState>().map(|data| &data.compositor);
    own.or_else(|| Some(&client.get_data::<XWaylandClientData>()?.compositor_state))
}

impl CompositorHandler for State {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.surfaces.compositor
    }

    #[expect(clippy::expect_used, reason = "every client is inserted by insert_client or is Xwayland")]
    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        compositor_state(client).expect("a client without data")
    }

    fn new_surface(&mut self, surface: &WlSurface) {
        self.scale_of_x11(surface);
        self.watch_commits(surface);
    }

    fn new_subsurface(&mut self, surface: &WlSurface, parent: &WlSurface) {
        let above = std::iter::successors(Some(parent.clone()), get_parent).take(DEEPEST + 1).count();
        if above + height(surface) > DEEPEST {
            let error = wl_subcompositor::Error::BadParent;
            self.end_client::<WlSubcompositor>(surface, error, &format!("over {DEEPEST} subsurfaces in each other"));
        } else if size(&root_of(parent)) > MOST {
            let error = wl_subcompositor::Error::BadParent;
            self.end_client::<WlSubcompositor>(surface, error, &format!("over {MOST} surfaces in a tree"));
        }
    }

    fn commit(&mut self, surface: &WlSurface) {
        let draws = with_states(surface, |states| {
            let mut attributes = states.cached_state.get::<SurfaceAttributes>();
            matches!(attributes.current().buffer, Some(BufferAssignment::NewBuffer(_)))
        });
        on_commit_buffer_handler::<Self>(surface);
        self.keep_from_clients(surface);
        self.simplify_regions(surface);
        self.note_commit(surface);
        self.note_drawn(surface);
        self.commit_cursor(surface);
        self.commit_icon(surface);
        self.pictures_handed_over(surface);
        if is_sync_subsurface(surface) {
            return;
        }
        let root = root_of(surface);
        let lay = self.place_of_tree(&root);
        if root == *surface && self.commit_shell(&root, draws) {
            self.frame_soon(&root);
        } else {
            if !self.commit_method_popup(&root) && !self.commit_popup(&root) && !self.commit_layer(&root) {
                self.commit_window(&root);
            }
            self.surfaces.note_commit(&root);
        }
        if !self.surfaces.has_tree(&root) && with_states(surface, has_turn) {
            // It is in no frame, and no tree of the scene tells so.
            self.frame_unseen(&root, &[], self.unseen_wait(&root));
        }
        if root == *surface {
            // It can have become a game.
            self.tell_feedback(&root);
        }
        if draws {
            self.note_panel(&root);
        }
        if root != *surface && self.waits_for_game(&root) {
            return;
        }
        self.refresh_pointer();
        match self.only_shown_on(&root, lay) {
            Some(outputs) => outputs.into_iter().for_each(|output| self.redraw(output)),
            None => self.redraw_all(),
        }
    }

    fn subsurface_destroyed(&mut self, _: &WlSurface, parent: &WlSurface) {
        self.surfaces.note_commit(&root_of(parent));
        self.refresh_pointer();
        self.redraw_all();
    }

    fn destroyed(&mut self, surface: &WlSurface) {
        self.buffers_go();
        self.forget_unseen(surface);
        self.forget_waits(surface);
        self.forget_turns(surface);
        self.preview_source_lost(surface);
        self.shell_surface_lost(surface);
        self.x11_surface_lost(surface);
        self.window_surface_lost(surface);
        if let Some(id) = self.xdg.window(surface) {
            self.window_closes(id, surface);
        }
        self.layer_lost(surface);
        if self.is_cursor(surface) {
            self.hide_cursor();
        }
        self.icon_lost(surface);
        self.method_popup_lost(surface);
        self.drop_tree(surface);
        self.surfaces.note_commit(&root_of(surface));
        self.refresh_pointer();
        self.redraw_all();
    }
}

impl State {
    /// Ends the client of an object with an error of the global it came through, which Smithay does not hand on.
    pub(crate) fn end_client<I: Resource>(&self, of: &impl Resource, error: impl Into<u32>, message: &str) {
        let Some(client) = of.client() else { return };
        let backend = self.display.backend_handle();
        let mut global = None;
        let looked = backend.with_all_objects_for(client.id(), |id| {
            if id.interface().name == I::interface().name {
                global = Some(id);
            }
        });
        if let (Ok(()), Some(global), Ok(message)) = (looked, global, CString::new(message)) {
            backend.post_error(global, error.into(), message);
        }
    }

    /// Learns from the renderers how large a client's buffer can be. Called when an output is added, since a GPU can come
    /// with it.
    pub(crate) fn measure_renderers(&mut self) {
        for device in self.backend.devices() {
            let Some(renderer) = self.backend.renderer(device) else { continue };
            let mut largest = 0;
            // SAFETY: the pointer is to one integer, which is what this name writes.
            if renderer.gles().with_context(|gl| unsafe { gl.GetIntegerv(ffi::MAX_TEXTURE_SIZE, &mut largest) }).is_ok()
            {
                self.surfaces.largest = self.surfaces.largest.min(largest);
            }
        }
    }
}

impl BufferHandler for State {
    fn buffer_destroyed(&mut self, buffer: &WlBuffer) {
        if get_dmabuf(buffer).is_ok() {
            self.buffers_go();
        }
    }
}

impl ShmHandler for State {
    fn shm_state(&self) -> &ShmState {
        &self.surfaces.shm
    }
}

impl FractionalScaleHandler for State {
    fn new_fractional_scale(&mut self, surface: WlSurface) {
        let root = root_of(&surface);
        if root.is_alive() {
            self.scale_for(&root);
        }
    }
}
