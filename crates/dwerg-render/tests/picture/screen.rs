//! What a display does with a frame: several buffers in turn, turned outputs, and a picture to hold it against.

use dwerg_render::{Element, Frame, OutputId, Renderer};
use dwerg_scene::{Color, NodeId, Paint, Rect};
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            Bind, ExportMem, Offscreen as _,
            damage::OutputDamageTracker,
            element::{Element as Smithay, Id, Kind, RenderElement},
            gles::{GlesError, GlesFrame, GlesRenderer, GlesTexture},
            utils::{CommitCounter, DamageSet, OpaqueRegions},
        },
    },
    utils::{Buffer, Physical, Rectangle, Scale, Size, Transform, user_data::UserDataMap},
};

use crate::stage::Stage;

/// An output with buffers of its own, which are drawn into in any order.
pub struct Screen {
    pub output: OutputId,
    pub root: NodeId,
    transform: Transform,
    tracker: OutputDamageTracker,
    /// Each with the number of the frame it holds.
    buffers: Vec<(GlesTexture, u64)>,
    frames: u64,
    shown: usize,
}

/// Pixels that are not what they should be.
pub struct Wrong {
    pub what: String,
    pub shown: Vec<u8>,
    pub truth: Vec<u8>,
}

fn mode(frame: (i32, i32), transform: Transform) -> Size<i32, Buffer> {
    transform.transform_size(Size::from(frame))
}

fn read(gles: &mut GlesRenderer, texture: &mut GlesTexture) -> Vec<u8> {
    let size = smithay::backend::renderer::Texture::size(texture);
    let framebuffer = gles.bind(texture).unwrap();
    let mapping = gles.copy_framebuffer(&framebuffer, Rectangle::from_size(size), Fourcc::Abgr8888).unwrap();
    gles.map_texture(&mapping).unwrap().to_vec()
}

impl Screen {
    /// Adds an output of this size in device pixels to a stage.
    pub fn new(
        stage: &mut Stage,
        output: u32,
        (size, scale, transform): ((i32, i32), f64, Transform),
        buffers: usize,
    ) -> Self {
        let output = OutputId::new(output).unwrap();
        let root = stage.scene.set_output(output, size, scale, Color::from_argb(0xff3d_3846));
        let mode = mode(size, transform);
        let mut buffer = || (stage.renderer.gles().create_buffer(Fourcc::Abgr8888, mode).unwrap(), 0);
        let buffers = (0..buffers).map(|_| buffer()).collect();
        let tracker = OutputDamageTracker::new((mode.w, mode.h), 1., transform);
        Self { output, root, transform, tracker, buffers, frames: 0, shown: 0 }
    }

    /// Draws into one of the buffers what it lacks. Says how many pixels that was.
    pub fn draw(&mut self, stage: &mut Stage, buffer: usize) -> u64 {
        let frame = stage.scene.sample(self.output, stage.now).unwrap();
        let elements = stage.renderer.elements(&frame).unwrap();
        let clear = Renderer::clear_color(&frame);
        let (texture, holds) = &mut self.buffers[buffer];
        let age = if *holds == 0 { 0 } else { self.frames + 1 - *holds };
        let gles = stage.renderer.gles();
        let mut framebuffer = gles.bind(texture).unwrap();
        let drawn = self.tracker.render_output(gles, &mut framebuffer, age as usize, &elements, clear).unwrap();
        let Some(damage) = drawn.damage else { return 0 };
        self.frames += 1;
        (*holds, self.shown) = (self.frames, buffer);
        damage.iter().map(|r| r.size.w as u64 * r.size.h as u64).sum()
    }

    /// What is on the display, and what should be, where they are not the same.
    ///
    /// A blur is in a texture that can be larger than it. How large depends on what was drawn before, and with it the last
    /// bits of where it is read. So one level is the same there.
    pub fn compare(&mut self, stage: &mut Stage) -> Option<Wrong> {
        let frame = stage.scene.sample(self.output, stage.now).unwrap();
        let shown = read(stage.renderer.gles(), &mut self.buffers[self.shown].0);
        let truth = stage.truth(&frame, self.transform);
        let places = frame.quads.iter().map(|quad| {
            let Rect { x, y, width, height } = quad.rect;
            let (left, top) = (x.floor() as i32, y.floor() as i32);
            let size = ((x + width).ceil() as i32 - left, (y + height).ceil() as i32 - top);
            let rect = Rectangle::<i32, Physical>::new((left, top).into(), size.into());
            // Smithay's damage tracker draws with the inverse of the output's transform.
            (self.transform.invert().transform_rect_in(rect, &frame.size.into()), &quad.paint)
        });
        let places: Vec<_> = places.collect();
        let width = mode(frame.size, self.transform).w;
        let (a, b) = (shown.as_chunks::<4>().0, truth.as_chunks::<4>().0);
        let i = a.iter().zip(b).zip(0..).position(|((a, b), i)| {
            let here = |rect: &Rectangle<i32, Physical>| rect.contains((i % width, i / width));
            let blurred = || places.iter().any(|(rect, paint)| matches!(paint, Paint::Material { .. }) && here(rect));
            a != b && !(a.iter().zip(b).all(|(a, b)| a.abs_diff(*b) <= 1) && blurred())
        })?;
        let (x, y) = (i as i32 % width, i as i32 / width);
        let there = places.iter().filter(|(rect, _)| rect.contains((x, y))).map(|(_, paint)| *paint);
        let there: Vec<_> = there.collect();
        let (is, should) = (&shown[i * 4..][..4], &truth[i * 4..][..4]);
        let what = format!("{is:?} and not {should:?} at {x},{y} of the buffer, where there is {there:?}");
        Some(Wrong { what, shown, truth })
    }

    pub fn mode(&self, stage: &Stage) -> (u32, u32) {
        let size = mode(stage.scene.sample(self.output, stage.now).unwrap().size, self.transform);
        (size.w as u32, size.h as u32)
    }
}

/// Draws each frame as if it were the first, and all of it, also what is hidden.
pub struct Truth {
    pub renderer: Renderer,
}

impl Truth {
    pub fn new() -> Self {
        Self { renderer: Renderer::software().unwrap() }
    }

    pub fn draw(&mut self, frame: &Frame, transform: Transform) -> Vec<u8> {
        // An empty frame makes it forget what it drew before.
        self.renderer.elements(&Frame { quads: Vec::new(), groups: Vec::new(), ..frame.clone() }).unwrap();
        self.renderer.trim(frame.time + std::time::Duration::from_secs(60), std::time::Duration::ZERO).unwrap();
        let elements: Vec<_> = self.renderer.elements(frame).unwrap().into_iter().map(Unhidden).collect();
        let mode = mode(frame.size, transform);
        let mut tracker = OutputDamageTracker::new((mode.w, mode.h), 1., transform);
        let gles = self.renderer.gles();
        let mut texture = gles.create_buffer(Fourcc::Abgr8888, mode).unwrap();
        let mut framebuffer = gles.bind(&mut texture).unwrap();
        tracker.render_output(gles, &mut framebuffer, 0, &elements, Renderer::clear_color(frame)).unwrap();
        drop(framebuffer);
        read(gles, &mut texture)
    }
}

/// An element that does not say what it hides.
struct Unhidden(Element);

impl Smithay for Unhidden {
    fn id(&self) -> &Id {
        self.0.id()
    }

    fn current_commit(&self) -> CommitCounter {
        self.0.current_commit()
    }

    fn src(&self) -> Rectangle<f64, Buffer> {
        self.0.src()
    }

    fn transform(&self) -> Transform {
        self.0.transform()
    }

    fn geometry(&self, scale: Scale<f64>) -> Rectangle<i32, Physical> {
        self.0.geometry(scale)
    }

    fn damage_since(&self, scale: Scale<f64>, commit: Option<CommitCounter>) -> DamageSet<i32, Physical> {
        self.0.damage_since(scale, commit)
    }

    fn opaque_regions(&self, _: Scale<f64>) -> OpaqueRegions<i32, Physical> {
        OpaqueRegions::default()
    }

    fn alpha(&self) -> f32 {
        self.0.alpha()
    }

    fn kind(&self) -> Kind {
        self.0.kind()
    }

    fn is_framebuffer_effect(&self) -> bool {
        self.0.is_framebuffer_effect()
    }

    fn framebuffer_capture_region(&self, scale: Scale<f64>) -> Rectangle<i32, Physical> {
        self.0.framebuffer_capture_region(scale)
    }
}

impl RenderElement<GlesRenderer> for Unhidden {
    fn draw(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        src: Rectangle<f64, Buffer>,
        dst: Rectangle<i32, Physical>,
        damage: &[Rectangle<i32, Physical>],
        opaque: &[Rectangle<i32, Physical>],
        cache: Option<&UserDataMap>,
    ) -> Result<(), GlesError> {
        self.0.draw(frame, src, dst, damage, opaque, cache)
    }

    fn capture_framebuffer(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        src: Rectangle<f64, Buffer>,
        dst: Rectangle<i32, Physical>,
        cache: &UserDataMap,
    ) -> Result<(), GlesError> {
        self.0.capture_framebuffer(frame, src, dst, cache)
    }
}
