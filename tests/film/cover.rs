//! A record sleeve, one turn in twelve beats.

use std::{
    f32::consts::TAU,
    io::Write as _,
    path::Path,
    process::{Command, Stdio},
};

use image::{Rgb, RgbImage};

pub const LENGTH: u64 = 7200;

pub fn bars(milliseconds: u64) -> [f32; 6] {
    let beats = milliseconds as f32 / 600.;
    let pulse = |at: f32, period: f32| {
        let age = (beats - at + 0.1).rem_euclid(period);
        (age * 10.).min(1.) * (-3.8 * (age - 0.1).max(0.)).exp()
    };
    let kick = pulse(0., 2.) + 0.7 * pulse(1.5, 4.);
    let snare = pulse(1., 2.);
    let hat = pulse(0.5, 1.) + 0.5 * pulse(2.75, 4.);
    let hits = [kick, kick * 0.8 + snare * 0.4, snare, snare * 0.7 + hat * 0.3, hat, hat * 0.7];
    std::array::from_fn(|i| {
        let wave = (TAU * beats * (5. + i as f32) / 12. + i as f32 * 1.4).sin();
        0.29 + wave * 0.13 + 0.53 * hits[i]
    })
}

pub fn paint(folder: &Path) {
    let mut ffmpeg = Command::new("ffmpeg");
    ffmpeg.args([
        "-loglevel",
        "error",
        "-f",
        "rawvideo",
        "-pixel_format",
        "rgb24",
        "-video_size",
        "320x320",
        "-framerate",
        "25",
        "-i",
        "-",
        "-c:v",
        "libx264",
        "-pix_fmt",
        "yuv420p",
        "-bf",
        "0",
        "-crf",
        "14",
    ]);
    let mut movie = ffmpeg.arg(folder.join("sleeve.mp4")).stdin(Stdio::piped()).spawn().unwrap();
    for frame in 0..LENGTH / 40 {
        let t = TAU * frame as f32 / (LENGTH / 40) as f32;
        let picture = RgbImage::from_fn(320, 320, |x, y| shore(x as f32 / 320., y as f32 / 320., t));
        if frame == 0 {
            picture.save(folder.join("sleeve.png")).unwrap();
        }
        movie.stdin.as_mut().unwrap().write_all(&picture).unwrap();
    }
    drop(movie.stdin.take());
    assert!(movie.wait().unwrap().success());
}

fn mix(first: u32, last: u32, part: f32) -> Rgb<u8> {
    let a = first.to_be_bytes();
    let b = last.to_be_bytes();
    let at = |i: usize| (f32::from(a[i]) * (1. - part) + f32::from(b[i]) * part) as u8;
    Rgb([at(1), at(2), at(3)])
}

fn shore(x: f32, y: f32, t: f32) -> Rgb<u8> {
    let navy = Rgb([18, 19, 62]);
    let sun = 0.62 + 0.012 * t.sin();
    if y < 0.56 {
        let mut sky = mix(0x743c9b, 0xff755f, (y * 2.8).min(1.));
        if y > 0.36 {
            sky = mix(0xff755f, 0xffbd70, (y - 0.36) * 5.);
        }
        if (x - sun).hypot(y - 0.39 - 0.023 * t.cos()) < 0.225 {
            sky = mix(0xfff6b4, 0xffb23a, y * 1.5);
        }
        for (u, v, size) in [(0.34, 0.25, 0.06), (0.24, 0.22, 0.036), (0.41, 0.17, 0.027)] {
            let dx = ((x - u - 0.055 * (t + u).sin()) / size).abs();
            let dy = (y - v - 0.023 * (t * 2. + v * 20.).sin()) / size;
            let wing = 0.19 * dx * (dx - 2.) * (1. + 0.7 * (t * 4. + u * 30.).sin());
            if dx < 1. && (dy - wing).abs() < 0.1 * (1. - dx) {
                return navy;
            }
        }
        let ridge = 0.02 * (29. * x).sin() + 0.007 * (65. * x).cos();
        if y > 0.39 + 0.31 * x + ridge {
            sky = Rgb([176, 63, 107]);
        }
        if y > 0.91 - 0.52 * x - ridge {
            sky = Rgb([88, 52, 124]);
        }
        if y > 0.345 + 0.77 * x + ridge {
            sky = Rgb([52, 42, 105]);
        }
        return sky;
    }

    let depth = (y - 0.56) / 0.44;
    let u = x - 0.36 - 0.047 * t.sin();
    let v = 0.80 - y + 0.008 * (t * 3.).cos();
    if (0.015..0.228).contains(&v) && (-0.11 + 0.48 * v..-0.007).contains(&u) {
        return Rgb([255, 246, 202]);
    }
    if (0.015..0.18).contains(&v) && (0.002..0.083 - 0.45 * v).contains(&u) {
        return Rgb([255, 108, 65]);
    }
    if (-0.025..0.).contains(&v) && (u + 0.01).abs() < 0.135 + v {
        return navy;
    }
    let row = (depth.sqrt() * 36.).floor();
    let wave = (x * 28. + row * 9. + t * 2.).sin() + 0.6 * (x * 56. - t * 3. + row).sin();
    if (x - sun + 0.055 * wave).abs() < 0.13 - depth * 0.10 && wave > depth * 1.7 - 0.95 {
        return mix(0xffdb72, 0xff6a58, depth);
    }
    if wave > 1.22 && depth < 0.78 {
        return mix(0xffadaa, 0x66ccdb, depth);
    }
    mix(0x4387c4, 0x161b55, (depth + 0.08 * wave).clamp(0., 1.))
}
