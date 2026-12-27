use std::{cell::RefCell, rc::Rc};

use dwerg_scene::{Color, NodeId, Paint, Quad, Shadow};
use smithay::{
    backend::renderer::{
        Color32F, Frame as _, FrameContext as _, Texture as _,
        element::{Id, Kind, RenderElement, UnderlyingStorage},
        gles::{GlesError, GlesFrame, GlesPixelProgram, GlesRenderer, GlesTexProgram, GlesTexture, Uniform, ffi},
        utils::{CommitCounter, DamageSet, DamageSnapshot, OpaqueRegions},
    },
    utils::{Buffer, Physical, Rectangle, Scale, Transform, user_data::UserDataMap},
};

use crate::{
    Picture,
    blur::{Blurred, Plan},
    picture::{self, Map},
    pool::{Format, Lease},
    shape::{Round, Shape, to_framebuffer},
    tools::Tools,
};

/// One quad of a frame or a group of them, as Smithay's damage tracker and `DrmCompositor` take it. Positions are in
/// device pixels already, so the scale Smithay passes in is not used.
#[derive(Debug)]
pub struct Element {
    pub(crate) id: Id,
    pub(crate) node: NodeId,
    pub(crate) damage: DamageSnapshot<i32, Physical>,
    pub(crate) look: Look,
    pub(crate) tools: Rc<Tools>,
    /// What it drew for itself and keeps from frame to frame.
    pub(crate) made: Rc<RefCell<Made>>,
    pub(crate) behind: Behind,
}

/// What a blur sees.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Behind {
    /// The colour where nothing is.
    pub(crate) clear: Color,
    /// Everything it reads from, and what that reads from.
    pub(crate) seen: Vec<Key>,
}

/// Tells whether an element is different from the one of another frame.
pub(crate) type Key = (Id, CommitCounter, Rectangle<i32, Physical>);

#[derive(Debug, Default)]
pub(crate) struct Made {
    backdrop: Option<Backdrop>,
    layer: Option<Layer>,
}

/// What is behind a material, blurred.
#[derive(Debug)]
struct Backdrop {
    blurred: Blurred,
    /// From pixels of the output to the texture.
    matrix: [f64; 4],
    shift: [f64; 2],
    /// Everything it was made from.
    from: (Behind, Rectangle<i32, Physical>, Plan, [f64; 4]),
}

/// A group drawn as one picture.
#[derive(Debug)]
struct Layer {
    lease: Lease,
    children: Vec<Key>,
}

/// Everything about an element but which one it is.
#[derive(Debug)]
pub(crate) struct Look {
    pub(crate) shape: Shape,
    pub(crate) opacity: f32,
    pub(crate) what: What,
    opaque: Vec<Rectangle<i32, Physical>>,
    /// The pixels that are drawn, when it is not all of them.
    region: Option<Vec<Rectangle<i32, Physical>>>,
}

#[derive(Debug)]
pub(crate) enum What {
    Fill(Color),
    Pq {
        texture: GlesTexture,
        white_nits: f32,
        program: Rc<GlesTexProgram>,
    },
    Shadow {
        caster: Round,
        sigma: f64,
        color: Color,
    },
    Material {
        color: Color,
        plan: Plan,
        brightness: f32,
        blurred: f32,
        light: f32,
    },
    Picture {
        picture: Picture,
        source: Rectangle<f64, Buffer>,
        map: Map,
        light: f32,
        second: Option<Second>,
    },
    /// The one in front first.
    Group(Vec<Element>),
}

/// Another version of a picture that shows with it.
#[derive(Debug)]
pub(crate) enum Second {
    /// The mipmaps of a picture that is shown small.
    Small { texture: GlesTexture, share: f32 },
    /// The blurred copy of a wallpaper.
    Blurred { copy: Rc<Blurred>, light: f32, share: f32 },
}

impl Look {
    pub(crate) fn pq(size: (i32, i32), texture: GlesTexture, white_nits: f32, program: Rc<GlesTexProgram>) -> Self {
        let whole = Rectangle::from_size(size.into());
        let what = What::Pq { texture, white_nits, program };
        Self { shape: Shape::pixels(whole), opacity: 1., what, opaque: vec![whole], region: None }
    }

    /// None for something that cannot be seen.
    pub(crate) fn new(quad: &Quad, picture: Option<&Picture>) -> Option<Self> {
        let shape = Shape::new(quad);
        let (shape, what) = match quad.paint {
            Paint::Shadow(shadow) => around(quad, shadow)?,
            Paint::Hairline(color, width) => (shape?.line(width), What::Fill(color)),
            Paint::Color(color) => (shape?, What::Fill(color)),
            Paint::Material { color, blur, blurred } => {
                let (plan, brightness) = (Plan::new(blur.radius), blur.brightness);
                (shape?, What::Material { color, plan, brightness, blurred, light: 1. - quad.shade })
            }
            Paint::Picture { source, .. } | Paint::Wallpaper { source, .. } => {
                let (picture, shape) = (picture?.clone(), shape?);
                if source.width <= 0. || source.height <= 0. {
                    return None;
                }
                let map = Map::new(&picture, source, &shape.own);
                let source = picture::buffer_rect(source, &picture);
                (shape, What::Picture { picture, source, map, light: 1. - quad.shade, second: None })
            }
        };
        let what = match what {
            What::Fill(color) => What::Fill(darker(color, quad.shade)),
            What::Shadow { caster, sigma, color } => What::Shadow { caster, sigma, color: darker(color, quad.shade) },
            other => other,
        };
        let region = quad.region.as_ref().map(|region| shape.parts(region));
        let opaque = match (&what, quad.opacity >= 1. && region.is_none()) {
            (What::Fill(color), true) if color.a >= 1. => shape.inside(),
            (What::Picture { picture, map, .. }, true) => match quad.paint {
                Paint::Picture { source, .. } | Paint::Wallpaper { source, .. } => {
                    picture::opaque(picture, source, &shape.own, map.reach(), shape.inside())
                }
                _ => Vec::new(),
            },
            _ => Vec::new(),
        };
        Some(Self { shape, opacity: quad.opacity, what, opaque, region })
    }

    /// Several elements as one, or none when they are nowhere on the output.
    pub(crate) fn group(children: Vec<Element>, opacity: f32, output: (i32, i32)) -> Option<Self> {
        let all = children.iter().map(|child| child.look.shape.geometry).reduce(Rectangle::merge)?;
        let shape = Shape::pixels(all.intersection(Rectangle::from_size(output.into()))?);
        Some(Self { shape, opacity, what: What::Group(children), opaque: Vec::new(), region: None })
    }

    /// What it hides, in pixels of the output.
    pub(crate) fn hides(&self) -> impl Iterator<Item = Rectangle<i32, Physical>> {
        self.opaque.iter().map(|r| Rectangle::new(r.loc + self.shape.geometry.loc, r.size))
    }

    /// Has what is behind this rectangle drawn, though it hides it.
    pub(crate) fn uncover(&mut self, rect: Rectangle<i32, Physical>) {
        let rect = Rectangle::new(rect.loc - self.shape.geometry.loc, rect.size);
        self.opaque = Rectangle::subtract_rects_many(self.opaque.drain(..), [rect]);
    }

    /// What a blur in it reads, in pixels of the output.
    pub(crate) fn reads(&self) -> Option<Rectangle<i32, Physical>> {
        match &self.what {
            What::Material { plan, .. } => Some(plan.reads(self.shape.geometry)),
            What::Group(children) => children.iter().filter_map(|child| child.look.reads()).reduce(Rectangle::merge),
            _ => None,
        }
    }
}

fn around(quad: &Quad, shadow: Shadow) -> Option<(Shape, What)> {
    let Shadow { offset, blur, spread, color } = shadow;
    let sigma = blur / 2.;
    let caster = Round::new(quad.rect, quad.radius).grown(spread).moved(0., offset);
    if caster.sides[2] <= caster.sides[0] || caster.sides[3] <= caster.sides[1] {
        return None;
    }
    let [left, top, right, bottom] = caster.sides;
    let reach = shadow.reach();
    let outer = Round::plain([left - reach, top - reach, right + reach, bottom + reach]);
    let shape = Shape::around(quad, &outer)?;
    let (x, y) = (f64::from(shape.geometry.loc.x), f64::from(shape.geometry.loc.y));
    Some((shape, What::Shadow { caster: caster.moved(-x, -y), sigma, color }))
}

fn darker(color: Color, shade: f32) -> Color {
    let light = 1. - shade;
    Color { r: color.r * light, g: color.g * light, b: color.b * light, a: color.a }
}

/// With the colour multiplied by its alpha, as everything is blended.
pub(crate) fn blended(Color { r, g, b, a }: Color) -> (f32, f32, f32, f32) {
    (r * a, g * a, b * a, a)
}

fn four(v: [f64; 4]) -> (f32, f32, f32, f32) {
    (v[0] as f32, v[1] as f32, v[2] as f32, v[3] as f32)
}

impl smithay::backend::renderer::element::Element for Element {
    fn id(&self) -> &Id {
        &self.id
    }

    fn current_commit(&self) -> CommitCounter {
        self.damage.current_commit()
    }

    fn src(&self) -> Rectangle<f64, Buffer> {
        match &self.look.what {
            What::Picture { source, .. } => *source,
            What::Pq { texture, .. } => Rectangle::from_size(texture.size().to_f64()),
            _ => Rectangle::from_size((1., 1.).into()),
        }
    }

    fn transform(&self) -> Transform {
        match &self.look.what {
            What::Picture { picture, .. } => picture.transform,
            _ => Transform::Normal,
        }
    }

    fn geometry(&self, _: Scale<f64>) -> Rectangle<i32, Physical> {
        self.look.shape.geometry
    }

    fn damage_since(&self, _: Scale<f64>, commit: Option<CommitCounter>) -> DamageSet<i32, Physical> {
        let whole = || DamageSet::from_slice(&[Rectangle::from_size(self.look.shape.geometry.size)]);
        self.damage.damage_since(commit).unwrap_or_else(whole)
    }

    fn opaque_regions(&self, _: Scale<f64>) -> OpaqueRegions<i32, Physical> {
        OpaqueRegions::from_slice(&self.look.opaque)
    }

    fn alpha(&self) -> f32 {
        self.look.opacity
    }

    fn kind(&self) -> Kind {
        Kind::Unspecified
    }

    fn is_framebuffer_effect(&self) -> bool {
        self.look.reads().is_some()
    }

    fn framebuffer_capture_region(&self, _: Scale<f64>) -> Rectangle<i32, Physical> {
        let geometry = self.look.shape.geometry;
        self.look.reads().map_or(geometry, |reads| reads.merge(geometry))
    }
}

impl RenderElement<GlesRenderer> for Element {
    fn draw(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        src: Rectangle<f64, Buffer>,
        dst: Rectangle<i32, Physical>,
        damage: &[Rectangle<i32, Physical>],
        opaque: &[Rectangle<i32, Physical>],
        _: Option<&UserDataMap>,
    ) -> Result<(), GlesError> {
        let Look { shape, opacity, what, region, .. } = &self.look;
        let parts: Vec<_>;
        let damage = match region {
            None => damage,
            Some(region) => {
                parts = region.iter().flat_map(|part| damage.iter().filter_map(|d| d.intersection(*part))).collect();
                &parts
            }
        };
        match what {
            What::Fill(color) if shape.is_plain() => {
                self.tools.counts.drew(damage);
                let (r, g, b, a) = blended(*color);
                let color = Color32F::new(r * opacity, g * opacity, b * opacity, a * opacity);
                frame.draw_solid(dst, damage, color)
            }
            What::Fill(color) => {
                let damage = Shape::hollow(&shape.inner, damage);
                let more = [Uniform::new("color", blended(*color))];
                self.shade(frame, &self.tools.fill, dst, &damage, more)
            }
            What::Shadow { caster, sigma, color } => {
                let damage = Shape::hollow(&shape.own, damage);
                let more = [
                    Uniform::new("color", blended(*color)),
                    Uniform::new("caster", four(caster.sides)),
                    Uniform::new("caster_radius", four(caster.radius)),
                    Uniform::new("sigma", *sigma as f32),
                    Uniform::new("soft", if *sigma > 0. { 1_f32 } else { 0. }),
                ];
                self.shade(frame, &self.tools.shadow, dst, &damage, more)
            }
            What::Material { color, brightness, blurred, light, .. } => {
                let made = self.made.borrow();
                let Some(Backdrop { blurred: texture, matrix: [a, b, c, d], shift, .. }) = &made.backdrop else {
                    return Ok(());
                };
                let from = shape.geometry.loc.to_f64();
                let shift = (a * from.x + b * from.y + shift[0], c * from.x + d * from.y + shift[1]);
                let more = [
                    Uniform::new("color", blended(*color)),
                    Uniform::new("light", *light),
                    Uniform::new("behind", 1),
                    Uniform::new("brightness", *brightness),
                    Uniform::new("blurred", *blurred),
                    Uniform::new("map", four([*a, *b, *c, *d])),
                    Uniform::new("map_shift", (shift.0 as f32, shift.1 as f32)),
                    Uniform::new("limits", four(texture.piece().1)),
                ];
                let second = Some((texture.lease.texture(), self.tools.blur.linear));
                with_second(frame, second, |frame| self.shade(frame, &self.tools.material, dst, damage, more))
            }
            What::Pq { texture, white_nits, program } => {
                self.tools.counts.drew(damage);
                let uniforms =
                    [Uniform::new("white_nits", *white_nits), Uniform::new("code_step", display_step(frame)?)];
                frame.render_texture_from_to(
                    texture,
                    src,
                    dst,
                    damage,
                    opaque,
                    Transform::Normal,
                    1.,
                    Some(program),
                    &uniforms,
                )
            }
            What::Picture { picture, map, light, second, .. } => {
                self.tools.counts.drew(damage);
                let (texture, transform) = (&picture.texture, picture.transform);
                let plain = shape.is_plain() && shape.is_whole() && *light == 1. && map.is_exact();
                if plain && second.is_none() {
                    return frame.render_texture_from_to(
                        texture,
                        src,
                        dst,
                        damage,
                        opaque,
                        transform,
                        *opacity,
                        None,
                        &[],
                    );
                }
                let mut uniforms = shape.uniforms(frame, dst);
                uniforms.extend(map.uniforms());
                uniforms.push(Uniform::new("light", *light));
                uniforms.extend(second.as_ref().map_or_else(no_second, |second| second.uniforms(map, &shape.own)));
                let step = match second {
                    Some(Second::Blurred { share, .. }) if *share > 0. => *share * display_step(frame)?,
                    _ => 0.,
                };
                uniforms.push(Uniform::new("blurred_step", step));
                let second = second.as_ref().map(|second| match second {
                    Second::Small { texture, .. } => (texture, self.tools.blur.trilinear),
                    Second::Blurred { copy, .. } => (copy.lease.texture(), self.tools.blur.linear),
                });
                let program = Some(&self.tools.picture);
                with_second(frame, second, |frame| {
                    frame.render_texture_from_to(
                        texture, src, dst, damage, opaque, transform, *opacity, program, &uniforms,
                    )
                })
            }
            What::Group(children) => {
                let size = shape.geometry.size;
                let mut made = self.made.borrow_mut();
                let layer = self.layer(frame, &mut made.layer, children)?;
                self.tools.counts.drew(damage);
                let source = Rectangle::from_size((f64::from(size.w), f64::from(size.h)).into());
                let (texture, turned) = (layer.lease.texture(), Transform::Normal);
                frame.render_texture_from_to(texture, source, dst, damage, &[], turned, *opacity, None, &[])
            }
        }
    }

    fn capture_framebuffer(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        _: Rectangle<f64, Buffer>,
        _: Rectangle<i32, Physical>,
        _: &UserDataMap,
    ) -> Result<(), GlesError> {
        self.capture(frame).map(|_| ())
    }

    fn underlying_storage(&self, _: &mut GlesRenderer) -> Option<UnderlyingStorage<'_>> {
        let What::Picture { picture, light, second, .. } = &self.look.what else { return None };
        let shape = &self.look.shape;
        let whole =
            shape.is_plain() && shape.is_whole() && *light == 1. && !matches!(second, Some(Second::Blurred { .. }));
        let client = || picture.buffer.as_ref().map(UnderlyingStorage::Wayland);
        picture.memory.as_ref().map(UnderlyingStorage::Memory).or_else(client).filter(|_| whole)
    }
}

impl Element {
    /// The node it comes from.
    pub fn node(&self) -> NodeId {
        self.node
    }

    /// Whether it is a client's surface with nothing to see in it, which an overlay that hides itself leaves behind.
    pub fn is_blank(&self) -> bool {
        matches!(&self.look.what, What::Picture { picture, .. } if picture.blank)
    }

    /// Draws it at another place, as far as it is inside of these rectangles.
    pub fn draw_within(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        to: Rectangle<i32, Physical>,
        inside: &[Rectangle<i32, Physical>],
    ) -> Result<(), GlesError> {
        let own = |r: &Rectangle<i32, Physical>| {
            let seen = r.intersection(to)?;
            Some(Rectangle::new(seen.loc - to.loc, seen.size))
        };
        let damage: Vec<_> = inside.iter().filter_map(own).collect();
        if damage.is_empty() {
            return Ok(());
        }
        self.draw(frame, smithay::backend::renderer::element::Element::src(self), to, &damage, &[], None)
    }

    pub(crate) fn key(&self) -> Key {
        (self.id.clone(), self.damage.current_commit(), self.look.shape.geometry)
    }

    /// Blurs what is drawn so far for each material in it, unless that is still what it was. Says whether it did.
    fn capture(&self, frame: &mut GlesFrame<'_, '_>) -> Result<bool, GlesError> {
        let plan = match &self.look.what {
            What::Material { plan, .. } => *plan,
            What::Group(children) => {
                let mut different = false;
                for child in children {
                    different |= child.capture(frame)?;
                }
                if different {
                    self.made.borrow_mut().layer = None;
                }
                return Ok(different);
            }
            _ => return Ok(false),
        };
        let output = Rectangle::from_size(frame.output_size());
        let Some(reads) = plan.reads(self.look.shape.geometry).intersection(output) else { return Ok(false) };
        let (turn, shift) = to_framebuffer(frame);
        let from = (self.behind.clone(), reads, plan, turn);
        let mut made = self.made.borrow_mut();
        if made.backdrop.as_ref().is_some_and(|backdrop| backdrop.from == from) {
            return Ok(false);
        }
        // Its own texture goes back first, so that the new one can be the same.
        made.backdrop = None;
        let [a, b, c, d] = turn;
        let at = |x: i32, y: i32| {
            let (x, y) = (f64::from(x), f64::from(y));
            (a * x + b * y + shift[0], c * x + d * y + shift[1])
        };
        let (one, other) = (at(reads.loc.x, reads.loc.y), at(reads.loc.x + reads.size.w, reads.loc.y + reads.size.h));
        let (left, top) = (one.0.min(other.0), one.1.min(other.1));
        let (w, h) = ((one.0 - other.0).abs(), (one.1 - other.1).abs());
        let piece = Rectangle::new((left as i32, top as i32).into(), (w as i32, h as i32).into());
        let blurred = self.tools.blur.behind(frame, piece, plan)?;
        let (share, _) = blurred.piece();
        let (x, y) = (share.0 / w, share.1 / h);
        let matrix = [a * x, b * x, c * y, d * y];
        let shift = [(shift[0] - left) * x, (shift[1] - top) * y];
        made.backdrop = Some(Backdrop { blurred, matrix, shift, from });
        Ok(true)
    }

    /// The children as one picture, drawn again when one of them is different.
    fn layer<'a>(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        layer: &'a mut Option<Layer>,
        children: &[Element],
    ) -> Result<&'a Layer, GlesError> {
        let geometry = self.look.shape.geometry;
        let keys: Vec<Key> = children.iter().map(Element::key).chain([self.key_of_place()]).collect();
        let layer = match layer.take() {
            Some(same) if same.children == keys => layer.insert(same),
            old => {
                drop(old);
                let mut guard = frame.renderer();
                let gles = guard.as_mut();
                let lease = self.tools.pool.take(gles, Format::Alpha, (geometry.size.w, geometry.size.h))?;
                self.tools.paint(gles, lease.texture(), (geometry.size.w, geometry.size.h), |inner, whole| {
                    for child in children.iter().rev() {
                        let mut to = child.look.shape.geometry;
                        to.loc -= geometry.loc;
                        child.draw_within(inner, to, &[whole])?;
                    }
                    Ok(())
                })?;
                layer.insert(Layer { lease, children: keys })
            }
        };
        Ok(layer)
    }

    /// Where a layer is cut off is a part of what it shows.
    fn key_of_place(&self) -> Key {
        (self.id.clone(), CommitCounter::default(), self.look.shape.geometry)
    }

    fn shade(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        program: &GlesPixelProgram,
        dst: Rectangle<i32, Physical>,
        damage: &[Rectangle<i32, Physical>],
        more: impl IntoIterator<Item = Uniform<'static>>,
    ) -> Result<(), GlesError> {
        if damage.is_empty() {
            return Ok(());
        }
        self.tools.counts.drew(damage);
        let mut uniforms = self.look.shape.uniforms(frame, dst);
        uniforms.extend(more);
        let size = (dst.size.w, dst.size.h).into();
        let src = Rectangle::from_size((1., 1.).into());
        frame.render_pixel_shader_to(program, src, dst, size, Some(damage), self.look.opacity, &uniforms)
    }
}

impl Second {
    fn uniforms(&self, map: &Map, to: &Round) -> [Uniform<'static>; 7] {
        let (matrix, shift, limits, light, share) = match self {
            // The same point of the texture, at another size.
            Self::Small { share, .. } => (map.matrix, map.shift, map.limits(), 1., *share),
            Self::Blurred { copy, light, share } => {
                let [left, top, right, bottom] = to.sides;
                let ((w, h), limits) = copy.piece();
                let (x, y) = (w / (right - left), h / (bottom - top));
                ([x, 0., 0., y], [-left * x, -top * y], limits, *light, *share)
            }
        };
        second(matrix, shift, limits, light, share)
    }
}

fn second(matrix: [f64; 4], shift: [f64; 2], limits: [f64; 4], light: f32, share: f32) -> [Uniform<'static>; 7] {
    [
        // Never the unit of the picture itself: GL refuses two kinds of sampler on one unit, used or not.
        Uniform::new("second", 1),
        Uniform::new("second_map", four(matrix)),
        Uniform::new("second_shift", (shift[0] as f32, shift[1] as f32)),
        Uniform::new("second_limits", four(limits)),
        Uniform::new("second_light", light),
        Uniform::new("second_share", share),
        Uniform::new(
            "which",
            if share <= 0. {
                0_f32
            } else if share < 1. {
                1.
            } else {
                2.
            },
        ),
    ]
}

fn no_second() -> [Uniform<'static>; 7] {
    second([0.; 4], [0.; 2], [0.; 4], 0., 0.)
}

/// The framebuffer being drawn into can have a different depth from the texture of the blur.
fn display_step(frame: &mut GlesFrame<'_, '_>) -> Result<f32, GlesError> {
    frame.with_context(|gl| {
        let mut bits = 0;
        // SAFETY: the target is bound for the frame. RED_BITS writes one integer.
        unsafe { gl.GetIntegerv(ffi::RED_BITS, &mut bits) };
        if bits == 10 { 1. / 1023. } else { 1. / 255. }
    })
}

/// Has a texture on the second unit during a draw.
fn with_second(
    frame: &mut GlesFrame<'_, '_>,
    second: Option<(&GlesTexture, u32)>,
    draw: impl FnOnce(&mut GlesFrame<'_, '_>) -> Result<(), GlesError>,
) -> Result<(), GlesError> {
    let bind = |frame: &mut GlesFrame<'_, '_>, texture: u32, sampler: u32| {
        // SAFETY: the context is current during a frame, and both are alive or 0.
        frame.with_context(|gl| unsafe {
            gl.ActiveTexture(ffi::TEXTURE1);
            gl.BindTexture(ffi::TEXTURE_2D, texture);
            gl.BindSampler(1, sampler);
            gl.ActiveTexture(ffi::TEXTURE0);
        })
    };
    let Some((texture, sampler)) = second else { return draw(frame) };
    bind(frame, texture.tex_id(), sampler)?;
    let drawn = draw(frame);
    bind(frame, 0, 0)?;
    drawn
}

/// Draws all of a texture into `to`, its first row on top, whatever Smithay knows about how it is turned.
pub(crate) fn copy(
    frame: &mut GlesFrame<'_, '_>,
    tools: &Tools,
    texture: &GlesTexture,
    to: Rectangle<i32, Physical>,
) -> Result<(), GlesError> {
    let shape = Shape::pixels(to);
    let map = Map::copy(texture, &shape.own);
    let mut uniforms = shape.uniforms(frame, to);
    uniforms.extend(map.uniforms());
    uniforms.push(Uniform::new("light", 1.));
    uniforms.extend(no_second());
    uniforms.push(Uniform::new("blurred_step", 0_f32));
    let whole = [Rectangle::from_size(to.size)];
    tools.counts.drew(&whole);
    let source = Rectangle::from_size(texture.size().to_f64());
    let program = Some(&tools.picture);
    frame.render_texture_from_to(texture, source, to, &whole, &[], Transform::Normal, 1., program, &uniforms)
}
