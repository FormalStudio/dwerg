//! Render a bounded Settings sample in a disposable process, without starting a session.
use super::super::art;
use super::{Animation, Glyphs, Pixels, Rng, canvas, pick, visible};
use image::{
    Delay, Frame, ImageFormat, RgbaImage,
    codecs::gif::GifEncoder,
    imageops::{FilterType, resize},
};
use std::io::{self, Cursor, Read, Write};

fn sample(pixels: Pixels) -> io::Result<RgbaImage> {
    let (w, h) = pixels.size;
    let mut image = RgbaImage::from_raw(w, h, pixels.data).ok_or(io::ErrorKind::InvalidData)?;
    // The real saver draws premultiplied colours on black.
    for p in image.pixels_mut() {
        p[3] = 255;
    }
    let ratio = (640. / w as f32).min(320. / h as f32).min(1.);
    Ok(resize(
        &image,
        (w as f32 * ratio).round().max(1.) as u32,
        (h as f32 * ratio).round().max(1.) as u32,
        FilterType::Triangle,
    ))
}

fn still(pixels: Pixels) -> io::Result<Vec<u8>> {
    let mut out = Cursor::new(Vec::new());
    sample(pixels)?.write_to(&mut out, ImageFormat::Png).map_err(io::Error::other)?;
    Ok(out.into_inner())
}

fn render(style: &str, text: &str, face: u8, animate: bool) -> io::Result<Vec<u8>> {
    match style {
        "clock" => {
            return still(art::clock(match text {
                "12h" => Some(dwerg_settings::Hours::HalfDay),
                "24h" => Some(dwerg_settings::Hours::Day),
                _ => None,
            }));
        }
        "ribbons" => return still(art::ribbons(face)),
        "ascii" => {}
        _ => return Err(io::ErrorKind::InvalidInput.into()),
    }
    let banner = art::banner(text, face);
    if !animate || banner.cells.is_empty() {
        return still(banner.still());
    }
    let size = canvas(&banner);
    let mut effect =
        Animation::new(&banner.input(), size, pick(None), Rng::from_entropy()).ok_or(io::ErrorKind::InvalidData)?;
    let mut glyphs = Glyphs::default();
    let mut bytes = Vec::new();
    let mut gif = GifEncoder::new_with_speed(&mut bytes, 30);
    let mut shown = false;
    // Sample at ten fps. Bound both the work and decoded animation memory.
    for i in 0..180 {
        let Some(frame) = effect.next() else { break };
        if i % 6 != 0 {
            continue;
        }
        let pixels = glyphs.paint(&frame, (size.0 * 6, size.1 * 9));
        if !shown && !visible(&pixels) {
            continue;
        }
        shown = true;
        let frame = Frame::from_parts(sample(pixels)?, 0, 0, Delay::from_numer_denom_ms(100, 1));
        gif.encode_frame(frame).map_err(io::Error::other)?;
    }
    let mut end = Pixels { size: (size.0 * 6, size.1 * 9), data: vec![0; (size.0 * size.1 * 6 * 9 * 4) as usize] };
    let source = banner.still();
    let dx = (end.size.0 - source.size.0) / 2;
    let dy = (end.size.1 - source.size.1) / 2;
    for (row, line) in source.data.chunks_exact(source.size.0 as usize * 4).enumerate() {
        let start = ((row + dy as usize) * end.size.0 as usize + dx as usize) * 4;
        end.data[start..start + line.len()].copy_from_slice(line);
    }
    gif.encode_frame(Frame::from_parts(sample(end)?, 0, 0, Delay::from_numer_denom_ms(2500, 1)))
        .map_err(io::Error::other)?;
    drop(gif);
    Ok(bytes)
}

pub(super) fn run() -> io::Result<bool> {
    let mut request = String::new();
    io::stdin().take(1024).read_to_string(&mut request)?;
    let mut fields = request.splitn(4, '\n');
    let style = fields.next().unwrap_or_default();
    let face = fields.next().and_then(|n| n.parse().ok()).ok_or(io::ErrorKind::InvalidInput)?;
    let play = fields.next() == Some("play");
    let text = fields.next().ok_or(io::ErrorKind::InvalidInput)?;
    io::stdout().write_all(&render(style, text, face, play)?)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{AnimationDecoder, codecs::gif::GifDecoder};

    #[test]
    fn a_preview_uses_the_banner_and_plays_to_a_legible_last_frame() -> Result<(), Box<dyn std::error::Error>> {
        let still = render("ascii", "Dwerg", 0, false)?;
        assert_eq!(image::guess_format(&still)?, ImageFormat::Png);
        assert_ne!(still, render("ascii", "Other", 0, false)?);
        let gif = render("ascii", "Dwerg", 1, true)?;
        let frames = GifDecoder::new(Cursor::new(gif))?.into_frames().collect_frames()?;
        assert!((1..=31).contains(&frames.len()));
        let last = frames.last().ok_or(io::ErrorKind::InvalidData)?;
        assert!(last.buffer().pixels().any(|pixel| pixel[2] > 50));
        assert_eq!(last.delay().numer_denom_ms(), (2500, 1));
        for kind in ["clock", "ribbons"] {
            assert_eq!(image::guess_format(&render(kind, "", 0, true)?)?, ImageFormat::Png);
        }
        Ok(())
    }
}
