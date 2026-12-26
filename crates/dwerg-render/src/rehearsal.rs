//! A driver compiles the last part of a shader when something is first drawn with it, for the pixels, the blending and the
//! branches of that draw. On an M4 that takes 10 to 70 ms, in the middle of the first motion that needs it. So each kind of
//! thing is drawn once where nobody sees it.

use dwerg_scene::{Blur, Clip, Color, Content, ContentId, Frame, Material, Node, OutputId, Rect, Scene, Shadow, Time};
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{Bind, ImportMem as _, damage::OutputDamageTracker, gles::GlesRenderer},
    },
    utils::{Rectangle, Transform},
};

use crate::{Error, Picture, Renderer, shape::CLIPS};

/// The width and height of a buffer that has room for all of it.
pub const REHEARSAL: i32 = SIDE * 4;

const SIDE: i32 = 64;
const CLEAR: ContentId = ContentId(u64::MAX);
const SOLID: ContentId = ContentId(u64::MAX - 1);

impl Renderer {
    /// Draws one of everything into a buffer, which has to be as those of the display: a driver has other shaders for other
    /// pixels. Nothing of it is kept.
    pub fn rehearse<T>(&mut self, target: &mut T) -> Result<(), Error>
    where
        GlesRenderer: Bind<T>,
    {
        let Some(output) = OutputId::new(u32::MAX) else { return Ok(()) };
        for (id, format) in [(CLEAR, Fourcc::Argb8888), (SOLID, Fourcc::Xrgb8888)] {
            let pixels = vec![0x80; (SIDE * SIDE * 4) as usize];
            let texture = self.gles().import_memory(&pixels, format, (SIDE, SIDE).into(), false)?;
            let size = (SIDE, SIDE).into();
            let opaque = if id == SOLID { vec![Rectangle::from_size((64., 64.).into())] } else { Vec::new() };
            let (transform, context) = (Transform::Normal, self.context());
            self.set_picture(
                id,
                Picture { texture, context, size, transform, opaque, buffer: None, memory: None, blank: false },
            );
        }
        let done = frames(output).iter().try_for_each(|frame| {
            let elements = self.elements(frame)?;
            let mut tracker = OutputDamageTracker::new(frame.size, 1.0, Transform::Normal);
            let mut framebuffer = self.gles().bind(target)?;
            #[expect(clippy::disallowed_methods, reason = "no frame that anybody sees")]
            tracker
                .render_output(self.gles(), &mut framebuffer, 0, &elements, Self::clear_color(frame))
                .map_err(|error| Error::Damage(error.to_string()))?;
            Ok(())
        });
        self.forget_output(output);
        self.remove_picture(CLEAR);
        self.remove_picture(SOLID);
        done
    }
}

/// Everything there is: as it is, a little seen through, and inside of one round rectangle after the other.
fn frames(output: OutputId) -> Vec<Frame> {
    let sample = |opacity| scene(output, opacity).sample(output, Time::ZERO);
    let mut frames: Vec<_> = [1., 0.5].into_iter().filter_map(sample).collect();
    for clips in 1..=CLIPS {
        frames.extend(sample(1.).map(|mut frame| {
            for quad in &mut frame.quads {
                let Rect { x, y, width, height } = quad.rect;
                let clip = |by: f64| Rect::new(x + by, y + by, width - 2. * by, height - 2. * by);
                quad.clips =
                    (1..=clips).map(|by| Clip { rect: clip(by as f64), radius: 8.0.into(), open: false }).collect();
            }
            frame
        }));
    }
    frames
}

fn scene(output: OutputId, opacity: f64) -> Scene {
    let side = f64::from(SIDE);
    let whole = Rect::new(0., 0., side, side);
    let color = Color { r: 0.5, g: 0.5, b: 0.5, a: 0.5 };
    let blur = Blur { radius: 30., brightness: 0.6 };
    let picture = |id| Content::Picture { id, source: whole.into() };
    let mut scene = Scene::new();
    let root = scene.set_output(output, (REHEARSAL, REHEARSAL), 1., Color { a: 1., ..color });
    let wall = Content::Wallpaper { id: SOLID, source: whole, blur, blurred: 0.5.into() };
    let mut nodes = vec![Node::new(Rect::new(0., 0., side * 4., side * 4.), wall)];
    for (row, id) in [CLEAR, SOLID].into_iter().enumerate() {
        let y = side * row as f64;
        // As it is, larger, and so small that its smaller copy shows with it or in its place.
        for (x, side) in [(0., side), (side, side * 1.5), (side * 2.5, side / 2.1), (side * 3., side / 3.)] {
            for radius in [0., 8.] {
                let node = Node::new(Rect::new(x, y, side, side), picture(id));
                nodes.push(Node { radius: radius.into(), ..node });
            }
        }
    }
    for (row, a) in [0.5, 1.].into_iter().enumerate() {
        let y = side * (2. + row as f64);
        for (x, radius) in [(0., 0.), (side, 8.)] {
            let fill = Content::Color(Color { a, ..color }.into());
            nodes.push(Node { radius: radius.into(), ..Node::new(Rect::new(x, y, side, side), fill) });
        }
    }
    let place = Rect::new(side * 2.5, side * 2.5, side, side);
    nodes.push(Node {
        radius: 8.0.into(),
        shadows: vec![Shadow { offset: 1., blur: 8., spread: 1., color }.into()],
        material: Some(Material { color, blur: Some(blur), border: Some((color, 1.)) }),
        hairline: Some((color, 1.)),
        ..Node::new(place, Content::None)
    });
    for node in nodes {
        scene.insert(root, Node { opacity: opacity.into(), ..node });
    }
    // Two things as one picture.
    let group = Node { group: true, opacity: 0.5.into(), ..Node::new(whole, picture(CLEAR)) };
    if let Some(group) = scene.insert(root, group) {
        scene.insert(group, Node::new(whole, picture(SOLID)));
    }
    scene
}

#[cfg(test)]
mod tests {
    use smithay::backend::renderer::{Offscreen as _, gles::GlesTexture};

    use super::*;

    #[test]
    fn a_rehearsal_uses_every_shader_and_keeps_nothing() {
        let mut renderer = Renderer::software().unwrap();
        let mut target: GlesTexture =
            renderer.gles().create_buffer(Fourcc::Abgr8888, (REHEARSAL, REHEARSAL).into()).unwrap();
        renderer.rehearse(&mut target).unwrap();
        // Two frames of about 25 things, and one more for each number of clips.
        assert!(renderer.counters().draws > 100, "{:?}", renderer.counters());
        assert!(renderer.picture(CLEAR).is_none() && renderer.picture(SOLID).is_none());
        assert!(renderer.shown(OutputId::new(u32::MAX).unwrap()).is_empty());
    }
}
