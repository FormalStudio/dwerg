//! `wl_surface` trees as pictures and scene nodes. Windows, shell surfaces and the cursor all come through here.

use std::time::Duration;

use dwerg_layout::{Rect, Size};
use dwerg_render::{DeviceId, Picture};
use dwerg_scene::{Content, ContentId, Node, NodeId};
use smithay::{
    backend::renderer::{
        Renderer as _,
        utils::{import_surface, on_commit_buffer_handler, with_renderer_surface_state},
    },
    reexports::wayland_server::{
        Client, DisplayHandle, Resource,
        protocol::{wl_buffer::WlBuffer, wl_surface::WlSurface},
    },
    utils::{Logical, Point, Transform},
    wayland::{
        buffer::BufferHandler,
        compositor::{
            CompositorClientState, CompositorHandler, CompositorState, SurfaceAttributes, SurfaceData, TraversalAction,
            get_parent, is_sync_subsurface, send_surface_state, with_states, with_surface_tree_upward,
        },
        fractional_scale::{FractionalScaleHandler, FractionalScaleManagerState, with_fractional_scale},
        presentation::PresentationState,
        shm::{ShmHandler, ShmState},
        viewporter::ViewporterState,
    },
};

use crate::{State, state::ClientState};

struct Tree {
    root: WlSurface,
    /// What the surfaces are laid into.
    parent: NodeId,
    /// The ones that have a picture, the root among them, the lowest first.
    surfaces: Vec<(WlSurface, NodeId, ContentId)>,
}

/// Every surface tree that is in the scene.
pub struct Surfaces {
    compositor: CompositorState,
    shm: ShmState,
    trees: Vec<Tree>,
    last_content: u64,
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
            _viewporter: ViewporterState::new::<State>(display),
            _fractional_scale: FractionalScaleManagerState::new::<State>(display),
            _presentation: PresentationState::new::<State>(display, rustix::time::ClockId::Monotonic as u32),
        }
    }

    /// The root of every tree in the scene, with its own node.
    pub(crate) fn trees(&self) -> impl Iterator<Item = (&WlSurface, NodeId)> {
        self.trees.iter().filter_map(|tree| {
            let own = tree.surfaces.iter().find(|(surface, ..)| *surface == tree.root)?;
            Some((&tree.root, own.1))
        })
    }

    /// The surface a node shows.
    pub fn at_node(&self, node: NodeId) -> Option<&WlSurface> {
        self.trees.iter().flat_map(|tree| &tree.surfaces).find(|(_, n, _)| *n == node).map(|(surface, ..)| surface)
    }

    /// The root surface of a tree one of whose nodes this is.
    pub fn root_at_node(&self, node: NodeId) -> Option<&WlSurface> {
        let tree = self.trees.iter().find(|tree| tree.surfaces.iter().any(|(_, n, _)| *n == node))?;
        Some(&tree.root)
    }
}

/// The pixels of a surface's picture, or nothing before it has one.
pub fn picture_size(surface: &WlSurface) -> Option<(u32, u32)> {
    with_renderer_surface_state(surface, |state| {
        let (size, scale) = (state.buffer_size()?, state.buffer_scale());
        Some(((size.w * scale) as u32, (size.h * scale) as u32))
    })
    .flatten()
}

/// The size of a surface's picture on the screen, or none while it has none.
pub fn surface_size(surface: &WlSurface) -> Option<Size> {
    let size = with_renderer_surface_state(surface, |state| state.surface_size()).flatten()?;
    Some(Size::new(f64::from(size.w), f64::from(size.h)))
}

/// Whether a surface of the tree waits for a frame callback.
pub(crate) fn wants_frame(root: &WlSurface) -> bool {
    let mut wants = false;
    with_surface_tree_upward(
        root,
        (),
        |_, _, ()| TraversalAction::DoChildren(()),
        |_, states, ()| {
            wants |= !states.cached_state.get::<SurfaceAttributes>().current().frame_callbacks.is_empty();
        },
        |_, _, ()| true,
    );
    wants
}

/// What a surface shows.
struct Imported {
    /// Its picture on each device that could read the buffer.
    pictures: Vec<(DeviceId, Picture)>,
    /// The piece of the picture to show.
    source: Rect,
    /// How large on the screen.
    size: Size,
}

impl State {
    /// Lays a tree of surfaces into a node, which it follows from then on: every commit updates pictures and places.
    pub(crate) fn show_tree(&mut self, root: &WlSurface, parent: NodeId) {
        self.surfaces.trees.push(Tree { root: root.clone(), parent, surfaces: Vec::new() });
        self.update_tree(root);
    }

    /// Forgets a tree and leaves its last pictures where they are. Whoever asks for that removes them later, with the
    /// node the tree was laid into.
    pub(crate) fn leave_tree(&mut self, root: &WlSurface) -> Vec<ContentId> {
        let Some(index) = self.surfaces.trees.iter().position(|tree| tree.root == *root) else { return Vec::new() };
        self.surfaces.trees.remove(index).surfaces.into_iter().map(|(.., content)| content).collect()
    }

    /// Takes a tree out of the scene.
    pub(crate) fn drop_tree(&mut self, root: &WlSurface) {
        let Some(index) = self.surfaces.trees.iter().position(|tree| tree.root == *root) else { return };
        for (_, node, content) in self.surfaces.trees.remove(index).surfaces {
            self.scene.remove(node);
            self.remove_picture(content);
        }
    }

    fn update_tree(&mut self, root: &WlSurface) {
        let Some(index) = self.surfaces.trees.iter().position(|tree| tree.root == *root) else { return };
        let mut found: Vec<(WlSurface, Point<i32, Logical>)> = Vec::new();
        with_surface_tree_upward(
            root,
            Point::<i32, Logical>::default(),
            |_, states, at| match offset(states) {
                Some(by) => TraversalAction::DoChildren(*at + by),
                None => TraversalAction::SkipChildren,
            },
            |surface, states, at| {
                if let Some(by) = offset(states) {
                    found.push((surface.clone(), *at + by));
                }
            },
            |_, _, _| true,
        );
        let (parent, old) = {
            let tree = &mut self.surfaces.trees[index];
            (tree.parent, std::mem::take(&mut tree.surfaces))
        };
        let mut surfaces = Vec::with_capacity(found.len());
        for (surface, at) in found {
            let known = old.iter().find(|(s, ..)| *s == surface).map(|(_, node, content)| (*node, *content));
            let content = known.map_or_else(
                || {
                    self.surfaces.last_content += 1;
                    ContentId(self.surfaces.last_content)
                },
                |(_, content)| content,
            );
            let Some(Imported { pictures, source, size }) = self.import(&surface) else { continue };
            for (device, picture) in pictures {
                if let Some(renderer) = self.backend.renderer(device) {
                    renderer.set_picture(content, picture);
                }
            }
            let rect = Rect::new(f64::from(at.x), f64::from(at.y), size.width, size.height);
            let content_of_node = Content::Picture { id: content, source: source.into() };
            let node = match known.and_then(|(node, _)| Some((node, self.scene.node_mut(node)?))) {
                Some((id, node)) => {
                    node.rect = rect.into();
                    node.content = content_of_node;
                    Some(id)
                }
                None => self.scene.insert(parent, Node { input: true, ..Node::new(rect, content_of_node) }),
            };
            let Some(node) = node else { continue };
            self.scene.restack(node, None);
            surfaces.push((surface, node, content));
        }
        for (_, node, content) in old.iter().filter(|(s, ..)| !surfaces.iter().any(|(new, ..)| new == s)) {
            self.scene.remove(*node);
            self.remove_picture(*content);
        }
        self.surfaces.trees[index].surfaces = surfaces;
    }

    /// Lets go of a picture on every device.
    pub(crate) fn remove_picture(&mut self, content: ContentId) {
        for device in self.backend.devices() {
            if let Some(renderer) = self.backend.renderer(device) {
                renderer.remove_picture(content);
            }
        }
    }

    fn import(&mut self, surface: &WlSurface) -> Option<Imported> {
        let mut pictures = Vec::new();
        for device in self.backend.devices() {
            let Some(renderer) = self.backend.renderer(device) else { continue };
            let gles = renderer.gles();
            if let Err(error) = with_states(surface, |states| import_surface(gles, states)) {
                tracing::warn!(%error, ?device, "a buffer could not be read");
            }
            let context = gles.context_id();
            let picture = with_renderer_surface_state(surface, |state| {
                let texture = state.texture(context).cloned()?;
                let view = state.view()?;
                Some(Picture {
                    texture,
                    size: state.buffer_size().unwrap_or(view.dst),
                    transform: state.buffer_transform(),
                    opaque: Picture::regions(state.opaque_regions().unwrap_or_default(), view.src, view.dst),
                    buffer: state.buffer().cloned(),
                })
            });
            pictures.extend(picture.flatten().map(|picture| (device, picture)));
        }
        let view = with_renderer_surface_state(surface, |state| state.view()).flatten()?;
        let source = Rect::new(view.src.loc.x, view.src.loc.y, view.src.size.w, view.src.size.h);
        Some(Imported { pictures, source, size: Size::new(f64::from(view.dst.w), f64::from(view.dst.h)) })
    }

    /// How long a tree of surfaces that is in no frame waits for its callback.
    pub(crate) fn unseen_wait(&self, root: &WlSurface) -> Duration {
        match self.shell_waits_for(root) {
            Some(true) => Duration::ZERO,
            Some(false) => Duration::from_millis(100),
            None => Duration::from_secs(1),
        }
    }

    /// Tells a tree of surfaces the scale to draw at.
    pub(crate) fn set_scale(&self, root: &WlSurface, scale: f64) {
        with_surface_tree_upward(
            root,
            (),
            |_, _, ()| TraversalAction::DoChildren(()),
            |surface, states, ()| {
                send_surface_state(surface, states, scale.ceil() as i32, Transform::Normal);
                with_fractional_scale(states, |fractional| fractional.set_preferred_scale(scale));
            },
            |_, _, ()| true,
        );
    }
}

/// Where a surface is from its parent, or none while it has no picture.
fn offset(states: &SurfaceData) -> Option<Point<i32, Logical>> {
    let data = states.data_map.get::<smithay::backend::renderer::utils::RendererSurfaceStateUserData>()?;
    let view = data.lock().ok()?.view()?;
    Some(view.offset)
}

impl CompositorHandler for State {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.surfaces.compositor
    }

    #[expect(clippy::expect_used, reason = "every client is inserted by insert_client, with this data")]
    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        &client.get_data::<ClientState>().expect("a client without data").compositor
    }

    fn commit(&mut self, surface: &WlSurface) {
        on_commit_buffer_handler::<Self>(surface);
        if is_sync_subsurface(surface) {
            return;
        }
        let mut root = surface.clone();
        while let Some(parent) = get_parent(&root) {
            root = parent;
        }
        if !self.commit_shell(&root) {
            self.commit_window(&root);
        }
        self.update_tree(&root);
        let own = self.surfaces.trees().find(|(surface, _)| **surface == root).map(|(_, node)| node);
        if let Some(node) = own {
            self.frame_unseen(&root, node, self.unseen_wait(&root));
        }
        self.redraw_all();
    }

    fn destroyed(&mut self, surface: &WlSurface) {
        self.forget_unseen(surface);
        self.shell_surface_lost(surface);
        self.drop_tree(surface);
        self.redraw_all();
    }
}

impl BufferHandler for State {
    fn buffer_destroyed(&mut self, _: &WlBuffer) {}
}

impl ShmHandler for State {
    fn shm_state(&self) -> &ShmState {
        &self.surfaces.shm
    }
}

impl FractionalScaleHandler for State {
    fn new_fractional_scale(&mut self, surface: WlSurface) {
        let mut root = surface;
        while let Some(parent) = get_parent(&root) {
            root = parent;
        }
        if root.is_alive() {
            self.scale_for(&root);
        }
    }
}
