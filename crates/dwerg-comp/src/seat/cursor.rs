//! What the pointer looks like: a shape of the user's theme, or a surface of the app below it.
//!
//! Each output has a node in front of everything, and the pointer near a border shows on both sides of it. Whether a
//! display has a plane for that node is the backend's to know ([`Frame::cursor`](dwerg_scene::Frame::cursor)).

use std::{
    collections::{BTreeMap, HashMap},
    time::Duration,
};

use dwerg_anim::Time;
use dwerg_layout::{OutputId, Point, Rect, Size};
use dwerg_render::Picture;
use dwerg_scene::{Content, ContentId, Node, NodeId, Snap};
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{ImportMem, element::memory::MemoryBuffer},
    },
    input::pointer::{CursorIcon, CursorImageStatus, CursorImageSurfaceData},
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::Transform,
    wayland::compositor::{SurfaceAttributes, with_states},
};
use xcursor::parser::Image;

use super::theme::{Key, Theme};
use crate::{State, TimerId};

pub(super) struct Cursor {
    /// Whether it is drawn at all.
    shown: bool,
    /// It moved since a finger was put down.
    awake: bool,
    image: CursorImageStatus,
    /// Since when it is that.
    since: Time,
    theme: Option<Theme>,
    /// None for one that is on its way.
    shapes: HashMap<Key, Option<Vec<Step>>>,
    nodes: BTreeMap<OutputId, Shown>,
    /// The output whose node has the tree of the surface.
    tree_on: Option<OutputId>,
    /// When a moving shape has its next picture.
    next: Option<TimerId>,
}

/// One picture of a shape.
struct Step {
    id: ContentId,
    image: Image,
}

impl Cursor {
    pub fn new(shown: bool) -> Self {
        Self {
            shown,
            awake: false,
            image: CursorImageStatus::default_named(),
            since: Time::default(),
            theme: None,
            shapes: HashMap::new(),
            nodes: BTreeMap::new(),
            tree_on: None,
            next: None,
        }
    }

    fn surface(&self) -> Option<&WlSurface> {
        match &self.image {
            CursorImageStatus::Surface(surface) => Some(surface),
            _ => None,
        }
    }
}

/// The node of an output.
struct Shown {
    node: NodeId,
    /// What it shows, which stays while the next shape is read.
    look: Option<Look>,
}

/// What a node shows, in logical pixels.
#[derive(Clone, Copy)]
struct Look {
    id: ContentId,
    source: Rect,
    size: Size,
    hotspot: Point,
}

/// The least time a picture of a moving shape stays, whatever its file says. Each one is a frame.
const QUICKEST: u32 = 10;

/// The step of a moving shape after this time, and how long it stays, or none for one that does not move.
fn step(delays: &[u32], after: Duration) -> (usize, Option<Duration>) {
    if delays.len() < 2 {
        return (0, None);
    }
    let delays = || delays.iter().map(|delay| u64::from(*delay.max(&QUICKEST)));
    let all: u64 = delays().sum();
    let mut left = (after.as_millis() % u128::from(all)) as u64;
    for (i, delay) in delays().enumerate() {
        match left.checked_sub(delay) {
            Some(more) => left = more,
            None => return (i, Some(Duration::from_millis(delay - left))),
        }
    }
    (0, None)
}

impl super::Seats {
    /// An X11 client that sets no cursor inherits the root window's first frame.
    pub(crate) fn desktop_arrow(&self, size: u32) -> Option<&Image> {
        Some(&self.cursor.shapes.get(&(CursorIcon::Default, size))?.as_ref()?.first()?.image)
    }
}

impl State {
    /// Whether a surface is what the pointer looks like.
    pub(crate) fn is_cursor(&self, surface: &WlSurface) -> bool {
        self.seats.cursor.surface() == Some(surface)
    }

    /// The node that is the pointer on an output.
    pub(crate) fn cursor_node(&self, output: OutputId) -> Option<NodeId> {
        self.seats.cursor.nodes.get(&output).map(|shown| shown.node)
    }

    /// Draws the pointer or not.
    pub fn show_cursor(&mut self, shown: bool) {
        self.seats.cursor.shown = shown;
        self.place_cursor();
    }

    /// The pointer moved, or a finger took its place.
    pub(crate) fn wake_cursor(&mut self, awake: bool) {
        self.seats.cursor.awake = awake;
        self.view_follows();
        self.place_cursor();
    }

    /// Gives a new output its node, in front of all that was put there before.
    pub(crate) fn add_cursor(&mut self, output: OutputId, root: NodeId) {
        let node = Node { visible: false, snap: Snap::Size, ..Node::new(Rect::default(), Content::None) };
        if let Some(node) = self.scene.insert(root, node) {
            self.seats.cursor.nodes.insert(output, Shown { node, look: None });
            // The surface is to show there as well.
            self.seats.cursor.tree_on = None;
        }
    }

    /// The settings may name another theme now.
    pub(crate) fn cursor_theme_changed(&mut self) {
        self.seats.cursor.theme = None;
        for step in std::mem::take(&mut self.seats.cursor.shapes).into_values().flatten().flatten() {
            self.remove_picture(step.id);
        }
        self.place_cursor();
    }

    /// The theme's thread has read a shape.
    pub(super) fn cursor_read(&mut self, key: Key, images: Vec<Image>) {
        let steps = images.into_iter().map(|image| Step { id: self.surfaces.new_content(), image }).collect();
        self.seats.cursor.shapes.insert(key, Some(steps));
        self.place_cursor();
    }

    /// The surface is gone, and the app has to say what comes instead.
    pub(crate) fn hide_cursor(&mut self) {
        self.set_cursor(CursorImageStatus::Hidden);
    }

    pub(crate) fn set_cursor(&mut self, image: CursorImageStatus) {
        if self.seats.cursor.image == image {
            // The same surface can have another hotspot.
            return self.place_cursor();
        }
        self.seats.cursor.tree_on = None;
        self.seats.cursor.since = self.now();
        if let CursorImageStatus::Surface(before) = std::mem::replace(&mut self.seats.cursor.image, image) {
            self.drop_tree(&before);
        }
        self.place_cursor();
    }

    /// A surface was committed. When it is the pointer's, its hotspot stays where it was on the screen.
    pub(crate) fn commit_cursor(&mut self, surface: &WlSurface) {
        if !self.is_cursor(surface) {
            return;
        }
        with_states(surface, |states| {
            let by = states.cached_state.get::<SurfaceAttributes>().current().buffer_delta.take();
            let attributes = states.data_map.get::<CursorImageSurfaceData>().and_then(|data| data.lock().ok());
            if let Some((by, mut attributes)) = by.zip(attributes) {
                attributes.hotspot -= by;
            }
        });
    }

    /// Puts the picture of the pointer to where that is, on every output it touches.
    pub(crate) fn place_cursor(&mut self) {
        if let Some(timer) = self.seats.cursor.next.take() {
            self.cancel(timer);
        }
        let shows = self.seats.cursor.shown && self.seats.cursor.awake;
        if shows {
            self.lay_cursor_tree();
        }
        let at = self.seats.pointer;
        let mut next: Option<Duration> = None;
        let outputs = self.outputs.ids();
        let source = outputs.iter().copied().find(|&id| self.outputs.rect(id).is_some_and(|r| r.contains(at)));
        for output in outputs {
            let Some(rect) = self.outputs.rect(output) else { continue };
            let adjacent = source.filter(|&id| id != output);
            let new = if shows { self.cursor_look(output, source, &mut next) } else { Some(None) };
            let Some(shown) = self.seats.cursor.nodes.get_mut(&output) else { continue };
            if let Some(new) = new {
                shown.look = new;
            }
            let node_id = shown.node;
            let place = shown.look.map(|look| {
                let Look { id, source, size, hotspot } = look;
                let image = Rect::new(at.x - hotspot.x, at.y - hotspot.y, size.width, size.height);
                let mut image = adjacent.map_or(image, |other| self.cursor_across(other, output, image));
                let touches = rect.meets(image);
                image.x -= rect.x;
                image.y -= rect.y;
                (image, Content::Picture { id, source: source.into() }, touches)
            });
            let Some(node) = self.scene.node_mut(node_id) else { continue };
            let before = node.visible.then(|| (node.rect.clone(), node.content.clone()));
            let now = place.filter(|(.., touches)| *touches).map(|(rect, content, _)| (rect.into(), content));
            if now != before {
                node.visible = now.is_some();
                if let Some((rect, content)) = now {
                    (node.rect, node.content) = (rect, content);
                }
                self.redraw(output);
            }
        }
        self.seats.cursor.next = next.map(|wait| self.after(wait, Self::place_cursor));
    }

    /// Lays the surface below the node of the output the pointer is on, for its scale. The nodes of all outputs show its
    /// picture.
    fn lay_cursor_tree(&mut self) {
        let Some((surface, on)) = self.seats.cursor.surface().cloned().zip(self.output_in_use()) else { return };
        let Some(node) = self.cursor_node(on).filter(|_| self.seats.cursor.tree_on != Some(on)) else { return };
        self.seats.cursor.tree_on = Some(on);
        match self.surfaces.tree_node(&surface).filter(|tree| self.scene.node(*tree).is_some()) {
            Some(tree) => self.scene.reparent(tree, node),
            None => {
                self.drop_tree(&surface);
                self.show_tree(&surface, node);
            }
        }
        let nodes = self.seats.cursor.nodes.values().map(|shown| shown.node).collect();
        self.show_pieces(&surface, Some(nodes));
        self.tree_on_output(&surface);
    }

    /// The size of the pointer in logical pixels, within what can be drawn.
    pub(crate) fn cursor_size(&self) -> f64 {
        self.settings.appearance.cursor_size.clamp(1, 256).into()
    }

    /// What the pointer looks like on an output, or none while that is read from the theme. Shortens `next` to when a
    /// moving shape looks different.
    fn cursor_look(
        &mut self,
        output: OutputId,
        source: Option<OutputId>,
        next: &mut Option<Duration>,
    ) -> Option<Option<Look>> {
        let icon = match &self.seats.cursor.image {
            _ if self.game_panel.active() => CursorIcon::Default,
            CursorImageStatus::Hidden => return Some(None),
            CursorImageStatus::Surface(surface) => return Some(self.surface_look(surface)),
            CursorImageStatus::Named(icon) => *icon,
        };
        let device = self.outputs.info(output)?.device;
        // The entire sprite uses one theme frame, even when two GPUs import it.
        let scale = sprite_scale(
            self.outputs.info(output)?.scale,
            source.and_then(|id| self.outputs.info(id)).map(|info| info.scale),
        );
        let key = (icon, (self.cursor_size() * scale).round() as u32);
        let since = self.now() - self.seats.cursor.since;
        let Some(steps) = self.seats.cursor.shapes.get(&key) else {
            self.seats.cursor.shapes.insert(key, None);
            self.read_cursor(key);
            return None;
        };
        let steps = steps.as_ref()?;
        let (i, stays) = step(&steps.iter().map(|step| step.image.delay).collect::<Vec<_>>(), since);
        *next = next.iter().copied().chain(stays).min();
        let Step { id, image } = steps.get(i)?;
        if let Some(renderer) = self.backend.renderer(device).filter(|it| it.picture(*id).is_none()) {
            let size = (image.width as i32, image.height as i32);
            // The file has words of 0xAARRGGBB, whatever the crate calls them.
            match renderer.gles().import_memory(&image.pixels_rgba, Fourcc::Argb8888, size.into(), false) {
                Ok(texture) => {
                    let transform = Transform::Normal;
                    let memory = Some(MemoryBuffer::from_slice(&image.pixels_rgba, Fourcc::Argb8888, size));
                    let (size, opaque) = (size.into(), Vec::new());
                    let context = renderer.context();
                    let picture =
                        Picture { texture, context, size, transform, opaque, buffer: None, memory, blank: false };
                    renderer.set_picture(*id, picture);
                }
                Err(error) => tracing::warn!(%error, ?device, "the pointer has no picture"),
            }
        }
        let (width, height) = (f64::from(image.width), f64::from(image.height));
        Some(Some(Look {
            id: *id,
            source: Rect::new(0., 0., width, height),
            size: Size::new(width / scale, height / scale),
            hotspot: Point::new(f64::from(image.xhot) / scale, f64::from(image.yhot) / scale),
        }))
    }

    pub(crate) fn request_arrow(&mut self, size: u32) {
        let key = (CursorIcon::Default, size);
        if let std::collections::hash_map::Entry::Vacant(slot) = self.seats.cursor.shapes.entry(key) {
            slot.insert(None);
            self.read_cursor(key);
        }
    }

    fn read_cursor(&mut self, key: Key) {
        if self.seats.cursor.theme.is_none() {
            let name = self.settings.appearance.cursor.as_deref();
            match Theme::new(name, self.handle()) {
                Ok(theme) => self.seats.cursor.theme = Some(theme),
                Err(error) => tracing::error!(%error, "the cursor theme cannot be read, and there is no pointer"),
            }
        }
        if let Some(theme) = &self.seats.cursor.theme {
            theme.ask(key);
        }
    }

    fn surface_look(&self, surface: &WlSurface) -> Option<Look> {
        let (laid, own) = self.surfaces.laid(surface);
        let own = laid.get(own?)?;
        let hotspot = with_states(surface, |states| {
            let attributes = states.data_map.get::<CursorImageSurfaceData>()?.lock().ok()?;
            Some(attributes.hotspot)
        })?;
        let points = crate::surface::points(surface);
        let hotspot = Point::new(f64::from(hotspot.x) / points, f64::from(hotspot.y) / points);
        let size = Size::new(own.rect.width, own.rect.height);
        Some(Look { id: own.content, source: own.source, size, hotspot })
    }
}

fn sprite_scale(local: f64, source: Option<f64>) -> f64 {
    source.unwrap_or(local)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_fragments_use_the_same_theme_frame_and_hotspot() {
        for source in [1., 1.75] {
            let frame = |local| {
                let scale = sprite_scale(local, Some(source));
                let (size, hot) = if scale == 1. { (24., 4.) } else { (36., 7.) };
                (size / scale, hot / scale)
            };
            assert_eq!(frame(1.), frame(1.75));
        }
    }

    #[test]
    fn a_shape_that_moves_shows_each_picture_for_its_time() {
        let at = |delays: &[u32], ms| step(delays, Duration::from_millis(ms));
        let left = |ms| Some(Duration::from_millis(ms));
        assert_eq!(at(&[30, 50], 0), (0, left(30)));
        assert_eq!(at(&[30, 50], 29), (0, left(1)));
        assert_eq!(at(&[30, 50], 30), (1, left(50)));
        assert_eq!(at(&[30, 50], 80), (0, left(30)));
        assert_eq!(at(&[30], 100), (0, None));
        assert_eq!(at(&[0, 1], 11), (1, left(9)));
    }
}
