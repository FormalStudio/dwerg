//! The compositor's part: the carried pictures, their shadows, the count and the pointer, put over
//! the finished frame as textures at positions that are not rounded to pixels.

use crate::motion::Scene;
use crate::photo::PAD;
use image::RgbaImage;

/// A premultiplied picture with `density` texels to a logical pixel.
pub struct Texture {
    pub image: RgbaImage,
    pub density: f32,
}

struct Layer {
    x: i32,
    y: i32,
    w: usize,
    h: usize,
    px: Vec<[f32; 4]>,
}

impl Texture {
    fn texel(&self, x: i32, y: i32) -> [f32; 4] {
        if x < 0 || y < 0 || x >= self.image.width() as i32 || y >= self.image.height() as i32 {
            return [0.; 4];
        }
        self.image.get_pixel(x as u32, y as u32).0.map(|c| c as f32 / 255.)
    }

    fn sample(&self, x: f32, y: f32) -> [f32; 4] {
        let (x, y) = (x - 0.5, y - 0.5);
        let (fx, fy) = (x.floor(), y.floor());
        let (a, b) = (x - fx, y - fy);
        let (i, j) = (fx as i32, fy as i32);
        let (p, q, r, s) = (self.texel(i, j), self.texel(i + 1, j), self.texel(i, j + 1), self.texel(i + 1, j + 1));
        std::array::from_fn(|c| (p[c] * (1. - a) + q[c] * a) * (1. - b) + (r[c] * (1. - a) + s[c] * a) * b)
    }
}

impl Layer {
    fn over(&mut self, x: usize, y: usize, c: [f32; 4]) {
        let p = &mut self.px[y * self.w + x];
        for i in 0..4 {
            p[i] = c[i] + p[i] * (1. - c[3]);
        }
    }

    /// `centre` in device pixels, `scale` device pixels to a logical one.
    fn sprite(&mut self, t: &Texture, centre: (f32, f32), scale: f32) {
        let k = t.density / scale;
        let (hw, hh) = (t.image.width() as f32 / 2., t.image.height() as f32 / 2.);
        let (rx, ry) = (hw / k + 1., hh / k + 1.);
        self.each(centre, rx, ry, |x, y| {
            let mut sum = [0.; 4];
            for (ox, oy) in [(-0.25, -0.25), (0.25, -0.25), (-0.25, 0.25), (0.25, 0.25)] {
                let c = t.sample((x + ox - centre.0) * k + hw, (y + oy - centre.1) * k + hh);
                for i in 0..4 {
                    sum[i] += c[i] / 4.;
                }
            }
            sum
        });
    }

    fn shadow(&mut self, centre: (f32, f32), half: (f32, f32), sigma: f32, alpha: f32) {
        if alpha <= 0.002 {
            return;
        }
        let edge = |d: f32, half: f32| 0.5 * (erf((d + half) / (sigma * 1.4142)) - erf((d - half) / (sigma * 1.4142)));
        self.each(centre, half.0 + sigma * 3., half.1 + sigma * 3., |x, y| {
            [0., 0., 0., alpha * edge(x - centre.0, half.0) * edge(y - centre.1, half.1)]
        });
    }

    fn each(&mut self, c: (f32, f32), rx: f32, ry: f32, f: impl Fn(f32, f32) -> [f32; 4]) {
        let (cx, cy) = (c.0 - self.x as f32, c.1 - self.y as f32);
        let span = |c: f32, r: f32, n: usize| (c - r).floor().max(0.) as usize..((c + r).ceil().max(0.) as usize).min(n);
        for y in span(cy, ry, self.h) {
            for x in span(cx, rx, self.w) {
                let p = f((x as i32 + self.x) as f32 + 0.5, (y as i32 + self.y) as f32 + 0.5);
                if p[3] > 0. {
                    self.over(x, y, p);
                }
            }
        }
    }

    fn onto(&self, frame: &mut RgbaImage, opacity: f32) {
        for y in 0..self.h {
            for x in 0..self.w {
                let c = self.px[y * self.w + x];
                if c[3] <= 0. {
                    continue;
                }
                let p = frame.get_pixel_mut((x as i32 + self.x) as u32, (y as i32 + self.y) as u32);
                for i in 0..3 {
                    let v = c[i] * opacity + p.0[i] as f32 / 255. * (1. - c[3] * opacity);
                    p.0[i] = (v * 255. + 0.5) as u8;
                }
            }
        }
    }
}

fn erf(x: f32) -> f32 {
    let t = 1. / (1. + 0.3275911 * x.abs());
    let y = 1. - (((((1.061405429 * t - 1.453152027) * t) + 1.421413741) * t - 0.284496736) * t + 0.254829592) * t * (-x * x).exp();
    y.copysign(x)
}

/// `files` in the order of the stack from the top, `badge` the count.
pub fn draw(frame: &mut RgbaImage, scene: &Scene, s: f32, dark: bool, files: &[Texture; 3], badge: &Texture) {
    if !scene.carried() {
        return;
    }
    let mut layer = Layer {
        x: 0,
        y: 0,
        w: frame.width() as usize,
        h: frame.height() as usize,
        px: vec![[0.; 4]; (frame.width() * frame.height()) as usize],
    };
    let strength = if dark { 0.55 } else { 0.36 };
    for i in (0..3).rev() {
        let sheet = &scene.sheets[i];
        if sheet.landed {
            continue;
        }
        let home = scene.sheet_centre(i);
        let c = (home.0 * s, home.1 * s);
        let t = &files[i];
        let k = sheet.scale * s;
        let half = (
            (t.image.width() as f32 / t.density / 2. - PAD) * k,
            (t.image.height() as f32 / t.density / 2. - PAD) * k,
        );
        let h = sheet.height.max(0.);
        // Only the top sheet throws the wide shadow, until the others are on their own.
        let own = if i == 0 { 1. } else { ((sheet.apart - 12.) / 60.).clamp(0., 1.) };
        let near = h.min(0.25) * 4.;
        layer.shadow((c.0, c.1 + (3. + 15. * h) * s), (half.0 - 3. * h * s, half.1 - 3. * h * s), (3. + 12. * h) * s, strength * near * own);
        layer.shadow((c.0, c.1 + (0.8 + h) * s), half, (1.2 + 1.6 * h) * s, strength * 0.62 * near);
        layer.sprite(t, c, k);
    }
    let b = scene.badge.x;
    if b > 0.02 && !scene.sheets[0].landed {
        let c = scene.sheet_centre(0);
        let t = &files[0];
        let k = scene.sheets[0].scale;
        let half = (t.image.width() as f32 / t.density / 2. - PAD) * k;
        let high = (t.image.height() as f32 / t.density / 2. - PAD) * k;
        let at = ((c.0 + half - 3.) * s, (c.1 - high + 3.) * s);
        let r = 11.5 * b * s;
        layer.shadow((at.0, at.1 + 1.5 * s), (r * 0.82, r * 0.82), 2.4 * s, 0.4 * b);
        layer.sprite(badge, at, s * (0.4 + 0.6 * b) * b.min(1.));
    }
    layer.onto(frame, scene.opacity.x);
}

/// The pointer lies on whole pixels, as a cursor plane puts it.
pub fn pointer(frame: &mut RgbaImage, bgra: &[u8], side: usize, tip: (i32, i32)) {
    for (i, p) in bgra.chunks_exact(4).enumerate() {
        let (x, y) = (tip.0 + (i % side) as i32, tip.1 + (i / side) as i32);
        if p[3] == 0 || x < 0 || y < 0 || x >= frame.width() as i32 || y >= frame.height() as i32 {
            continue;
        }
        let q = frame.get_pixel_mut(x as u32, y as u32);
        for c in 0..3 {
            q.0[c] = (p[2 - c] as f32 + q.0[c] as f32 * (1. - p[3] as f32 / 255.)).min(255.) as u8;
        }
    }
}
