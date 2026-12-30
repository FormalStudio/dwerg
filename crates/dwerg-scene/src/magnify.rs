use dwerg_layout::{Point, Rect};

use crate::{Clip, Frame, Paint, Quad, Shadow, scene::scaled};

/// Takes what is in a frame to where it is in the larger one.
struct Lens {
    zoom: f64,
    /// Where the output is in the frame.
    place: Rect,
    /// What of the larger one is past the left and the upper edge, in whole pixels.
    past: (f64, f64),
}

impl Lens {
    fn along(&self, at: f64, from: f64, past: f64) -> f64 {
        let to = (at - from) * self.zoom - past + from;
        // What shares an edge at rest shares it here as well, and what moves is between pixels in both.
        if at.fract() == 0. { to.round() } else { to }
    }

    fn rect(&self, rect: Rect) -> Rect {
        let x = |at| self.along(at, self.place.x, self.past.0);
        let y = |at| self.along(at, self.place.y, self.past.1);
        let (left, top) = (x(rect.x), y(rect.y));
        Rect::new(left, top, x(rect.x + rect.width) - left, y(rect.y + rect.height) - top)
    }

    fn quad(&self, quad: Quad) -> Quad {
        let zoom = self.zoom;
        let clip = |clip: Clip| Clip {
            rect: self.rect(clip.rect),
            radius: clip.radius.map(|radius| radius * zoom),
            open: clip.open,
        };
        let paint = match quad.paint {
            Paint::Shadow(Shadow { offset, blur, spread, color }) => {
                Paint::Shadow(Shadow { offset: offset * zoom, blur: blur * zoom, spread: spread * zoom, color })
            }
            Paint::Material { color, blur, blurred } => Paint::Material { color, blur: scaled(blur, zoom), blurred },
            Paint::Hairline(color, width) => Paint::Hairline(color, width * zoom),
            // The copy of a wallpaper is made for the output's size, and is larger with the picture.
            paint @ (Paint::Color(_) | Paint::Picture { .. } | Paint::Wallpaper { .. }) => paint,
        };
        Quad {
            rect: self.rect(quad.rect),
            zoom: quad.zoom * zoom,
            radius: quad.radius.map(|radius| radius * zoom),
            fade: (quad.fade.0 * zoom, quad.fade.1 * zoom),
            clips: quad.clips.into_iter().map(clip).collect(),
            region: quad.region.map(|region| region.into_iter().map(|rect| self.rect(rect)).collect()),
            paint,
            ..quad
        }
    }
}

impl Frame {
    /// The same so many times larger, from a point of the output on that is in its upper left corner, in logical pixels.
    /// `place` is where the output is in the frame: all of it, but for a display that mirrors another one. The pointer is
    /// larger as well, and no window covers the output any more.
    pub fn magnified(mut self, zoom: f64, from: Point, place: Rect) -> Self {
        let past = |from: f64| (from * self.scale * zoom).round();
        let lens = Lens { zoom, place, past: (past(from.x), past(from.y)) };
        self.quads = self.quads.into_iter().map(|quad| lens.quad(quad)).collect();
        if place != Rect::new(0., 0., self.size.0.into(), self.size.1.into()) {
            let edge = Clip { rect: place, radius: 0.0.into(), open: false };
            self.quads.iter_mut().filter(|quad| !quad.is_within(place)).for_each(|quad| quad.clips.insert(0, edge));
        }
        self.quads.retain(|quad| quad.is_on(self.size));
        self.fullscreen = None;
        self
    }
}

#[cfg(test)]
mod tests {
    use dwerg_anim::Time;
    use dwerg_layout::{OutputId, Size};

    use super::*;
    use crate::{Color, Content, Node, Scene};

    const RED: Color = Color { r: 1., g: 0., b: 0., a: 1. };

    /// Two rectangles beside each other on an output of 200x100 at a scale of 1.5, and one far from them.
    fn scene() -> (Scene, OutputId) {
        let (mut scene, output) = (Scene::new(), OutputId::new(1).unwrap());
        let root = scene.set_output(output, (300, 150), 1.5, Color::default());
        for rect in [(10., 10., 21., 10.), (31., 10., 20., 10.), (150., 80., 10., 10.)] {
            let rect = Rect::new(rect.0, rect.1, rect.2, rect.3);
            scene.insert(root, Node { radius: 4.0.into(), ..Node::new(rect, Content::Color(RED.into())) });
        }
        (scene, output)
    }

    fn all(size: (i32, i32)) -> Rect {
        Rect::new(0., 0., size.0.into(), size.1.into())
    }

    #[test]
    fn neighbours_stay_neighbours_and_what_is_past_the_edge_is_left_out() {
        let (scene, output) = scene();
        let plain = scene.sample(output, Time::default()).unwrap();
        for zoom in [1.25, 2., 3.3] {
            let large = plain.clone().magnified(zoom, Point::new(5., 3.), all(plain.size));
            let [right, left] = [&large.quads[0], &large.quads[1]];
            assert_eq!(large.quads.len(), if zoom < 1.3 { 3 } else { 2 }, "{zoom}");
            let [right, left] = if zoom < 1.3 { [&large.quads[1], &large.quads[2]] } else { [right, left] };
            assert_eq!(left.rect.x + left.rect.width, right.rect.x, "{zoom}");
            assert_eq!((left.rect.x.fract(), right.rect.width.fract()), (0., 0.));
            assert_eq!(left.radius, plain.quads[2].radius.map(|radius| radius * zoom));
            assert_eq!(left.zoom, zoom);
        }
    }

    #[test]
    fn a_point_is_where_the_zoom_says() {
        let (scene, output) = scene();
        let plain = scene.sample(output, Time::default()).unwrap();
        let from = Point::new(5., 3.);
        let large = plain.clone().magnified(2., from, all(plain.size));
        let (before, after) = (plain.quads[2].rect, large.quads[1].rect);
        assert_eq!(after.x, before.x * 2. - 15.);
        assert_eq!(after.y, before.y * 2. - 9.);
        assert_eq!((after.width, after.height), (before.width * 2., before.height * 2.));
    }

    #[test]
    fn a_mirror_draws_nothing_beside_its_picture() {
        let (scene, output) = scene();
        let (mirror, size) = (OutputId::new(2).unwrap(), (300, 300));
        let place = scene.place_onto(output, size).unwrap();
        assert_eq!(place, Rect::new(0., 75., 300., 150.));
        let audience = crate::Audience::User;
        let plain = scene.sample_onto(output, Time::default(), None, (mirror, size), audience).unwrap();
        let large = plain.magnified(4., Point::new(8., 9.), place);
        for quad in &large.quads {
            let within = quad.is_within(place) || quad.clips.iter().any(|clip| clip.rect == place && !clip.open);
            assert!(within, "{quad:?}");
        }
        assert_eq!(Size::new(place.width, place.height), Size::new(300., 150.));
    }
}
