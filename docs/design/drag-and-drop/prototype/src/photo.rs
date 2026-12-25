//! Pictures for the files, painted by formula so the film needs no photographs.

use image::{Rgba, RgbaImage, imageops};

type C = [f32; 3];

fn hex(c: u32) -> C {
    [(c >> 16 & 255) as f32 / 255., (c >> 8 & 255) as f32 / 255., (c & 255) as f32 / 255.]
}

fn mix(a: C, b: C, t: f32) -> C {
    let t = t.clamp(0., 1.);
    [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t)
}

fn wave(x: f32, seed: f32) -> f32 {
    (x * 3.1 + seed).sin() * 0.5 + (x * 7.3 + seed * 2.7).sin() * 0.27 + (x * 15.7 + seed * 5.1).sin() * 0.12
}

fn sea(u: f32, v: f32, sky: [u32; 2], water: [u32; 2], sun: Option<(f32, f32, f32, u32)>, horizon: f32) -> C {
    // The only portrait with a sun has its horizon above the middle.
    let tall = if horizon < 0.5 { 1.333 } else { 0.75 };
    let mut c = if v < horizon {
        mix(hex(sky[0]), hex(sky[1]), v / horizon)
    } else {
        mix(hex(water[0]), hex(water[1]), (v - horizon) / (1. - horizon))
    };
    if let Some((x, y, r, colour)) = sun {
        let d = (u - x).hypot((v - y) * tall);
        if v < horizon {
            c = mix(c, hex(colour), (0.5 - d * 1.6).max(0.) * 0.9);
            if d < r {
                c = hex(colour);
            }
        } else {
            let depth = (v - horizon) / (1. - horizon);
            let glitter = ((v * 95.).sin() * 0.5 + 0.5) * ((u * 41. + v * 63.).sin() * 0.5 + 0.7);
            let wide = r * (0.7 + depth * 1.7);
            c = mix(c, hex(colour), (1. - (u - x).abs() / wide).max(0.) * glitter * 0.95);
        }
    }
    if v > horizon {
        let ripple = ((v * v * 150.).sin() * (u * 9. + v * 30.).sin()).max(0.);
        c = mix(c, [1.; 3], ripple * 0.07);
    }
    c
}

pub fn hills(u: f32, v: f32, sky: [u32; 2], land: &[u32], seed: f32) -> C {
    let mut c = mix(hex(sky[0]), hex(sky[1]), v * 1.5);
    for (i, colour) in land.iter().enumerate() {
        let i = i as f32;
        let top = 0.42 + i * 0.5 / land.len() as f32 + wave(u * (1.4 - i * 0.15), seed + i * 2.3) * 0.11;
        if v > top {
            c = mix(hex(*colour), [0.; 3], (v - top) * 0.35);
        }
    }
    c
}

fn sail(c: C, u: f32, v: f32, x: f32, base: f32, h: f32, colour: u32) -> C {
    let up = (base - v) / h;
    if (0. ..1.).contains(&up) {
        let right = (1. - up) * h * 0.42;
        if u > x && u < x + right {
            return mix(hex(colour), [0.; 3], (u - x) / right * 0.12);
        }
        if u < x - 0.008 && u > x - 0.008 - (1. - up * 1.15) * h * 0.26 && up < 0.86 {
            return mix(hex(colour), [0.; 3], 0.16);
        }
    }
    let hull = (v - base) / (h * 0.12);
    if (0.1..1.).contains(&hull) && (u - x).abs() < h * (0.44 - hull * 0.12) {
        return hex(0x2b2d42);
    }
    c
}

pub fn paint(name: &str, u: f32, v: f32) -> C {
    match name {
        "Quay 1" => {
            let c = sea(u, v, [0x6c4a86, 0xff9e6d], [0xd9785f, 0x4a3564], Some((0.62, 0.36, 0.07, 0xffe3b0)), 0.46);
            let depth = (v - 0.46) / 0.54;
            let (l, r) = (0.47 - depth * 0.42, 0.51 + depth * 0.2);
            if depth > 0. && u > l && u < r {
                let plank = ((1. / (depth + 0.09)) * 9.).fract();
                return mix(hex(0x5a3d3a), hex(0x2e2230), if plank < 0.16 { 1. } else { depth * 0.3 });
            }
            c
        }
        "Quay 2" => sea(u, v, [0x2b6cb8, 0xffd9a0], [0x3f8fc0, 0x123a63], Some((0.36, 0.40, 0.055, 0xfff4d6)), 0.54),
        "Quay 3" => {
            let c = sea(u, v, [0x7fd6cf, 0xe9f7e4], [0x2a9d8f, 0x0f5f63], None, 0.58);
            let c = sail(c, u, v, 0.66, 0.66, 0.46, 0xfffaf0);
            sail(c, u, v, 0.25, 0.62, 0.2, 0xffe2cf)
        }
        "Boats" => {
            let c = sea(u, v, [0xf7b7a3, 0xfde8d0], [0x7fa8c9, 0x33567d], None, 0.5);
            let c = sail(c, u, v, 0.3, 0.68, 0.5, 0xd1495b);
            sail(c, u, v, 0.72, 0.6, 0.3, 0xf4f1de)
        }
        "Dunes" => hills(u, v, [0xf6d9a8, 0xfbeed2], &[0xe9b872, 0xd8944f, 0xb86b35], 0.6),
        "Meadow" => hills(u, v, [0x8ecae6, 0xe5f4fb], &[0x8fb996, 0x5f9e63, 0x3b7a4a, 0x28593a], 2.2),
        "Lamp" => {
            let d = (u - 0.5).hypot((v - 0.36) * 1.33);
            let c = mix(hex(0xf2a65a), hex(0x2a1a2e), d * 1.7);
            if d < 0.17 {
                hex(0xffefc9)
            } else if (u - 0.5).abs() < 0.018 && v < 0.24 {
                hex(0x140d18)
            } else {
                c
            }
        }
        "Rooftops" => {
            let mut c = mix(hex(0x24305e), hex(0xf08a7b), v * 1.35);
            for row in 0..3 {
                let n = 5. + row as f32 * 1.7;
                let x = u * n + row as f32 * 0.37;
                let h = ((x.floor() * 12.9 + row as f32 * 7.1).sin() * 43.7).fract().abs();
                let roof = 0.42 + row as f32 * 0.17 + h * 0.16 + (x.fract() - 0.5).abs() * 0.12;
                if v > roof {
                    c = [hex(0x6b4a7a), hex(0x45345f), hex(0x251f3d)][row];
                    let w = ((x.fract() * 4.).fract() - 0.5).abs() < 0.22 && ((v * 15.).fract() - 0.5).abs() < 0.22;
                    if w && v > roof + 0.05 && ((x * 4.).floor() * 3.3 + (v * 15.).floor() * 5.7).sin() > 0.35 {
                        c = hex(0xffd58a);
                    }
                }
            }
            c
        }
        "Crane" => {
            let c = mix(hex(0xffc971), hex(0xf4845f), v);
            let mast = (u - 0.38).abs() < 0.035 && v > 0.18;
            let jib = (v - 0.24).abs() < 0.022 && u > 0.08;
            let rope = (u - 0.8).abs() < 0.008 && v > 0.24 && v < 0.55;
            let load = (u - 0.8).abs() < 0.08 && (v - 0.59).abs() < 0.045;
            if v > 0.86 || mast || jib || rope || load { hex(0x3d1f35) } else { c }
        }
        "Ferry" => {
            let c = sea(u, v, [0xbfd7ea, 0xf3f8fc], [0x5b8db8, 0x2c5a86], None, 0.56);
            if (0.5..0.64).contains(&v) && (u - 0.5).abs() < 0.33 - (v - 0.5) * 0.5 {
                return hex(0xe63946);
            }
            if (0.38..0.5).contains(&v) && (u - 0.47).abs() < 0.22 {
                return if (0.42..0.455).contains(&v) && (u * 22.).fract() < 0.6 {
                    hex(0x457b9d)
                } else {
                    hex(0xfdfdfd)
                };
            }
            if (0.28..0.38).contains(&v) && (u - 0.55).abs() < 0.04 {
                return hex(0x1d3557);
            }
            c
        }
        "Gulls" => {
            let mut c = mix(hex(0x5aa9e6), hex(0xd9f0ff), v);
            for (x, y, s) in [(0.3, 0.35, 0.13), (0.62, 0.52, 0.17), (0.75, 0.24, 0.08)] {
                let (dx, dy) = ((u - x) / s, (v - y) / s);
                let wing = -(dx.abs() * (1.5 - dx.abs())) * 0.75;
                if dx.abs() < 1. && (dy - wing).abs() < 0.13 * (1.1 - dx.abs()) {
                    c = hex(0xffffff);
                }
            }
            c
        }
        "Lighthouse" => {
            let c = sea(u, v, [0x3a5a92, 0xf9c5a7], [0x55709c, 0x24365c], None, 0.72);
            let half = 0.085 + (v - 0.26) * 0.09;
            if v > 0.26 && v < 0.82 && (u - 0.5).abs() < half {
                let shade = (u - 0.5) / half * 0.16 + 0.1;
                return mix(
                    if ((v - 0.26) * 6.4).fract() < 0.5 { hex(0xd62839) } else { hex(0xfaf3ee) },
                    [0.; 3],
                    shade,
                );
            }
            if (0.17..0.26).contains(&v) && (u - 0.5).abs() < 0.07 {
                return hex(0xffe9a8);
            }
            if (0.13..0.17).contains(&v) && (u - 0.5).abs() < 0.09 {
                return hex(0x2b2d42);
            }
            if v > 0.8 + wave(u, 1.) * 0.03 { hex(0x2f3348) } else { c }
        }
        "Mooring" => {
            let c = sea(u, v, [0x84a59d, 0xf7ede2], [0x6d9a94, 0x35605c], None, 0.4);
            for x in [0.2, 0.5, 0.8] {
                if (u - x as f32).abs() < 0.045 && v > 0.3 {
                    return mix(hex(0x7a4e2d), hex(0x36210f), (u - x) * 8. + 0.4);
                }
            }
            c
        }
        "Rope" => {
            let s = ((u + v * 0.75) * 7.).fract();
            let twist = ((u - v * 0.75) * 26. + (s * 3.1).sin()).sin() * 0.5 + 0.5;
            mix(mix(hex(0xe8c99b), hex(0xb98b56), twist), hex(0x5a3f25), ((s - 0.5).abs() * 2.).powi(3))
        }
        "Sails" => {
            let edge = 0.28 + v * 0.3 + (v * 3.).sin() * 0.05;
            let c = if u < edge {
                mix(hex(0xffffff), hex(0xdfe7f1), u / edge)
            } else {
                mix(hex(0x1e6091), hex(0x76c1e6), v)
            };
            let second = 0.98 - v * 0.42;
            if u > second { mix(hex(0xf25f5c), hex(0xb83a4b), (u - second) * 2.) } else { c }
        }
        _ => {
            let y = v + wave(u, 0.4) * 0.05;
            let foam = (y * 5.).fract();
            mix(mix(hex(0x0a4d68), hex(0x35b0ab), y), [1.; 3], if foam < 0.1 { 0.75 } else { 0.12 * (1. - foam) })
        }
    }
}

pub const LONG: f32 = 96.;
pub const SHORT: f32 = 72.;
/// Clear pixels round the picture, so its edge is sampled and not cut.
pub const PAD: f32 = 2.;

pub fn size(portrait: bool) -> (f32, f32) {
    if portrait { (SHORT, LONG) } else { (LONG, SHORT) }
}

/// One file's picture with its round corners and its hairline, `scale` pixels to a logical one.
pub fn render(name: &str, portrait: bool, scale: u32, line: [f32; 4]) -> RgbaImage {
    const OVER: u32 = 3;
    let (w, h) = size(portrait);
    let k = (scale * OVER) as f32;
    let (pw, ph) = (((w + 2. * PAD) * k) as u32, ((h + 2. * PAD) * k) as u32);
    let radius = 7.;
    let big = image::ImageBuffer::<Rgba<f32>, Vec<f32>>::from_fn(pw, ph, |x, y| {
        let (x, y) = ((x as f32 + 0.5) / k - PAD, (y as f32 + 0.5) / k - PAD);
        let (qx, qy) = ((x - w / 2.).abs() - w / 2. + radius, (y - h / 2.).abs() - h / 2. + radius);
        let inside = radius - qx.max(0.).hypot(qy.max(0.)) - qx.max(qy).min(0.);
        if inside <= 0. {
            return Rgba([0.; 4]);
        }
        let c = paint(name, x / w, y / h);
        let c = if inside < 1. { mix(c, [line[0], line[1], line[2]], line[3]) } else { c };
        Rgba([c[0], c[1], c[2], 1.])
    });
    // Premultiplied throughout, so the average at the edge does not go dark.
    let small = imageops::resize(&big, pw / OVER, ph / OVER, imageops::FilterType::Triangle);
    RgbaImage::from_fn(small.width(), small.height(), |x, y| {
        Rgba(small.get_pixel(x, y).0.map(|c| (c * 255.).round().clamp(0., 255.) as u8))
    })
}
