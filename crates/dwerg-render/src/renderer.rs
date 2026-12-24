use std::{collections::BTreeMap, ops::Sub};

use dwerg_scene::{Color, ContentId, Frame, NodeId, Paint, Quad};
use smithay::{
    backend::{
        SwapBuffersError,
        allocator::Fourcc,
        egl::{EGLContext, EGLDevice, EGLDisplay},
        renderer::{
            Bind, Color32F, ExportMem, Offscreen as _, Renderer as _,
            damage::OutputDamageTracker,
            element::Id,
            gles::{GlesError, GlesRenderer, GlesTexture},
            utils::{Buffer, CommitCounter},
        },
    },
    utils::{Logical, Physical, Rectangle, Size, Transform},
};

use crate::{Element, Image, Offscreen};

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

/// What a [`ContentId`] looks like at the moment.
#[derive(Clone, Debug)]
pub struct Picture {
    /// The pixels.
    pub texture: GlesTexture,
    /// Its size in logical pixels, which is what a quad's source counts in.
    pub size: Size<i32, Logical>,
    /// How the pixels are turned.
    pub transform: Transform,
    /// Where it hides what is behind it, in logical pixels.
    pub opaque: Vec<Rectangle<i32, Logical>>,
    /// The client's buffer, which is what a display's plane can show without drawing.
    pub buffer: Option<Buffer>,
}

/// What drawing cost, in counts that are the same on every machine.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counters {
    /// Times a framebuffer was bound.
    pub passes: u32,
    /// Quads drawn.
    pub draws: u32,
    /// Pixels in the damage.
    pub damaged: u64,
    /// Shaders compiled.
    pub shaders: u32,
}

impl Sub for Counters {
    type Output = Self;

    fn sub(self, before: Self) -> Self {
        Self {
            passes: self.passes - before.passes,
            draws: self.draws - before.draws,
            damaged: self.damaged - before.damaged,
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

#[derive(Debug)]
struct Entry {
    picture: Picture,
    commit: CommitCounter,
}

/// What an element of an earlier frame looked like, to tell whether it is a different one now.
#[derive(Debug)]
struct Seen {
    id: Id,
    commit: CommitCounter,
    quad: Quad,
    picture: CommitCounter,
}

/// GLES on one device, the pictures there, and what was drawn before.
#[derive(Debug)]
pub struct Renderer {
    gles: GlesRenderer,
    pictures: BTreeMap<ContentId, Entry>,
    seen: BTreeMap<(NodeId, u8), Seen>,
    counters: Counters,
}

impl Renderer {
    /// Draws with a renderer that a backend made.
    pub fn new(gles: GlesRenderer) -> Self {
        Self { gles, pictures: BTreeMap::new(), seen: BTreeMap::new(), counters: Counters::default() }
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
        Ok(Self::new(unsafe { GlesRenderer::new(context) }?))
    }

    /// The GLES renderer, for importing clients' buffers and for the display's compositor.
    pub fn gles(&mut self) -> &mut GlesRenderer {
        &mut self.gles
    }

    /// What was drawn so far, whoever asked for it.
    pub fn counters(&self) -> Counters {
        self.counters
    }

    /// Gives a content its pixels, or new ones. What shows it is damaged.
    pub fn set_picture(&mut self, id: ContentId, picture: Picture) {
        match self.pictures.get_mut(&id) {
            Some(entry) => {
                entry.picture = picture;
                entry.commit.increment();
            }
            None => {
                self.pictures.insert(id, Entry { picture, commit: CommitCounter::default() });
            }
        }
    }

    /// Lets go of a content's pixels. What shows it shows nothing.
    pub fn remove_picture(&mut self, id: ContentId) {
        self.pictures.remove(&id);
    }

    /// The pixels of a content.
    pub fn picture(&self, id: ContentId) -> Option<&Picture> {
        self.pictures.get(&id).map(|entry| &entry.picture)
    }

    /// One element for each quad of the frame, the one in front first. A quad of a content without a picture has none.
    /// The colour behind them is [`clear_color`](Self::clear_color).
    pub fn elements(&mut self, frame: &Frame) -> Vec<Element> {
        frame.quads.iter().filter_map(|quad| self.element(quad)).collect()
    }

    /// The colour of a frame where no element is.
    pub fn clear_color(frame: &Frame) -> Color32F {
        color32(frame.background, 1.)
    }

    fn element(&mut self, quad: &Quad) -> Option<Element> {
        let (kind, picture, entry) = match quad.paint {
            Paint::Shadow(_) => return None,
            Paint::Material(_) => (1, CommitCounter::default(), None),
            Paint::Color(_) => (2, CommitCounter::default(), None),
            Paint::Picture { id, .. } => {
                let entry = self.pictures.get(&id)?;
                (3, entry.commit, Some(entry))
            }
        };
        let seen = self.seen.entry((quad.node, kind)).or_insert_with(|| Seen {
            id: Id::new(),
            commit: CommitCounter::default(),
            quad: quad.clone(),
            picture,
        });
        if seen.quad != *quad || seen.picture != picture {
            seen.quad = quad.clone();
            seen.picture = picture;
            seen.commit.increment();
        }
        let color = match quad.paint {
            Paint::Material(material) => color32(material.color, quad.opacity),
            Paint::Color(color) => color32(color, quad.opacity),
            _ => Color32F::TRANSPARENT,
        };
        Some(Element::new(seen.id.clone(), seen.commit, quad, entry.map(|e| e.picture.clone()), color))
    }

    /// A picture in memory to draw into.
    pub fn offscreen(&mut self, size: (i32, i32)) -> Result<Offscreen, Error> {
        let texture = self.gles.create_buffer(Fourcc::Abgr8888, size.into())?;
        Ok(Offscreen { texture, tracker: OutputDamageTracker::new(size, 1.0, Transform::Normal), drawn: false })
    }

    /// Draws what is different from the last frame into the target.
    pub fn draw(&mut self, frame: &Frame, target: &mut Offscreen) -> Result<Drawn, Error> {
        let before = self.counters();
        let elements = self.elements(frame);
        let age = usize::from(target.drawn);
        let mut framebuffer = self.gles.bind(&mut target.texture)?;
        let result = target
            .tracker
            .render_output(&mut self.gles, &mut framebuffer, age, &elements, Self::clear_color(frame))
            .map_err(|e| Error::Damage(e.to_string()))?;
        let Some(damage) = result.damage.cloned() else { return Ok(Drawn::default()) };
        target.drawn = true;
        self.gles.wait(&result.sync)?;
        self.counters.passes += 1;
        self.counters.draws += elements.len() as u32;
        self.counters.damaged += damage.iter().map(|r| r.size.w as u64 * r.size.h as u64).sum::<u64>();
        Ok(Drawn { damage, counters: self.counters() - before })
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

fn color32(color: Color, opacity: f32) -> Color32F {
    let a = color.a * opacity;
    Color32F::new(color.r * a, color.g * a, color.b * a, a)
}
