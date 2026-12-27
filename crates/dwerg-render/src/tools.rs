use std::{cell::Cell, rc::Rc};

use smithay::{
    backend::renderer::{
        Bind as _, Color32F, Frame as _, Renderer as _,
        gles::{
            GlesError, GlesFrame, GlesPixelProgram, GlesRenderer, GlesTexProgram, GlesTexture, UniformType,
            ffi::{self, Gles2},
        },
    },
    utils::{Physical, Rectangle, Transform},
};

use crate::{
    Counters,
    blur::Blur,
    pool::{Lease, Pool},
    shape,
};

/// Where everything that draws counts it.
#[derive(Debug, Default)]
pub(crate) struct Counts(Cell<Counters>);

impl Counts {
    pub(crate) fn get(&self) -> Counters {
        self.0.get()
    }

    pub(crate) fn add(&self, with: impl FnOnce(&mut Counters)) {
        let mut counters = self.0.get();
        with(&mut counters);
        self.0.set(counters);
    }

    /// Counts a pass that draws this much of its target without a draw that is counted.
    pub(crate) fn pass(&self, size: (i32, i32)) {
        self.add(|c| {
            c.passes += 1;
            c.shaded += size.0 as u64 * size.1 as u64;
        });
    }

    /// Binds a framebuffer to draw all of `size` in it, or to blit there. What it held is not loaded again.
    #[expect(clippy::disallowed_methods, reason = "counted here")]
    pub(crate) fn target(&self, gl: &Gles2, kind: u32, target: &Lease, size: (i32, i32)) {
        self.pass(size);
        // SAFETY: the context is current and the framebuffer is alive.
        unsafe { gl.BindFramebuffer(kind, target.framebuffer()) };
        invalidate(gl, kind);
    }

    /// Counts a draw of these rectangles.
    pub(crate) fn drew(&self, damage: &[Rectangle<i32, Physical>]) {
        self.add(|c| {
            c.draws += 1;
            c.shaded += area(damage);
        });
    }
}

/// Says that nobody needs what is in the bound framebuffer.
fn invalidate(gl: &Gles2, kind: u32) {
    let all = [ffi::COLOR_ATTACHMENT0];
    // SAFETY: the context is current, and `all` is as long as it says.
    unsafe { gl.InvalidateFramebuffer(kind, 1, all.as_ptr()) };
}

pub(crate) fn area(rects: &[Rectangle<i32, Physical>]) -> u64 {
    rects.iter().map(|r| r.size.w as u64 * r.size.h as u64).sum()
}

/// What all elements of a renderer draw with.
#[derive(Debug)]
pub(crate) struct Tools {
    pub(crate) fill: GlesPixelProgram,
    pub(crate) shadow: GlesPixelProgram,
    pub(crate) material: GlesPixelProgram,
    pub(crate) picture: GlesTexProgram,
    pub(crate) blur: Blur,
    pub(crate) pool: Rc<Pool>,
    pub(crate) counts: Rc<Counts>,
}

const SHAPE: &str = concat!(include_str!("shaders/shape.glsl"), include_str!("shaders/dither.glsl"));

impl Tools {
    pub(crate) fn new(gles: &mut GlesRenderer) -> Result<Self, GlesError> {
        use UniformType::{_1f, _1i, _2f, _4f};
        let with_shape = |shader: &str| format!("{SHAPE}{shader}");
        let fill = shape::names(&[("color", _4f)]);
        let fill = gles.compile_custom_pixel_shader(with_shape(include_str!("shaders/fill.frag")), &fill)?;
        let shadow =
            shape::names(&[("color", _4f), ("caster", _4f), ("caster_radius", _4f), ("sigma", _1f), ("soft", _1f)]);
        let shadow = gles.compile_custom_pixel_shader(with_shape(include_str!("shaders/shadow.frag")), &shadow)?;
        let map = [("light", _1f), ("map", _4f), ("map_shift", _2f), ("limits", _4f)];
        let material = [("color", _4f), ("behind", _1i), ("brightness", _1f), ("blurred", _1f)];
        let material = shape::names(&[&map[..], &material[..]].concat());
        let material =
            gles.compile_custom_pixel_shader(with_shape(include_str!("shaders/material.frag")), &material)?;
        let second = [
            ("second", _1i),
            ("second_map", _4f),
            ("second_shift", _2f),
            ("second_limits", _4f),
            ("second_light", _1f),
            ("second_share", _1f),
            ("blurred_step", _1f),
            ("which", _1f),
        ];
        // Smithay puts the kind of texture where that line is, and an extension has to come before everything else.
        let external = "#if defined(EXTERNAL)\n#extension GL_OES_EGL_image_external : require\n#endif\n";
        let picture =
            format!("#version 100\n//_DEFINES_\n{external}{}", with_shape(include_str!("shaders/picture.frag")));
        let picture = gles.compile_custom_texture_shader(picture, &shape::names(&[&map[..], &second[..]].concat()))?;
        let counts = Rc::new(Counts::default());
        let pool = Rc::new(Pool::new(counts.clone()));
        let blur = Blur::new(gles, pool.clone(), counts.clone())?;
        counts.add(|c| c.shaders = 6);
        Ok(Self { fill, shadow, material, picture, blur, pool, counts })
    }

    /// Draws a texture anew, over nothing. What draws with it later does so in the same context, and so after this.
    pub(crate) fn paint(
        &self,
        gles: &mut GlesRenderer,
        texture: &GlesTexture,
        size: (i32, i32),
        draw: impl FnOnce(&mut GlesFrame<'_, '_>, Rectangle<i32, Physical>) -> Result<(), GlesError>,
    ) -> Result<(), GlesError> {
        let whole = Rectangle::from_size(size.into());
        let mut texture = texture.clone();
        let mut target = gles.bind(&mut texture)?;
        #[expect(clippy::disallowed_methods, reason = "counted on the next line")]
        let mut frame = gles.render(&mut target, whole.size, Transform::Normal)?;
        self.counts.add(|c| c.passes += 1);
        frame.with_context(|gl| invalidate(gl, ffi::FRAMEBUFFER))?;
        frame.clear(Color32F::TRANSPARENT, &[whole])?;
        draw(&mut frame, whole)?;
        let _ = frame.finish()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    /// The top of `shaders/shape.glsl` says why.
    #[test]
    fn no_shader_branches_on_a_uniform_that_moves() {
        let shaders = [
            super::SHAPE,
            include_str!("shaders/fill.frag"),
            include_str!("shaders/shadow.frag"),
            include_str!("shaders/material.frag"),
            include_str!("shaders/picture.frag"),
            include_str!("shaders/pq.frag"),
        ];
        let words = |text: &str| -> Vec<String> {
            text.split(|c: char| !c.is_alphanumeric() && c != '_').map(str::to_owned).collect()
        };
        let lines = || shaders.iter().flat_map(|shader| shader.lines());
        let uniforms: Vec<_> = lines()
            .filter(|line| line.starts_with("uniform"))
            .filter_map(|line| words(line).into_iter().nth(2))
            .collect();
        assert!(uniforms.iter().any(|uniform| uniform == "second_share"), "{uniforms:?}");
        for line in lines() {
            let condition = line.split_once("if (").map(|(_, rest)| rest.split(") ").next().unwrap_or(rest));
            let condition = condition.or_else(|| line.split_once(" ? ").map(|(before, _)| before)).unwrap_or_default();
            // One that depends on the pixel as well is no value to make a shader for.
            let names = words(condition).into_iter().filter(|word| word.starts_with(|c: char| c.is_alphabetic()));
            let names: Vec<_> = names.collect();
            let moves = names.iter().any(|name| !["clips", "which", "soft"].contains(&name.as_str()));
            assert!(!moves || !names.iter().all(|name| uniforms.contains(name)), "`{}`", line.trim());
        }
    }
}
