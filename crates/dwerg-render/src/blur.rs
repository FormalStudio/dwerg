//! A dual Kawase blur of what is in a framebuffer: read at a quarter of its size, halved again as often as the radius
//! needs, and enlarged back to the quarter.

use std::rc::Rc;

use smithay::{
    backend::renderer::{
        FrameContext as _,
        gles::{
            GlesError, GlesFrame, GlesRenderer,
            ffi::{self, Gles2},
        },
    },
    utils::{Physical, Rectangle},
};

use crate::{
    pool::{Format, Lease, Pool},
    tools::Counts,
};

/// How often it halves, and how far apart it takes its samples.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Plan {
    halvings: usize,
    offset: f64,
    sigma: f64,
}

const MOST: usize = 5;

impl Plan {
    /// For a radius in device pixels, which is twice the standard deviation.
    pub(crate) fn new(radius: f64) -> Self {
        let sigma = radius / 2.;
        let variance = sigma * sigma;
        // Samples further apart than this leave a pattern, and nearer ones waste passes.
        let halvings = (1..MOST).find(|n| spread(*n, 1.4) >= variance).unwrap_or(MOST);
        let (mut near, mut far) = (0., 2.);
        for _ in 0..30 {
            let middle = (near + far) / 2.;
            if spread(halvings, middle) < variance { near = middle } else { far = middle }
        }
        Self { halvings, offset: near, sigma }
    }

    /// The pixels it reads for `rect`. They begin and end on a coarse grid, so that a surface that moves over something
    /// still does not make the blur behind it flicker.
    pub(crate) fn reads(&self, rect: Rectangle<i32, Physical>) -> Rectangle<i32, Physical> {
        let (grid, reach) = (4 << self.halvings, (3. * self.sigma).ceil() as i32);
        let down = |v: i32| (v - reach).div_euclid(grid) * grid;
        let up = |v: i32| -(-(v + reach)).div_euclid(grid) * grid;
        let (x, y) = (down(rect.loc.x), down(rect.loc.y));
        let end = (up(rect.loc.x + rect.size.w), up(rect.loc.y + rect.size.h));
        Rectangle::new((x, y).into(), (end.0 - x, end.1 - y).into())
    }
}

/// The variance of the whole blur along one axis, in device pixels. Each pass adds that of its own samples, since a
/// filter after another one adds up.
fn spread(halvings: usize, offset: f64) -> f64 {
    // A sample between texels takes from both, as far as it is from them.
    let between = |at: f64| {
        let f = (at + 0.5).rem_euclid(1.);
        f * (1. - f)
    };
    let down = 0.5 * 0.25 + 0.5 * (offset * offset + between(offset));
    let half = offset / 2.;
    let up = 4. / 3. * half * half + 0.19;
    let passes: f64 = (0..halvings as i32).map(|k| (4. * 2_f64.powi(k)).powi(2) * (down + 4. * up)).sum();
    // The two blits to a quarter average 4 by 4 pixels.
    1.25 + passes
}

#[derive(Debug)]
struct Program {
    program: u32,
    texel: i32,
    limits: i32,
    offset: i32,
}

#[derive(Debug)]
pub(crate) struct Blur {
    down: Program,
    up: Program,
    /// Between texels, and not beyond the edge.
    pub(crate) linear: u32,
    /// The same, and between sizes.
    pub(crate) trilinear: u32,
    pool: Rc<Pool>,
    counts: Rc<Counts>,
}

const VERTEX: &str = include_str!("shaders/blur.vert");
const HEAD: &str = include_str!("shaders/blur.glsl");

impl Blur {
    pub(crate) fn new(gles: &mut GlesRenderer, pool: Rc<Pool>, counts: Rc<Counts>) -> Result<Self, GlesError> {
        gles.with_context(|gl| {
            let sampler = |filter: u32| {
                let mut sampler = 0;
                // SAFETY: the context is current.
                unsafe {
                    gl.GenSamplers(1, &mut sampler);
                    gl.SamplerParameteri(sampler, ffi::TEXTURE_MIN_FILTER, filter as i32);
                    gl.SamplerParameteri(sampler, ffi::TEXTURE_MAG_FILTER, ffi::LINEAR as i32);
                    gl.SamplerParameteri(sampler, ffi::TEXTURE_WRAP_S, ffi::CLAMP_TO_EDGE as i32);
                    gl.SamplerParameteri(sampler, ffi::TEXTURE_WRAP_T, ffi::CLAMP_TO_EDGE as i32);
                }
                sampler
            };
            Ok(Self {
                down: program(gl, include_str!("shaders/down.frag"))?,
                up: program(gl, include_str!("shaders/up.frag"))?,
                linear: sampler(ffi::LINEAR),
                trilinear: sampler(ffi::LINEAR_MIPMAP_LINEAR),
                pool,
                counts,
            })
        })?
    }

    /// Blurs a piece of what is drawn so far, in pixels of the framebuffer.
    pub(crate) fn behind(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        piece: Rectangle<i32, Physical>,
        plan: Plan,
    ) -> Result<Blurred, GlesError> {
        let size = (half(piece.size.w), half(piece.size.h));
        let target = self.pool.take(frame.renderer().as_mut(), Format::Fine, size)?;
        // The frame's own framebuffer can be a window's, which only the frame's context has. It is bound for reading.
        frame.with_context(|gl| {
            let mut bound = 0;
            // SAFETY: the context is current. Smithay's `copy_framebuffer` leaves the framebuffer without a read buffer,
            // so after a screenshot this would copy nothing.
            unsafe {
                gl.GetIntegerv(ffi::READ_FRAMEBUFFER_BINDING, &mut bound);
                gl.ReadBuffer(if bound == 0 { ffi::BACK } else { ffi::COLOR_ATTACHMENT0 });
            }
            self.blit(gl, piece, (&target, size));
        })?;
        self.finish(frame.renderer().as_mut(), target, size, plan)
    }

    /// Goes on from a picture that is at half its size already.
    pub(crate) fn finish(
        &self,
        gles: &mut GlesRenderer,
        source: Lease,
        size: (i32, i32),
        plan: Plan,
    ) -> Result<Blurred, GlesError> {
        let whole = Rectangle::from_size(size.into());
        let quarter = (half(size.0), half(size.1));
        let mut levels = vec![(self.pool.take(gles, Format::Fine, quarter)?, quarter)];
        gles.with_context(|gl| {
            // SAFETY: the context is current and the framebuffer is alive.
            unsafe { gl.BindFramebuffer(ffi::READ_FRAMEBUFFER, source.framebuffer()) };
            self.blit(gl, whole, (&levels[0].0, quarter));
        })?;
        for level in 0..plan.halvings {
            let size = (half(levels[level].1.0), half(levels[level].1.1));
            levels.push((self.pool.take(gles, Format::Fine, size)?, size));
        }
        gles.with_context(|gl| {
            for pair in levels.windows(2) {
                self.pass(gl, &self.down, &pair[0], &pair[1], plan.offset);
            }
            for pair in levels.windows(2).rev() {
                self.pass(gl, &self.up, &pair[1], &pair[0], plan.offset);
            }
            // SAFETY: the context is current. This is how Smithay expects its first texture unit.
            unsafe {
                gl.BindTexture(ffi::TEXTURE_2D, 0);
                gl.BindSampler(0, 0);
            }
        })?;
        self.counts.add(|c| c.blurs += 1);
        let (lease, size) = levels.swap_remove(0);
        Ok(Blurred { lease, size })
    }

    /// Copies from the framebuffer that is bound for reading. At half the size each pixel is the average of four.
    fn blit(&self, gl: &Gles2, piece: Rectangle<i32, Physical>, (target, size): (&Lease, (i32, i32))) {
        self.counts.pass(size);
        let (x, y) = (piece.loc.x, piece.loc.y);
        let (right, bottom) = (x + piece.size.w, y + piece.size.h);
        // SAFETY: the context is current and the framebuffer is alive.
        unsafe {
            gl.Disable(ffi::SCISSOR_TEST);
            gl.BindFramebuffer(ffi::DRAW_FRAMEBUFFER, target.framebuffer());
            gl.BlitFramebuffer(x, y, right, bottom, 0, 0, size.0, size.1, ffi::COLOR_BUFFER_BIT, ffi::LINEAR);
        }
    }

    fn pass(&self, gl: &Gles2, program: &Program, from: &(Lease, (i32, i32)), to: &(Lease, (i32, i32)), offset: f64) {
        let ((source, used), (target, size)) = (from, to);
        self.counts.pass(*size);
        let whole = source.size();
        // SAFETY: the context is current, and everything named here is alive.
        unsafe {
            gl.Disable(ffi::BLEND);
            gl.Disable(ffi::SCISSOR_TEST);
            gl.BindFramebuffer(ffi::FRAMEBUFFER, target.framebuffer());
            gl.Viewport(0, 0, size.0, size.1);
            gl.UseProgram(program.program);
            gl.ActiveTexture(ffi::TEXTURE0);
            gl.BindTexture(ffi::TEXTURE_2D, source.texture().tex_id());
            gl.BindSampler(0, self.linear);
            gl.Uniform2f(program.texel, 1. / whole.0 as f32, 1. / whole.1 as f32);
            gl.Uniform4f(program.limits, 0.5, 0.5, used.0 as f32 - 0.5, used.1 as f32 - 0.5);
            gl.Uniform1f(program.offset, offset as f32);
            gl.DrawArrays(ffi::TRIANGLES, 0, 3);
        }
    }
}

/// A blurred picture at a quarter of its size.
#[derive(Debug)]
pub(crate) struct Blurred {
    pub(crate) lease: Lease,
    /// The part of the texture that is in use.
    size: (i32, i32),
}

impl Blurred {
    /// The part in use as a share of the texture, and where samples may be taken from.
    pub(crate) fn piece(&self) -> ((f64, f64), [f64; 4]) {
        let whole = self.lease.size();
        let (w, h) = (f64::from(whole.0), f64::from(whole.1));
        let used = (f64::from(self.size.0), f64::from(self.size.1));
        ((used.0 / w, used.1 / h), [0.5 / w, 0.5 / h, (used.0 - 0.5) / w, (used.1 - 0.5) / h])
    }
}

pub(crate) fn half(length: i32) -> i32 {
    (length + 1) / 2
}

fn program(gl: &Gles2, fragment: &str) -> Result<Program, GlesError> {
    let fragment = format!("{HEAD}{fragment}");
    // SAFETY: the context is current, the texts live until ShaderSource has copied them, and their lengths are given.
    unsafe {
        let shader = |kind: u32, text: &str| {
            let shader = gl.CreateShader(kind);
            let (start, length) = (text.as_ptr().cast(), text.len() as i32);
            gl.ShaderSource(shader, 1, &start, &length);
            gl.CompileShader(shader);
            let mut done = 0;
            gl.GetShaderiv(shader, ffi::COMPILE_STATUS, &mut done);
            if done == 0 { Err(GlesError::ShaderCompileError) } else { Ok(shader) }
        };
        let shaders = [shader(ffi::VERTEX_SHADER, VERTEX)?, shader(ffi::FRAGMENT_SHADER, &fragment)?];
        let program = gl.CreateProgram();
        for shader in shaders {
            gl.AttachShader(program, shader);
        }
        gl.LinkProgram(program);
        for shader in shaders {
            gl.DetachShader(program, shader);
            gl.DeleteShader(shader);
        }
        let mut done = 0;
        gl.GetProgramiv(program, ffi::LINK_STATUS, &mut done);
        if done == 0 {
            return Err(GlesError::ProgramLinkError);
        }
        let at = |name: &std::ffi::CStr| gl.GetUniformLocation(program, name.as_ptr());
        Ok(Program { program, texel: at(c"texel"), limits: at(c"limits"), offset: at(c"offset") })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plan_has_the_spread_of_its_radius() {
        for radius in [10., 20., 30., 37.5, 45., 60., 90.] {
            let plan = Plan::new(radius);
            let sigma = spread(plan.halvings, plan.offset).sqrt();
            assert!((sigma - radius / 2.).abs() < 0.01, "{radius}: {plan:?} spreads {sigma}");
        }
        assert_eq!(Plan::new(30.).halvings, 2);
    }

    #[test]
    fn what_is_read_stays_on_a_grid() {
        let plan = Plan::new(30.);
        let at = |x| plan.reads(Rectangle::new((x, 0).into(), (100, 100).into()));
        assert_eq!(at(100), Rectangle::new((48, -48).into(), (208, 208).into()));
        assert_eq!(at(100), at(101));
    }
}
