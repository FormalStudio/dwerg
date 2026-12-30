use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet, btree_map::Entry},
    ops::{Range, Sub},
    rc::Rc,
    time::Duration,
};

use dwerg_scene::{Color, ContentId, Frame, Group, NodeId, OutputId, Paint, Quad, Rect, Time};
use smithay::{
    backend::{
        SwapBuffersError,
        allocator::{Fourcc, dmabuf::Dmabuf},
        egl::{EGLContext, EGLDevice, EGLDisplay},
        renderer::{
            Bind as _, Color32F, ContextId, ExportMem as _, Frame as _, Offscreen as _, Renderer as _, Texture as _,
            damage::OutputDamageTracker,
            element::Id,
            gles::{GlesError, GlesRenderer, GlesTexture, ffi},
            sync::SyncPoint,
            utils::{CommitCounter, DamageBag},
        },
    },
    utils::{Buffer as Pixels, Physical, Point, Rectangle, Size, Transform},
    wayland::dmabuf::get_dmabuf,
};

use crate::{
    Element, Image, Offscreen, Picture,
    blur::{Blurred, Plan, half},
    element::{Behind, Key, Look, Made, Second, What, blended},
    offscreen::Shows,
    picture::{Kept, buffer_rect},
    pool::{Format, KEEP, bytes},
    small::{self, Small},
    tools::{Tools, area},
};

/// Why nothing could be drawn.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// There is no EGL device to draw with.
    #[error("no EGL device: {0}")]
    Device(String),
    /// GL refused.
    #[error(transparent)]
    Gles(#[from] GlesError),
    /// The buffers could not be shown.
    #[error(transparent)]
    Swap(#[from] SwapBuffersError),
    /// Smithay's damage tracker could not draw.
    #[error("drawing failed: {0}")]
    Damage(String),
}

/// What frames are drawn with, a GPU or Mesa's software renderer. Given out by the backend. Each has a [`Renderer`] of its
/// own, and a [`Picture`] belongs to the one it was made with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DeviceId(pub u32);

/// How many bytes of a GPU's memory are the compositor's own there, apart from the buffers of the displays.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Memory {
    /// Copies of what clients have in ordinary memory, and what the compositor draws itself, such as wallpapers.
    pub pictures: u64,
    /// What can be made again: what is blurred, and windows at a smaller size.
    pub caches: u64,
}

/// What drawing cost since the renderer was made, in counts that are the same on every machine.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counters {
    /// Times a framebuffer was drawn into: the output's, and those of blurs, groups and small copies.
    pub passes: u64,
    /// Draws, without clearing.
    pub draws: u64,
    /// Pixels in the damage.
    pub damaged: u64,
    /// Pixels those draws covered, in all passes. Over `damaged` it says how often a pixel was drawn.
    pub shaded: u64,
    /// Blurs, of a wallpaper or of what is behind a material.
    pub blurs: u64,
    /// Textures and framebuffers made. A frame that needs one can be late, so a motion has them at its start only.
    pub objects: u64,
    /// Shader programs compiled.
    pub shaders: u64,
}

impl Sub for Counters {
    type Output = Self;

    fn sub(self, before: Self) -> Self {
        Self {
            passes: self.passes - before.passes,
            draws: self.draws - before.draws,
            damaged: self.damaged - before.damaged,
            shaded: self.shaded - before.shaded,
            blurs: self.blurs - before.blurs,
            objects: self.objects - before.objects,
            shaders: self.shaders - before.shaders,
        }
    }
}

/// What came of a [`Renderer::draw`].
#[derive(Clone, Debug, Default)]
pub struct Drawn {
    /// What is different from the last frame in the same target. Empty when nothing is, and then nothing was drawn.
    pub damage: Vec<Rectangle<i32, Physical>>,
    /// What it cost.
    pub counters: Counters,
}

/// What an element of an earlier frame looked like, to tell whether it is a different one now.
#[derive(Debug)]
struct Seen {
    id: Id,
    damage: DamageBag<i32, Physical>,
    state: State,
    picture: Option<CommitCounter>,
    made: Rc<RefCell<Made>>,
    /// The number of the frame that had it last.
    frame: u64,
}

#[derive(Debug, PartialEq)]
enum State {
    Quad(Quad),
    /// Its opacity, where it is, and what is in it.
    Group(f32, Rectangle<i32, Physical>, Vec<Key>),
}

/// Among the parts of a node, its group.
const GROUP: u8 = u8::MAX;

/// The blurred copy of a wallpaper.
#[derive(Debug)]
struct Copy {
    of: ContentId,
    from: (CommitCounter, Rect, (i32, i32), Plan),
    blurred: Rc<Blurred>,
    used: Time,
}

/// GLES on one device, the pictures there, and what was drawn before.
#[derive(Debug)]
pub struct Renderer {
    pub(crate) gles: GlesRenderer,
    pub(crate) tools: Rc<Tools>,
    pub(crate) pq: crate::pq::Displays,
    pictures: BTreeMap<ContentId, Kept>,
    copies: Vec<Copy>,
    seen: BTreeMap<(OutputId, NodeId, u8), Seen>,
    shown: BTreeMap<OutputId, BTreeSet<NodeId>>,
    frames: u64,
    /// Whether a copy could not be made, so that the log has it once.
    failed: bool,
}

impl Renderer {
    /// Draws with a renderer that a backend made. Compiles the shaders for a normal frame.
    pub fn new(mut gles: GlesRenderer) -> Result<Self, Error> {
        let tools = Rc::new(Tools::new(&mut gles)?);
        if let Err(error) = Small::prepare(&mut gles) {
            tracing::warn!(%error, "the first overview will take longer to draw");
        }
        let (pictures, seen) = (BTreeMap::new(), BTreeMap::new());
        Ok(Self {
            gles,
            tools,
            pq: Default::default(),
            pictures,
            copies: Vec::new(),
            seen,
            shown: BTreeMap::new(),
            frames: 0,
            failed: false,
        })
    }

    /// Draws with Mesa's software renderer, which needs no display and no GPU.
    pub fn software() -> Result<Self, Error> {
        let device = |e: &dyn std::fmt::Display| Error::Device(e.to_string());
        let software = EGLDevice::enumerate()
            .map_err(|e| device(&e))?
            .find(EGLDevice::is_software)
            .ok_or_else(|| Error::Device("Mesa's software device is not installed".into()))?;
        // SAFETY: no other display is made for the software device, and Smithay keeps it as long as the context.
        let display = unsafe { EGLDisplay::new(software) }.map_err(|e| device(&e))?;
        let context = EGLContext::new(&display).map_err(|e| device(&e))?;
        // SAFETY: the context is new, so it is current on no other thread, and `Renderer` is not `Send`.
        Self::new(unsafe { GlesRenderer::new(context) }?)
    }

    /// The GLES renderer, for importing clients' buffers and for the display's compositor.
    pub fn gles(&mut self) -> &mut GlesRenderer {
        &mut self.gles
    }

    /// What the textures made here belong to.
    pub fn context(&self) -> ContextId<GlesTexture> {
        self.gles.context_id()
    }

    /// Everything counted since the renderer was made. A backend that draws the elements itself takes the difference
    /// over a frame, and adds its own pass and damage.
    pub fn counters(&self) -> Counters {
        self.tools.counts.get()
    }

    /// Gives a content its pixels, or new ones. What shows it is damaged.
    pub fn set_picture(&mut self, id: ContentId, picture: Picture) {
        self.change_picture(id, picture, None);
    }

    /// Gives a content new pixels that are different from the last ones in these rectangles only, in pixels of the
    /// buffer. Without any, nothing is drawn for it.
    pub fn update_picture(&mut self, id: ContentId, picture: Picture, damage: &[Rectangle<i32, Pixels>]) {
        self.change_picture(id, picture, Some(damage));
    }

    fn change_picture(&mut self, id: ContentId, picture: Picture, damage: Option<&[Rectangle<i32, Pixels>]>) {
        if picture.context != self.context() {
            tracing::error!(?id, "a picture of another GPU cannot be drawn");
            return self.remove_picture(id);
        }
        match self.pictures.get_mut(&id) {
            Some(kept) => kept.update(picture, damage),
            None => {
                self.pictures.insert(id, Kept::new(picture));
            }
        }
    }

    /// Lets go of a content's pixels. What shows it shows nothing.
    pub fn remove_picture(&mut self, id: ContentId) {
        self.pictures.remove(&id);
        self.copies.retain(|copy| copy.of != id);
    }

    /// Writes rows of a picture into the upper left corner of a texture of ours with four bytes for a pixel, which can be
    /// larger. Smithay's `update_memory` takes the pixels to be as wide as the texture.
    pub fn write_rows(
        &mut self,
        texture: &GlesTexture,
        pixels: &[u8],
        width: i32,
        rows: Range<i32>,
    ) -> Result<(), GlesError> {
        let row = width.max(0) as usize * 4;
        let there = pixels.get(rows.start.max(0) as usize * row..rows.end.max(0) as usize * row);
        let size = texture.size();
        let Some(pixels) = there.filter(|_| width <= size.w && rows.end <= size.h) else {
            return Err(GlesError::UnexpectedSize);
        };
        self.gles.with_context(|gl| {
            let (format, kind) = (ffi::RGBA, ffi::UNSIGNED_BYTE);
            // SAFETY: the context is current, the texture belongs to it and has room for the rows, and `pixels` is all of them.
            unsafe {
                gl.BindTexture(ffi::TEXTURE_2D, texture.tex_id());
                gl.TexParameteri(ffi::TEXTURE_2D, ffi::TEXTURE_WRAP_S, ffi::CLAMP_TO_EDGE as i32);
                gl.TexParameteri(ffi::TEXTURE_2D, ffi::TEXTURE_WRAP_T, ffi::CLAMP_TO_EDGE as i32);
                let high = rows.end - rows.start;
                gl.TexSubImage2D(ffi::TEXTURE_2D, 0, 0, rows.start, width, high, format, kind, pixels.as_ptr().cast());
                gl.BindTexture(ffi::TEXTURE_2D, 0);
            }
        })
    }

    /// How many contents have pixels here.
    pub fn count_pictures(&self) -> usize {
        self.pictures.len()
    }

    /// What it has in the memory of its GPU. A buffer that a client has there is the client's.
    pub fn memory(&self) -> Memory {
        let mut seen = BTreeSet::new();
        let mut memory = Memory { pictures: 0, caches: self.tools.pool.bytes() };
        for size in self.pq.sizes() {
            memory.caches += bytes(size);
        }
        for Kept { picture, small, .. } in self.pictures.values() {
            let is_clients = picture.buffer.as_ref().is_some_and(|buffer| get_dmabuf(buffer).is_ok());
            // Some contents have the same picture.
            if !is_clients && seen.insert(picture.texture.tex_id()) {
                memory.pictures += bytes(picture.texture.size().into());
            }
            // Half of it and so on add up to a third.
            memory.caches += small.as_ref().map_or(0, |small| bytes(small.texture.size().into()) * 4 / 3);
        }
        memory
    }

    /// Has it make no more for what it blurs than so many bytes, as when the GPU has no more. For tests.
    pub fn limit_blurs(&mut self, bytes: u64) {
        self.tools.pool.limit.set(bytes);
    }

    /// The pixels of a content.
    pub fn picture(&self, id: ContentId) -> Option<&Picture> {
        self.pictures.get(&id).map(|kept| &kept.picture)
    }

    /// Which version of its pixels a content has, to tell when they are different.
    pub fn version(&self, id: ContentId) -> Option<CommitCounter> {
        self.pictures.get(&id).map(Kept::commit)
    }

    /// The elements of a frame, the one in front first. What cannot be seen has none, and neither has a content
    /// without a picture. The colour behind them is [`clear_color`](Self::clear_color).
    ///
    /// Everything an output shows has to be in each of its frames: what was left out is forgotten. No frame may be open,
    /// since this draws the small copies of windows and the blurred one of the wallpaper.
    pub fn elements(&mut self, frame: &Frame) -> Result<Vec<Element>, Error> {
        self.frames += 1;
        self.free(frame.time, KEEP)?;
        let mut elements = Vec::with_capacity(frame.quads.len());
        for quads in frame.quads.chunk_by(|a, b| a.group.is_some() && a.group == b.group) {
            let group = quads.first().and_then(|quad| quad.group).and_then(|group| frame.groups.get(group));
            match (group, quads) {
                (Some(group), [_, _, ..]) => {
                    let mut children = Vec::with_capacity(quads.len());
                    for quad in quads {
                        children.extend(self.element(frame, quad)?);
                    }
                    elements.extend(self.group(frame, group, children));
                }
                // One alone needs no picture of its own.
                (Some(group), [quad]) => {
                    let quad = Quad { opacity: quad.opacity * group.opacity, ..quad.clone() };
                    elements.extend(self.element(frame, &quad)?);
                }
                (_, quads) => {
                    for quad in quads {
                        elements.extend(self.element(frame, quad)?);
                    }
                }
            }
        }
        let now = self.frames;
        self.seen.retain(|(output, ..), seen| *output != frame.output || seen.frame == now);
        look_behind(&mut elements, frame.background);
        let output = Rectangle::from_size(frame.size.into());
        uncover(&mut elements, output);
        self.shown.insert(frame.output, with_a_pixel(&elements, output));
        Ok(elements)
    }

    /// The nodes whose pictures can be seen in the last frame of an output: those that are not behind something opaque,
    /// by the same rule that leaves them out when it is drawn.
    pub fn shown(&self, id: OutputId) -> &BTreeSet<NodeId> {
        const NONE: &BTreeSet<NodeId> = &BTreeSet::new();
        self.shown.get(&id).unwrap_or(NONE)
    }

    /// Lets go of what was drawn for an output that is gone.
    pub fn forget_output(&mut self, id: OutputId) {
        self.seen.retain(|(output, ..), _| *output != id);
        self.shown.remove(&id);
        self.forget_pq(id);
    }

    /// Has every element count as new, and the small copies of windows made again. For tests that hold a frame of which only
    /// a part was drawn against one that owes nothing to those before it.
    pub fn forget_drawn(&mut self) {
        self.seen.clear();
        self.pq.outputs.clear();
        self.pictures.values_mut().for_each(Kept::forget);
    }

    /// Lets go of buffers that were drawn into and are gone. The next frame does that too, but there may be none for hours.
    pub fn forget_buffers(&mut self) -> Result<(), Error> {
        Ok(self.gles.cleanup_texture_cache()?)
    }

    /// Frees what was not used for so long. Each frame does that with ten seconds, except for blurred wallpapers, which
    /// take little memory and several passes. Nothing does while there is no frame.
    pub fn trim(&mut self, now: Time, keep: Duration) -> Result<(), Error> {
        self.copies.retain(|copy| now < copy.used + keep);
        self.free(now, keep)
    }

    fn free(&mut self, now: Time, keep: Duration) -> Result<(), Error> {
        for kept in self.pictures.values_mut() {
            kept.small.take_if(|small| now >= small.used + keep);
        }
        Ok(self.tools.pool.trim(&mut self.gles, now, keep)?)
    }

    /// The colour of a frame where no element is.
    pub fn clear_color(frame: &Frame) -> Color32F {
        let (r, g, b, a) = blended(frame.background);
        Color32F::new(r, g, b, a)
    }

    fn element(&mut self, frame: &Frame, quad: &Quad) -> Result<Option<Element>, Error> {
        let content = match quad.paint {
            Paint::Picture { id, .. } | Paint::Wallpaper { id, .. } => Some(id),
            _ => None,
        };
        let kept = content.map(|id| self.pictures.get(&id));
        if kept.is_some_and(|kept| kept.is_none()) {
            return Ok(None);
        }
        let kept = kept.flatten();
        let Some(mut look) = Look::new(quad, kept.map(|kept| &kept.picture)) else { return Ok(None) };
        let commit = kept.map(Kept::commit);
        let key = (frame.output, quad.node, quad.part);
        let seen = match self.seen.entry(key) {
            Entry::Vacant(entry) => entry.insert(Seen::new(State::Quad(quad.clone()), commit)),
            Entry::Occupied(entry) => entry.into_mut(),
        };
        if !matches!(&seen.state, State::Quad(old) if old == quad) {
            seen.state = State::Quad(quad.clone());
            seen.damage.reset();
        } else if seen.picture != commit {
            let since = seen.picture.and_then(|commit| kept?.since(commit));
            match (since, &look.what) {
                (Some(rects), What::Picture { picture, map, .. }) => {
                    let flipped = picture.texture.is_y_inverted();
                    let whole = Rectangle::from_size(look.shape.geometry.size);
                    let on_element = |r| map.on_element(r, flipped).intersection(whole);
                    seen.damage.add(rects.into_iter().filter_map(on_element));
                }
                _ => seen.damage.reset(),
            }
        }
        seen.picture = commit;
        seen.frame = self.frames;
        let (id, damage, made) = (seen.id.clone(), seen.damage.snapshot(), seen.made.clone());
        if let (Some(content), What::Picture { map, second, .. }) = (content, &mut look.what) {
            *second = match quad.paint {
                Paint::Wallpaper { source, blur, blurred, .. } => {
                    let plan = Plan::new(blur.radius);
                    let copy = self.copy(content, source, frame, plan);
                    let copy = self.or_without(copy);
                    copy.map(|copy| Second::Blurred { copy, light: blur.brightness, share: blurred })
                }
                _ if map.texels() > 1.001 => {
                    let small = self.small(content, map.texels(), quad.zoom < 1., frame.time);
                    self.or_without(small)
                }
                _ => None,
            };
        }
        Ok(Some(Element {
            id,
            node: quad.node,
            damage,
            look,
            tools: self.tools.clone(),
            made,
            behind: Behind::default(),
        }))
    }

    fn group(&mut self, frame: &Frame, group: &Group, children: Vec<Element>) -> Option<Element> {
        let keys = children.iter().map(Element::key).collect();
        let look = Look::group(children, group.opacity, frame.size)?;
        let state = State::Group(group.opacity, look.shape.geometry, keys);
        let seen = match self.seen.entry((frame.output, group.node, GROUP)) {
            Entry::Vacant(entry) => entry.insert(Seen::new(state, None)),
            Entry::Occupied(entry) => {
                let seen = entry.into_mut();
                if seen.state != state {
                    seen.state = state;
                    seen.damage.reset();
                }
                seen
            }
        };
        seen.frame = self.frames;
        let (id, damage, made) = (seen.id.clone(), seen.damage.snapshot(), seen.made.clone());
        Some(Element { id, node: group.node, damage, look, tools: self.tools.clone(), made, behind: Behind::default() })
    }

    /// A copy that only makes a picture nicer, or none of it: the frame is drawn all the same.
    fn or_without<T>(&mut self, copy: Result<Option<T>, Error>) -> Option<T> {
        copy.unwrap_or_else(|error| {
            if !std::mem::replace(&mut self.failed, true) {
                tracing::warn!(%error, "no copy of a picture could be made, so it is drawn as it is");
            }
            None
        })
    }

    /// The mipmaps of a picture of which `texels` fall on a pixel of the screen.
    ///
    /// Up to two of them the filter takes from each one, and a copy would only be softer. But what gets smaller by a
    /// motion of the scene has its copy from the start, or it would be made in the middle of that motion.
    fn small(&mut self, id: ContentId, texels: f64, shrinks: bool, now: Time) -> Result<Option<Second>, Error> {
        let Some(kept) = self.pictures.get_mut(&id) else { return Ok(None) };
        let wanted = small::is_for(texels);
        if !wanted {
            if let Some(small) = kept.small.as_mut().filter(|_| shrinks) {
                small.used = now;
            }
            if !shrinks || kept.small.is_some() {
                return Ok(None);
            }
        }
        let commit = kept.commit();
        if let Err(error) = Small::update(&mut kept.small, &mut self.gles, &self.tools, &kept.picture, commit, now) {
            kept.small = None;
            return Err(error.into());
        }
        // Both show for a short while, so that nothing changes at once on the way. Longer, and thin lines are uneven.
        let share = (4. * (texels - 2.)).clamp(0., 1.) as f32;
        let small = kept.small.as_ref().filter(|_| wanted);
        Ok(small.map(|small| Second::Small { texture: small.texture.clone(), share }))
    }

    /// The blurred copy of a wallpaper, made for the size of the output and not for that of the quad, which can move.
    fn copy(&mut self, id: ContentId, source: Rect, frame: &Frame, plan: Plan) -> Result<Option<Rc<Blurred>>, Error> {
        let Some(kept) = self.pictures.get(&id) else { return Ok(None) };
        let from = (kept.commit(), source, frame.size, plan);
        if let Some(copy) = self.copies.iter_mut().find(|copy| copy.of == id && copy.from == from) {
            copy.used = frame.time;
            return Ok(Some(copy.blurred.clone()));
        }
        // An older version of the picture is of no use to anybody, nor is one for a scale that no output has any more.
        self.copies.retain(|copy| copy.of != id || copy.from.0 == from.0 && frame.time < copy.used + KEEP);
        let size = (half(frame.size.0), half(frame.size.1));
        let lease = self.tools.pool.take(&mut self.gles, Format::Fine, size)?;
        let piece = buffer_rect(source, &kept.picture);
        let (texture, transform) = (&kept.picture.texture, kept.picture.transform);
        self.tools.paint(&mut self.gles, lease.texture(), size, |frame, whole| {
            self.tools.counts.drew(&[whole]);
            frame.render_texture_from_to(texture, piece, whole, &[whole], &[], transform, 1., None, &[])
        })?;
        let blurred = Rc::new(self.tools.blur.finish(&mut self.gles, lease, size, plan)?);
        self.copies.push(Copy { of: id, from, blurred: blurred.clone(), used: frame.time });
        Ok(Some(blurred))
    }

    /// A picture in memory to draw into.
    pub fn offscreen(&mut self, size: (i32, i32)) -> Result<Offscreen, Error> {
        self.offscreen_turned(size, Transform::Normal)
    }

    /// The same as the pixels of a display that is turned. The size is that of the frames.
    pub fn offscreen_turned(&mut self, size: (i32, i32), transform: Transform) -> Result<Offscreen, Error> {
        let mode = transform.transform_size(Size::<i32, Physical>::from(size));
        let texture = self.gles.create_buffer(Fourcc::Abgr8888, (mode.w, mode.h).into())?;
        Ok(Offscreen { texture, tracker: OutputDamageTracker::new(mode, 1.0, transform), shows: None })
    }

    /// Draws what is different from the last frame into the target. A frame that shows the same costs nothing.
    pub fn draw(&mut self, frame: &Frame, target: &mut Offscreen) -> Result<Drawn, Error> {
        let before = self.counters();
        let elements = self.elements(frame)?;
        let clear = Self::clear_color(frame);
        let shows = Shows { clear, elements: elements.iter().map(Element::key).collect() };
        if target.shows.as_ref() == Some(&shows) {
            return Ok(Drawn::default());
        }
        let age = usize::from(target.shows.take().is_some());
        let mut framebuffer = self.gles.bind(&mut target.texture)?;
        #[expect(clippy::disallowed_methods, reason = "counted below")]
        let result = target
            .tracker
            .render_output(&mut self.gles, &mut framebuffer, age, &elements, clear)
            .map_err(|e| Error::Damage(e.to_string()))?;
        target.shows = Some(shows);
        // Smithay binds the target only when there is damage.
        let Some(damage) = result.damage.cloned() else { return Ok(Drawn::default()) };
        self.gles.wait(&result.sync)?;
        self.tools.counts.add(|c| {
            c.passes += 1;
            c.damaged += area(&damage);
        });
        Ok(Drawn { damage, counters: self.counters() - before })
    }

    /// Draws a whole frame into a buffer of the backend's, for a display that is turned like this. It can be shown once the
    /// point is reached.
    pub fn draw_whole(&mut self, frame: &Frame, target: &mut Dmabuf, transform: Transform) -> Result<SyncPoint, Error> {
        let elements = self.elements(frame)?;
        self.draw_all(frame, target, transform, &elements)
    }

    /// The first frame shown with BT.2020 primaries and the PQ transfer function, in the same commit as the mode change.
    pub fn draw_whole_pq(
        &mut self,
        frame: &Frame,
        target: &mut Dmabuf,
        transform: Transform,
        white_nits: f32,
    ) -> Result<SyncPoint, Error> {
        let elements = self.pq_elements(frame, white_nits)?;
        self.draw_all(frame, target, transform, &elements)
    }

    fn draw_all(
        &mut self,
        frame: &Frame,
        target: &mut Dmabuf,
        transform: Transform,
        elements: &[Element],
    ) -> Result<SyncPoint, Error> {
        let mode = transform.transform_size(Size::<i32, Physical>::from(frame.size));
        let mut tracker = OutputDamageTracker::new(mode, 1.0, transform);
        let mut framebuffer = self.gles.bind(target)?;
        #[expect(clippy::disallowed_methods, reason = "counted on the next line")]
        let result = tracker
            .render_output(&mut self.gles, &mut framebuffer, 0, elements, Self::clear_color(frame))
            .map_err(|e| Error::Damage(e.to_string()))?;
        self.tools.counts.add(|c| c.passes += 1);
        Ok(result.sync)
    }

    /// Draws elements into a buffer of the backend's, over nothing and with `origin` at its upper left corner. It can be
    /// shown once the point is reached. A blur would read what is not in the buffer, so there is to be none.
    pub fn paint(
        &mut self,
        target: &mut Dmabuf,
        elements: &[Element],
        origin: Point<i32, Physical>,
    ) -> Result<SyncPoint, Error> {
        let size = smithay::backend::allocator::Buffer::size(target);
        let whole = Rectangle::from_size((size.w, size.h).into());
        let mut framebuffer = self.gles.bind(target)?;
        #[expect(clippy::disallowed_methods, reason = "counted on the next line")]
        let mut frame = self.gles.render(&mut framebuffer, whole.size, Transform::Normal)?;
        self.tools.counts.add(|c| c.passes += 1);
        frame.clear(Color32F::TRANSPARENT, &[whole])?;
        for element in elements.iter().rev() {
            let mut to = element.look.shape.geometry;
            to.loc -= origin;
            element.draw_within(&mut frame, to, &[whole])?;
        }
        Ok(frame.finish()?)
    }

    /// Reads a target back.
    pub fn read(&mut self, target: &mut Offscreen) -> Result<Image, Error> {
        let size = smithay::backend::renderer::Texture::size(&target.texture);
        let framebuffer = self.gles.bind(&mut target.texture)?;
        let mapping = self.gles.copy_framebuffer(&framebuffer, Rectangle::from_size(size), Fourcc::Abgr8888)?;
        let pixels = self.gles.map_texture(&mapping)?.to_vec();
        Ok(Image { width: size.w as u32, height: size.h as u32, pixels })
    }
}

impl Seen {
    fn new(state: State, picture: Option<CommitCounter>) -> Self {
        Self { id: Id::new(), damage: DamageBag::default(), state, picture, made: Rc::default(), frame: 0 }
    }
}

/// Tells each blur what it sees, from the back, since one can see another.
fn look_behind(elements: &mut [Element], clear: Color) {
    for i in (0..elements.len()).rev() {
        let (front, behind) = elements.split_at_mut(i + 1);
        let Some(element) = front.last_mut() else { continue };
        let see = |reads: Rectangle<i32, Physical>| {
            let seen = behind.iter().filter(|other| other.look.shape.geometry.overlaps(reads));
            let seen = seen.flat_map(|other| std::iter::once(other.key()).chain(other.behind.seen.iter().cloned()));
            Behind { clear, seen: seen.collect() }
        };
        if let Some(reads) = element.look.reads() {
            element.behind = see(reads);
        }
        if let What::Group(children) = &mut element.look.what {
            for child in children {
                if let Some(reads) = child.look.reads() {
                    child.behind = see(reads);
                }
            }
        }
    }
}

/// The nodes of the pictures that are not hidden altogether. Of a group that can be seen it has all.
fn with_a_pixel(elements: &[Element], output: Rectangle<i32, Physical>) -> BTreeSet<NodeId> {
    let mut nodes = BTreeSet::new();
    let mut front = Vec::new();
    for element in elements {
        let pictures = match &element.look.what {
            What::Picture { .. } => std::slice::from_ref(element),
            What::Group(children) => children,
            _ => &[],
        };
        let own = element.look.shape.geometry.intersection(output).filter(|_| !pictures.is_empty());
        if own.is_some_and(|own| !Rectangle::subtract_rects_many([own], front.iter().copied()).is_empty()) {
            nodes.extend(pictures.iter().map(|picture| picture.node));
        }
        front.extend(element.look.hides());
    }
    nodes
}

/// Lets nothing in front of a blur hide what the blur reads: that is not drawn otherwise, and the blur without it stays
/// when what was in front moves away. A blur that is hidden itself reads nothing.
fn uncover(elements: &mut [Element], output: Rectangle<i32, Physical>) {
    let mut hidden: Vec<(usize, Rectangle<i32, Physical>)> =
        elements.iter().enumerate().filter_map(|(i, element)| Some((i, element.look.reads()?))).collect();
    // One that is found can uncover another.
    while let Some(found) = hidden.iter().position(|(i, _)| {
        let own = elements[*i].look.shape.geometry.intersection(output);
        let front = elements[..*i].iter().flat_map(|element| element.look.hides());
        !Rectangle::subtract_rects_many(own, front).is_empty()
    }) {
        let (i, reads) = hidden.swap_remove(found);
        for element in &mut elements[..i] {
            element.look.uncover(reads);
        }
    }
}
