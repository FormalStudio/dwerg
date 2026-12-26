//! The geometry of an element: which pixels it touches, which it hides, and the numbers its shader gets.

use dwerg_scene::{Clip, Corners, Quad, Rect};
use smithay::{
    backend::renderer::{
        Frame as _,
        gles::{GlesFrame, Uniform, UniformName, UniformType, UniformValue},
    },
    utils::{Physical, Point, Rectangle, Size},
};

/// The clips a shader takes. A tree of surfaces in a window on a workspace that is shown small has two.
pub(crate) const CLIPS: usize = 3;
/// Edges nearer than this to a whole pixel are on it.
const ON_PIXEL: f64 = 1e-3;

/// A rectangle with round corners from the upper left corner of its element, as the shaders take it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Round {
    /// Left, top, right, bottom.
    pub(crate) sides: [f64; 4],
    /// From the upper left corner, clockwise.
    pub(crate) radius: [f64; 4],
    /// Everything outside the sides counts as in it, for a clip.
    open: bool,
}

/// Covers nothing.
const NOTHING: Round = Round { sides: [1., 1., -1., -1.], radius: [0.; 4], open: false };

/// Where an element is and what it is cut to.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Shape {
    /// The whole pixels it touches.
    pub(crate) geometry: Rectangle<i32, Physical>,
    pub(crate) own: Round,
    /// What is left out of it, for a line.
    pub(crate) inner: Round,
    clips: Vec<Round>,
    fade: (f64, f64),
}

impl Round {
    pub(crate) fn new(rect: Rect, radius: Corners<f64>) -> Self {
        let Corners { top_left, top_right, bottom_right, bottom_left } = radius;
        Self {
            radius: [top_left, top_right, bottom_right, bottom_left],
            ..Self::plain([rect.x, rect.y, rect.x + rect.width, rect.y + rect.height])
        }
    }

    pub(crate) fn plain(sides: [f64; 4]) -> Self {
        Self { sides, radius: [0.; 4], open: false }
    }

    fn is_plain(&self) -> bool {
        self.radius == [0.; 4]
    }

    /// Larger on each side, with corners around the same middles. A square corner stays square.
    pub(crate) fn grown(self, by: f64) -> Self {
        let [left, top, right, bottom] = self.sides;
        let radius = self.radius.map(|r| if r > 0. { (r + by).max(0.) } else { 0. });
        Self { sides: [left - by, top - by, right + by, bottom + by], radius, ..self }
    }

    pub(crate) fn moved(self, x: f64, y: f64) -> Self {
        let [left, top, right, bottom] = self.sides;
        Self { sides: [left + x, top + y, right + x, bottom + y], ..self }
    }

    fn cut(self, by: [f64; 4]) -> Self {
        let [left, top, right, bottom] = self.sides;
        Self { sides: [left.max(by[0]), top.max(by[1]), right.min(by[2]), bottom.min(by[3])], ..self }
    }

    fn is_empty(&self) -> bool {
        self.sides[2] - self.sides[0] <= ON_PIXEL || self.sides[3] - self.sides[1] <= ON_PIXEL
    }

    fn is_on_pixels(&self) -> bool {
        self.sides.iter().all(|side| (side - side.round()).abs() < ON_PIXEL)
    }

    /// All pixels it touches.
    pub(crate) fn outside(&self) -> Rectangle<i32, Physical> {
        let [left, top, right, bottom] = self.sides;
        let (x, y) = ((left + ON_PIXEL).floor() as i32, (top + ON_PIXEL).floor() as i32);
        let (right, bottom) = ((right - ON_PIXEL).ceil() as i32, (bottom - ON_PIXEL).ceil() as i32);
        Rectangle::new((x, y).into(), ((right - x).max(0), (bottom - y).max(0)).into())
    }

    /// The pixels that are whole in it, without the squares its round corners are in.
    fn inside(&self) -> Vec<Rectangle<i32, Physical>> {
        let [left, top, right, bottom] = self.sides;
        let (x, y) = ((left - ON_PIXEL).ceil() as i32, (top - ON_PIXEL).ceil() as i32);
        let (right, bottom) = ((right + ON_PIXEL).floor() as i32, (bottom + ON_PIXEL).floor() as i32);
        if right <= x || bottom <= y {
            return Vec::new();
        }
        Rectangle::new(Point::from((x, y)), Size::from((right - x, bottom - y))).subtract_rects(self.squares())
    }

    /// The pixels that its round corners are in.
    fn squares(&self) -> impl Iterator<Item = Rectangle<i32, Physical>> {
        let [left, top, right, bottom] = self.sides;
        let (x, y) = ((left - ON_PIXEL).ceil() as i32, (top - ON_PIXEL).ceil() as i32);
        let (right, bottom) = ((right + ON_PIXEL).floor() as i32, (bottom + ON_PIXEL).floor() as i32);
        let square = |i: usize| self.radius[i].ceil() as i32;
        let corners = [
            (x, y, square(0)),
            (right - square(1), y, square(1)),
            (right - square(2), bottom - square(2), square(2)),
            (x, bottom - square(3), square(3)),
        ];
        let corners = corners.into_iter().filter(|(.., r)| *r > 0);
        corners.map(|(x, y, r)| Rectangle::new((x, y).into(), (r, r).into()))
    }

    /// Whether a rectangle that is in the sides is in the corners as well.
    fn holds(&self, sides: [f64; 4]) -> bool {
        let [left, top, right, bottom] = self.sides;
        let within = self.open
            || sides[0] >= left - ON_PIXEL
                && sides[1] >= top - ON_PIXEL
                && sides[2] <= right + ON_PIXEL
                && sides[3] <= bottom + ON_PIXEL;
        let [tl, tr, br, bl] = self.radius;
        let corner = |r: f64, x: f64, y: f64| {
            // From the middle of the corner's circle, towards the corner.
            let (x, y) = ((r - x).max(0.), (r - y).max(0.));
            r == 0. || x == 0. || y == 0. || x.hypot(y) <= r - 1.
        };
        within
            && corner(tl, sides[0] - left, sides[1] - top)
            && corner(tr, right - sides[2], sides[1] - top)
            && corner(br, right - sides[2], bottom - sides[3])
            && corner(bl, sides[0] - left, bottom - sides[3])
    }

    fn uniforms(&self) -> [UniformValue; 2] {
        let four = |[a, b, c, d]: [f64; 4]| UniformValue::_4f(a as f32, b as f32, c as f32, d as f32);
        [four(self.sides), four(self.radius)]
    }
}

impl Shape {
    /// None when nothing of it is to be seen.
    pub(crate) fn new(quad: &Quad) -> Option<Self> {
        let mut own = Round::new(quad.rect, quad.radius);
        if quad.region.is_some() {
            // The parts are whole pixels, and so is the box around them.
            let outside = own.outside().to_f64();
            let (from, to) = (outside.loc, outside.loc + outside.size);
            own.sides = [from.x, from.y, to.x, to.y];
        }
        let mut clips: Vec<Round> = Vec::new();
        let mut plain = [f64::MIN, f64::MIN, f64::MAX, f64::MAX];
        for Clip { rect, radius, open } in &quad.clips {
            let clip = Round { open: *open, ..Round::new(*rect, *radius) };
            if !open {
                // It is what is left of the quad that has to be in a clip, so the plain ones count first.
                plain = Round::plain(plain).cut(clip.sides).sides;
            }
            if !clip.is_plain() {
                clips.push(clip);
            }
        }
        let left = own.cut(plain);
        if left.is_empty() {
            return None;
        }
        clips.retain(|clip| !clip.holds(left.sides));
        // The content of a window has the window's rectangle: its corners are the window's then.
        clips.retain(|clip| {
            let same = clip.sides.iter().zip(own.sides).all(|(a, b)| (a - b).abs() < ON_PIXEL);
            if same {
                own.radius = std::array::from_fn(|i| own.radius[i].max(clip.radius[i]));
            }
            !same
        });
        // A plain edge between pixels is a shape as well. On whole pixels the geometry is enough.
        let cut = Round::plain(plain);
        if !cut.holds(own.sides) && !cut.is_on_pixels() {
            clips.insert(0, cut);
        }
        let more = clips.len().saturating_sub(CLIPS);
        clips.drain(..more);
        let geometry = left.outside();
        Some(Self::from(geometry, own, clips, quad.fade))
    }

    fn from(geometry: Rectangle<i32, Physical>, own: Round, clips: Vec<Round>, fade: (f64, f64)) -> Self {
        let (x, y) = (-f64::from(geometry.loc.x), -f64::from(geometry.loc.y));
        let clips = clips.into_iter().map(|clip| clip.moved(x, y)).collect();
        Self { geometry, own: own.moved(x, y), inner: NOTHING, clips, fade }
    }

    /// A line of this width inside the edge.
    pub(crate) fn line(mut self, width: f64) -> Self {
        let inner = self.own.grown(-width);
        self.inner = if inner.is_empty() { NOTHING } else { inner };
        self
    }

    /// The same clips around something larger than the quad, like its shadow.
    pub(crate) fn around(quad: &Quad, outer: &Round) -> Option<Self> {
        let [left, top, right, bottom] = outer.sides;
        let rect = Rect::new(left, top, right - left, bottom - top);
        let whole = Quad { rect, radius: 0.0.into(), fade: (0., 0.), ..quad.clone() };
        let shape = Self::new(&whole)?;
        let (x, y) = (-f64::from(shape.geometry.loc.x), -f64::from(shape.geometry.loc.y));
        Some(Self { own: Round::new(quad.rect, quad.radius).moved(x, y), ..shape })
    }

    /// Whether it is its geometry, so that no shader is needed to cut it.
    pub(crate) fn is_plain(&self) -> bool {
        self.inner == NOTHING
            && self.clips.is_empty()
            && self.fade == (0., 0.)
            && self.own.is_plain()
            && self.own.is_on_pixels()
    }

    /// Whether the geometry is the whole quad.
    pub(crate) fn is_whole(&self) -> bool {
        let whole = Rectangle::from_size(self.geometry.size);
        self.own.outside() == whole
    }

    /// The pixels that are covered altogether, from the upper left corner of the geometry.
    pub(crate) fn inside(&self) -> Vec<Rectangle<i32, Physical>> {
        if self.fade != (0., 0.) || self.inner != NOTHING {
            return Vec::new();
        }
        let geometry = Rectangle::from_size(self.geometry.size);
        let mut inside: Vec<_> = self.own.inside().into_iter().filter_map(|r| r.intersection(geometry)).collect();
        for clip in &self.clips {
            if clip.open {
                // A corner between pixels is in one more.
                let around = |r: Rectangle<i32, Physical>| {
                    Rectangle::new(r.loc - Point::from((1, 1)), r.size + Size::from((2, 2)))
                };
                inside = Rectangle::subtract_rects_many(inside, clip.squares().map(around));
                continue;
            }
            let clip = clip.inside();
            inside = inside.iter().flat_map(|r| clip.iter().filter_map(|c| c.intersection(*r))).collect();
        }
        inside
    }

    /// All pixels that these rectangles of the output touch, each of them once, from the upper left corner of the
    /// geometry. The seam of a part is then under what the app draws beside it.
    pub(crate) fn parts(&self, region: &[Rect]) -> Vec<Rectangle<i32, Physical>> {
        let at = self.geometry.loc;
        let mut parts: Vec<Rectangle<i32, Physical>> = Vec::with_capacity(region.len());
        for part in region {
            let mut part = Round::new(*part, 0.0.into()).outside();
            part.loc -= at;
            let new = Rectangle::subtract_rects_many([part], parts.iter().copied());
            parts.extend(new.into_iter().filter(|part| !part.is_empty()));
        }
        parts
    }

    /// Leaves out what is certain to be empty, which saves the pixels in the middle of a line and of a shadow.
    pub(crate) fn hollow(hole: &Round, damage: &[Rectangle<i32, Physical>]) -> Vec<Rectangle<i32, Physical>> {
        Rectangle::subtract_rects_many(damage.iter().copied(), hole.inside())
    }

    /// These whole pixels, and nothing cut from them.
    pub(crate) fn pixels(geometry: Rectangle<i32, Physical>) -> Self {
        let (w, h) = (f64::from(geometry.size.w), f64::from(geometry.size.h));
        let own = Round::plain([0., 0., w, h]);
        Self { geometry, own, inner: NOTHING, clips: Vec::new(), fade: (0., 0.) }
    }

    /// Fills in the numbers of `shaders/shape.glsl` for a draw at `dst`.
    pub(crate) fn uniforms(&self, frame: &GlesFrame<'_, '_>, dst: Rectangle<i32, Physical>) -> Vec<Uniform<'static>> {
        let [a, b, c, d, x, y] = to_element(frame, dst.loc);
        let mut uniforms = vec![
            Uniform::new("turn", (a, b, c, d)),
            Uniform::new("shift", (x, y)),
            Uniform::new("clips", self.clips.len() as f32),
        ];
        let open = |i: usize| if self.clips.get(i).is_some_and(|clip| clip.open) { 1_f32 } else { 0. };
        uniforms.push(Uniform::new("open", (open(0), open(1), open(2))));
        // 0 for a side that does not fade.
        let per_pixel = |length: f64| if length > 0. { (1. / length) as f32 } else { 0. };
        uniforms.push(Uniform::new("fade", (per_pixel(self.fade.0), per_pixel(self.fade.1))));
        let mut round = |name: &'static str, radius: &'static str, round: &Round| {
            let [sides, radii] = round.uniforms();
            uniforms.extend([Uniform::new(name, sides), Uniform::new(radius, radii)]);
        };
        round("box", "radius", &self.own);
        round("inner", "inner_radius", &self.inner);
        for ((name, radius), clip) in CLIP_NAMES.iter().zip(&self.clips) {
            round(name, radius, clip);
        }
        uniforms
    }
}

const CLIP_NAMES: [(&str, &str); CLIPS] =
    [("clip_0", "clip_0_radius"), ("clip_1", "clip_1_radius"), ("clip_2", "clip_2_radius")];

/// The names `shaders/shape.glsl` declares, with those of one shader.
pub(crate) fn names(more: &[(&'static str, UniformType)]) -> Vec<UniformName<'static>> {
    let own = [
        ("turn", UniformType::_4f),
        ("shift", UniformType::_2f),
        ("clips", UniformType::_1f),
        ("open", UniformType::_3f),
    ];
    let rounds = ["box", "radius", "inner", "inner_radius"].map(|name| (name, UniformType::_4f));
    let clips = CLIP_NAMES.iter().flat_map(|(name, radius)| [(*name, UniformType::_4f), (*radius, UniformType::_4f)]);
    let all = own.into_iter().chain([("fade", UniformType::_2f)]).chain(rounds).chain(clips);
    all.chain(more.iter().copied()).map(|(name, kind)| UniformName::new(name, kind)).collect()
}

/// From pixels of the output to those of the framebuffer: a matrix by rows and a shift. A pixel of one is a pixel of the
/// other, turned, so all of these are whole numbers.
pub(crate) fn to_framebuffer(frame: &GlesFrame<'_, '_>) -> ([f64; 4], [f64; 2]) {
    let p = frame.projection().map(f64::from);
    let view = frame.transformation().transform_size(frame.output_size()).to_f64();
    let (w, h) = (view.w / 2., view.h / 2.);
    ([p[0] * w, p[3] * w, p[1] * h, p[4] * h].map(f64::round), [(p[6] + 1.) * w, (p[7] + 1.) * h].map(f64::round))
}

/// From `gl_FragCoord` to pixels from `origin`: a matrix by rows and a shift.
fn to_element(frame: &GlesFrame<'_, '_>, origin: Point<i32, Physical>) -> [f32; 6] {
    // The inverse of a turn is its transpose.
    let ([a, c, b, d], [x, y]) = to_framebuffer(frame);
    let shift = (-(a * x + b * y) - f64::from(origin.x), -(c * x + d * y) - f64::from(origin.y));
    [a, b, c, d, shift.0, shift.1].map(|v| v as f32)
}
