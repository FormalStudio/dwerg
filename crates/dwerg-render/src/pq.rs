//! Convert a complete desktop once, after blending and before scanout. Captures use the ordinary elements.

use std::{collections::BTreeMap, rc::Rc};

use dwerg_scene::Scene;
use smithay::{
    backend::renderer::{
        element::Id,
        gles::{GlesTexProgram, UniformName, UniformType},
        utils::DamageBag,
    },
    utils::Physical,
};

use crate::{Element, Error, Frame, NodeId, Offscreen, OutputId, Renderer, element::Look};

#[derive(Debug, Default)]
pub(crate) struct Displays {
    program: Option<Rc<GlesTexProgram>>,
    pub(crate) outputs: BTreeMap<OutputId, Display>,
}

impl Displays {
    pub(crate) fn sizes(&self) -> impl Iterator<Item = (i32, i32)> + '_ {
        self.outputs.values().map(|output| output.size)
    }
}

#[derive(Debug)]
pub(crate) struct Display {
    size: (i32, i32),
    target: Offscreen,
    id: Id,
    node: NodeId,
    damage: DamageBag<i32, Physical>,
    white_nits: f32,
}

impl Renderer {
    /// One opaque BT.2020 PQ element for a physical output. Its texture is reused on the next frame of this output.
    pub fn pq_elements(&mut self, frame: &Frame, white_nits: f32) -> Result<Vec<Element>, Error> {
        let program = match &self.pq.program {
            Some(program) => program.clone(),
            None => {
                let shader = concat!(include_str!("shaders/pq.frag"), include_str!("shaders/dither.glsl"));
                let uniforms =
                    [UniformName::new("white_nits", UniformType::_1f), UniformName::new("code_step", UniformType::_1f)];
                let program = Rc::new(self.gles.compile_custom_texture_shader(shader, &uniforms)?);
                self.tools.counts.add(|counts| counts.shaders += 1);
                self.pq.program = Some(program.clone());
                program
            }
        };
        let mut output = match self.pq.outputs.remove(&frame.output).filter(|o| o.size == frame.size) {
            Some(output) => output,
            None => {
                let target = self.offscreen(frame.size)?;
                self.tools.counts.add(|counts| counts.objects += 1);
                // The whole display has no client node, even when it contains only one window.
                let node = Scene::new().set_output(frame.output, frame.size, frame.scale, frame.background);
                Display { size: frame.size, target, id: Id::new(), node, damage: DamageBag::default(), white_nits: 0. }
            }
        };
        let drawn = self.draw(frame, &mut output.target)?;
        let white_nits = if white_nits.is_finite() { white_nits.clamp(1., 10000.) } else { 100. };
        if output.white_nits != white_nits {
            output.white_nits = white_nits;
            output.damage.reset();
        } else if !drawn.damage.is_empty() {
            output.damage.add(drawn.damage);
        }
        let element = Element {
            id: output.id.clone(),
            node: output.node,
            damage: output.damage.snapshot(),
            look: Look::pq(frame.size, output.target.texture.clone(), white_nits, program),
            tools: self.tools.clone(),
            made: Rc::default(),
            behind: Default::default(),
        };
        self.pq.outputs.insert(frame.output, output);
        Ok(vec![element])
    }

    /// Release the desktop texture when the output returns to SDR.
    pub fn forget_pq(&mut self, output: OutputId) {
        self.pq.outputs.remove(&output);
    }
}

#[cfg(test)]
mod tests {
    use dwerg_scene::{Color, Content, Node, Rect, Time};
    use smithay::{
        backend::renderer::{Bind as _, Renderer as _, element::Element as _},
        utils::Rectangle,
    };

    use super::*;
    use crate::Image;

    fn display(renderer: &mut Renderer, frame: &Frame, elements: &[Element]) -> Image {
        let mut screen = renderer.offscreen(frame.size).unwrap();
        {
            let mut framebuffer = renderer.gles().bind(&mut screen.texture).unwrap();
            #[expect(clippy::disallowed_methods, reason = "test of the display pass")]
            let result = screen
                .tracker
                .render_output(renderer.gles(), &mut framebuffer, 0, elements, Renderer::clear_color(frame))
                .unwrap();
            renderer.gles().wait(&result.sync).unwrap();
        }
        renderer.read(&mut screen).unwrap()
    }

    fn patches() -> Frame {
        let mut scene = Scene::new();
        let output = OutputId::new(1).unwrap();
        let root = scene.set_output(output, (32, 16), 1., Color { r: 0., g: 0., b: 0., a: 1. });
        for (i, [r, g, b, a]) in [
            [255, 0, 0, 255],
            [0, 255, 0, 255],
            [0, 0, 255, 255],
            [255; 4],
            [224, 224, 224, 255],
            [240, 240, 240, 255],
            [255, 255, 255, 128],
        ]
        .into_iter()
        .enumerate()
        {
            let unit = |v: u8| f32::from(v) / 255.;
            let color = Color { r: unit(r), g: unit(g), b: unit(b), a: unit(a) };
            let place = Rect::new((i % 4) as f64 * 8., (i / 4) as f64 * 8., 8., 8.);
            scene.insert(root, Node::new(place, Content::Color(color.into())));
        }
        scene.sample(output, Time::ZERO).unwrap()
    }

    #[test]
    fn pq_is_applied_after_blending_and_only_to_the_display() {
        let mut renderer = Renderer::software().unwrap();
        let frame = patches();
        let mut capture = renderer.offscreen(frame.size).unwrap();
        renderer.draw(&frame, &mut capture).unwrap();
        let before = renderer.read(&mut capture).unwrap();
        // Aurora anchors SDR white at PQ 100 with a 600-nit backlight.
        let elements = renderer.pq_elements(&frame, 100. * 1600. / 600.).unwrap();
        let image = display(&mut renderer, &frame, &elements);
        // Full-range ST 2084 code values, rounded to eight bits. Dithering can move them one step.
        let expected = [[143, 89, 61], [126, 153, 95], [79, 55, 152], [155; 3], [148; 3], [152; 3], [116; 3], [0; 3]];
        for (i, rgba) in image.pixels.as_chunks::<4>().0.iter().enumerate() {
            let rgb = expected[(i / 32 / 8) * 4 + i % 32 / 8];
            assert_eq!(rgba[3], 255);
            assert!(rgba.iter().zip(rgb).all(|(&x, y)| x.abs_diff(y) <= 1), "pixel {i}: {rgba:?}, expected {rgb:?}");
        }
        capture.forget();
        renderer.draw(&frame, &mut capture).unwrap();
        assert_eq!(renderer.read(&mut capture).unwrap(), before);
    }

    #[test]
    fn only_a_change_of_white_redraws_every_pixel_of_a_static_display() {
        let mut renderer = Renderer::software().unwrap();
        let mut frame = patches();
        let initial = renderer.memory().caches;
        let whole = Rectangle::from_size(frame.size.into());
        let mut previous = None;
        for (nits, white) in
            [(100., 130), (1000. / 6., 143), (1600. / 6., 155), (600., 178), (1000., 192), (1600., 205)]
        {
            let elements = renderer.pq_elements(&frame, nits).unwrap();
            let element = &elements[0];
            assert_eq!(&*element.damage_since(1.0.into(), previous), &[whole]);
            let image = display(&mut renderer, &frame, &elements);
            assert!(image.pixels[24 * 4].abs_diff(white) <= 1);
            let unchanged = renderer.pq_elements(&frame, nits).unwrap();
            assert_eq!(unchanged[0].id(), element.id());
            previous = Some(element.current_commit());
            assert!(unchanged[0].damage_since(1.0.into(), previous).is_empty());
        }
        frame.quads.remove(0);
        let changed = renderer.pq_elements(&frame, 1600.).unwrap();
        let damage = changed[0].damage_since(1.0.into(), previous);
        assert_eq!(&*damage, &[Rectangle::new((16, 8).into(), (8, 8).into())]);
        assert!(renderer.memory().caches > initial);
        renderer.forget_pq(frame.output);
        assert_eq!(renderer.memory().caches, initial);
    }
}
