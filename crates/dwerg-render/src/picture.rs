use dwerg_scene::Rect;
use smithay::{
    backend::renderer::{
        ContextId, Texture as _,
        element::memory::MemoryBuffer,
        gles::{GlesTexture, Uniform},
        utils::{Buffer, CommitCounter, DamageBag},
    },
    utils::{Buffer as Pixels, Logical, Physical, Rectangle, Size, Transform},
};

use crate::{
    shape::Round,
    small::{self, Small},
};

/// What a [`ContentId`](crate::ContentId) looks like at the moment.
#[derive(Clone, Debug)]
pub struct Picture {
    /// The pixels.
    pub texture: GlesTexture,
    /// Whose texture that is, from [`Renderer::context`](crate::Renderer::context). No other renderer can draw it.
    pub context: ContextId<GlesTexture>,
    /// Its size in logical pixels, which is what a quad's source counts in.
    pub size: Size<i32, Logical>,
    /// How the pixels are turned.
    pub transform: Transform,
    /// Where it hides what is behind it, in the same pixels as `size`. A client says that in those of its surface, which
    /// [`Picture::regions`] turns into these.
    pub opaque: Vec<Rectangle<f64, Logical>>,
    /// The client's buffer, which is what a display's plane can show without drawing.
    pub buffer: Option<Buffer>,
    /// The pixels as they are in memory, from which the cursor plane gets the pointer without the GPU.
    pub memory: Option<MemoryBuffer>,
    /// Whether nothing can be seen in it: one pixel that is transparent.
    pub blank: bool,
}

impl Picture {
    /// Regions of a surface of the size `shown`, which shows the piece `source` of its picture, as regions of the picture.
    pub fn regions(
        regions: &[Rectangle<i32, Logical>],
        source: Rectangle<f64, Logical>,
        shown: Size<i32, Logical>,
    ) -> Vec<Rectangle<f64, Logical>> {
        let scale = (source.size.w / f64::from(shown.w.max(1)), source.size.h / f64::from(shown.h.max(1)));
        let regions = regions.iter().map(|region| {
            let region = region.to_f64().upscale(scale);
            Rectangle::new(source.loc + region.loc, region.size)
        });
        regions.collect()
    }
}

/// A picture the renderer keeps.
#[derive(Debug)]
pub(crate) struct Kept {
    pub(crate) picture: Picture,
    damage: DamageBag<i32, Pixels>,
    /// Once it was shown small, and for a while after.
    pub(crate) small: Option<Small>,
}

impl Kept {
    pub(crate) fn new(picture: Picture) -> Self {
        Self { picture, damage: DamageBag::default(), small: None }
    }

    /// New pixels: where they are different, or everywhere.
    pub(crate) fn update(&mut self, picture: Picture, damage: Option<&[Rectangle<i32, Pixels>]>) {
        let old = &self.picture;
        let read = |picture: &Picture| {
            let texture = &picture.texture;
            (texture.size(), texture.format(), texture.is_y_inverted(), picture.size, picture.transform, picture.blank)
        };
        let same = read(old) == read(&picture) && old.opaque == picture.opaque;
        self.picture = picture;
        match damage {
            Some(damage) if same => self.damage.add(damage.iter().copied()),
            _ => self.damage.reset(),
        }
    }

    pub(crate) fn forget(&mut self) {
        self.damage.reset();
        self.small = None;
    }

    pub(crate) fn commit(&self) -> CommitCounter {
        self.damage.current_commit()
    }

    /// What is different since then, or none for everything.
    pub(crate) fn since(&self, commit: CommitCounter) -> Option<Vec<Rectangle<i32, Pixels>>> {
        Some(self.damage.damage_since(Some(commit))?.into_iter().collect())
    }
}

/// How a rectangle on the screen takes its pixels from a texture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Map {
    /// From a point of the element to one of the texture, which goes from 0 to 1: a matrix by rows and a shift.
    pub(crate) matrix: [f64; 4],
    pub(crate) shift: [f64; 2],
    /// The piece of the texture that is shown: left, top, right, bottom.
    piece: [f64; 4],
    /// The texture's size.
    size: (f64, f64),
}

impl Map {
    /// Puts the piece `source` of a picture into the sides of `to`.
    pub(crate) fn new(picture: &Picture, source: Rect, to: &Round) -> Self {
        let buffer = picture.texture.size().to_f64();
        let turned = picture.transform.invert().transform_size(buffer);
        let logical = picture.size.to_f64();
        let (x, y) = (turned.w / logical.w.max(1.), turned.h / logical.h.max(1.));
        let flipped = picture.texture.is_y_inverted();
        let at = |u: f64, v: f64| {
            let point = ((source.x + source.width * u) * x, (source.y + source.height * v) * y);
            let point = to_buffer(picture.transform, Rectangle::new(point.into(), Size::default()), turned).loc;
            let y = point.y / buffer.h;
            (point.x / buffer.w, if flipped { 1. - y } else { y })
        };
        let [left, top, right, bottom] = to.sides;
        let (origin, across, down) = (at(0., 0.), at(1., 0.), at(0., 1.));
        let far = at(1., 1.);
        let (width, height) = (right - left, bottom - top);
        let matrix = [
            (across.0 - origin.0) / width,
            (down.0 - origin.0) / height,
            (across.1 - origin.1) / width,
            (down.1 - origin.1) / height,
        ];
        let shift = [origin.0 - matrix[0] * left - matrix[1] * top, origin.1 - matrix[2] * left - matrix[3] * top];
        let piece = [origin.0.min(far.0), origin.1.min(far.1), origin.0.max(far.0), origin.1.max(far.1)];
        Self { matrix, shift, piece, size: (buffer.w, buffer.h) }
    }

    /// All of a texture, its rows as they are in memory.
    pub(crate) fn copy(texture: &GlesTexture, to: &Round) -> Self {
        let size = texture.size().to_f64();
        let [left, top, right, bottom] = to.sides;
        let (x, y) = (1. / (right - left), 1. / (bottom - top));
        Self { matrix: [x, 0., 0., y], shift: [-left * x, -top * y], piece: [0., 0., 1., 1.], size: (size.w, size.h) }
    }

    pub(crate) fn uniforms(&self) -> [Uniform<'static>; 3] {
        let four = |[a, b, c, d]: [f64; 4]| (a as f32, b as f32, c as f32, d as f32);
        [
            Uniform::new("map", four(self.matrix)),
            Uniform::new("map_shift", (self.shift[0] as f32, self.shift[1] as f32)),
            Uniform::new("limits", four(self.limits())),
        ]
    }

    /// Texels in a pixel of the screen, along its two axes.
    fn along(&self) -> (f64, f64) {
        let [a, b, c, d] = self.matrix;
        let (w, h) = self.size;
        ((a * w).hypot(c * h), (b * w).hypot(d * h))
    }

    /// The same along the axis with more of them, by which the driver chooses the mipmap for both.
    pub(crate) fn texels(&self) -> f64 {
        let (x, y) = self.along();
        x.max(y)
    }

    /// Whether each pixel of the screen is one of the texture.
    pub(crate) fn is_exact(&self) -> bool {
        let (w, h) = self.size;
        let (x, y) = self.along();
        let whole = |v: f64| (v - v.round()).abs() < 1e-3;
        let one = |texels: f64| (texels - 1.).abs() < 1e-6;
        one(x) && one(y) && whole(self.shift[0] * w) && whole(self.shift[1] * h)
    }

    /// How many pixels of the screen beside a texel the filter takes it to, across and down.
    pub(crate) fn reach(&self) -> (f64, f64) {
        if self.is_exact() {
            return (0., 0.);
        }
        let texels = self.texels();
        // Half a texel, and what is lost where the driver rounds the place between two of them.
        let (u, v) = if small::is_for(texels) { small::reach(self.size, texels) } else { (0.52, 0.52) };
        let ((u, v), [a, b, c, d]) = ((u / self.size.0, v / self.size.1), self.matrix.map(f64::abs));
        let determinant = (self.matrix[0] * self.matrix[3] - self.matrix[1] * self.matrix[2]).abs();
        ((d * u + b * v) / determinant, (a * v + c * u) / determinant)
    }

    /// Where a filter may take its samples, so that nothing beside the piece is mixed in: half a texel inside.
    pub(crate) fn limits(&self) -> [f64; 4] {
        let [left, top, right, bottom] = self.piece;
        let inset = |from: f64, to: f64, size: f64| {
            let half = (0.5 / size).min((to - from) / 2.);
            (from + half, to - half)
        };
        let ((left, right), (top, bottom)) = (inset(left, right, self.size.0), inset(top, bottom, self.size.1));
        [left, top, right, bottom]
    }

    /// Where pixels of the texture are on the element.
    pub(crate) fn on_element(&self, r: Rectangle<i32, Pixels>, flipped: bool) -> Rectangle<i32, Physical> {
        let [a, b, c, d] = self.matrix;
        let determinant = a * d - b * c;
        let (w, h) = self.size;
        let at = |x: i32, y: i32| {
            let v = f64::from(y) / h;
            let (u, v) = (f64::from(x) / w - self.shift[0], if flipped { 1. - v } else { v } - self.shift[1]);
            ((d * u - b * v) / determinant, (a * v - c * u) / determinant)
        };
        let (from, to) = (at(r.loc.x, r.loc.y), at(r.loc.x + r.size.w, r.loc.y + r.size.h));
        let (x, y) = self.reach();
        let start = ((from.0.min(to.0) - x + 1e-3).floor() as i32, (from.1.min(to.1) - y + 1e-3).floor() as i32);
        let end = ((from.0.max(to.0) + x - 1e-3).ceil() as i32, (from.1.max(to.1) + y - 1e-3).ceil() as i32);
        Rectangle::new(start.into(), ((end.0 - start.0).max(0), (end.1 - start.1).max(0)).into())
    }
}

/// The piece of the buffer that is shown, for a plane.
pub(crate) fn buffer_rect(source: Rect, picture: &Picture) -> Rectangle<f64, Pixels> {
    let buffer = picture.texture.size().to_f64();
    let turned = picture.transform.invert().transform_size(buffer);
    let logical = picture.size.to_f64();
    let (x, y) = (turned.w / logical.w.max(1.), turned.h / logical.h.max(1.));
    let rect = Rectangle::<f64, Pixels>::new(
        (source.x * x, source.y * y).into(),
        (source.width * x, source.height * y).into(),
    );
    to_buffer(picture.transform, rect, turned)
}

/// Where a rectangle of an upright picture of this size is in its buffer. A buffer turned by 90 holds the picture turned
/// counter clockwise, and Smithay turns clockwise. Its `transform_point_in` has the flipped quarter turns the other way
/// round, and its own `to_buffer` and `to_logical` do not invert.
fn to_buffer(transform: Transform, rect: Rectangle<f64, Pixels>, upright: Size<f64, Pixels>) -> Rectangle<f64, Pixels> {
    transform.invert().transform_rect_in(rect, &upright)
}

/// The pixels of an element that hide what is behind them, out of those in `inside` that are covered altogether. `reach` is
/// that of its [`Map`].
pub(crate) fn opaque(
    picture: &Picture,
    source: Rect,
    to: &Round,
    reach: (f64, f64),
    inside: Vec<Rectangle<i32, Physical>>,
) -> Vec<Rectangle<i32, Physical>> {
    let has_alpha = picture.texture.format().is_none_or(smithay::backend::allocator::format::has_alpha);
    if !has_alpha {
        return inside;
    }
    let [left, top, right, bottom] = to.sides;
    let (x, y) = ((right - left) / source.width, (bottom - top) / source.height);
    // Between two pixels a filter mixes in what is beside an opaque region.
    let less = |reach: f64| if reach > 0. { reach.max(1.) } else { 0. };
    let less = (less(reach.0), less(reach.1));
    let regions: Vec<Rectangle<i32, Physical>> = (picture.opaque.iter())
        .map(|r| {
            let from = (left + (r.loc.x - source.x) * x + less.0, top + (r.loc.y - source.y) * y + less.1);
            let to = (from.0 + r.size.w * x - 2. * less.0, from.1 + r.size.h * y - 2. * less.1);
            let start = ((from.0 - 1e-3).ceil() as i32, (from.1 - 1e-3).ceil() as i32);
            let end = ((to.0 + 1e-3).floor() as i32, (to.1 + 1e-3).floor() as i32);
            Rectangle::new(start.into(), ((end.0 - start.0).max(0), (end.1 - start.1).max(0)).into())
        })
        .filter(|r| !r.is_empty())
        .collect();
    inside.iter().flat_map(|r| regions.iter().filter_map(|region| region.intersection(*r))).collect()
}
