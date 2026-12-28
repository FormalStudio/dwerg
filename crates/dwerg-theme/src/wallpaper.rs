//! The compositor and the palette sampler decode the same formats with the same limits.
use image::{
    DynamicImage, ImageDecoder, ImageError, ImageReader, Limits,
    error::{DecodingError, ImageFormatHint, LimitError, LimitErrorKind},
    metadata::Orientation,
};
use jxl_oxide::{AllocTracker, EnumColourEncoding, JxlImage, JxlThreadPool, RenderingIntent};
use std::{
    fs::File,
    io::{BufRead, BufReader},
};

/// Largest decoded dimension in pixels.
pub const SIDE: u32 = 16_384;
/// Maximum wallpaper file size, in bytes.
pub const LARGEST_FILE: u64 = 64 << 20;

/// Reads a picture the right way up, unless that takes more memory than this.
pub fn decode(file: File, memory: u64) -> Result<DynamicImage, ImageError> {
    // What a decoder keeps of the file beside the picture is in no count.
    if file.metadata()?.len() > LARGEST_FILE {
        return Err(ImageError::Limits(LimitError::from_kind(LimitErrorKind::InsufficientMemory)));
    }
    let mut input = BufReader::new(file);
    let start = input.fill_buf()?;
    if start.starts_with(b"\xff\x0a") || start.starts_with(b"\0\0\0\x0cJXL \r\n\x87\n") {
        // Its decoder works in floats: GNOME's own wallpapers, 4096 pixels wide and high, take more than half a gigabyte.
        return read_jpeg_xl(input, memory.saturating_mul(2));
    }
    let mut reader = ImageReader::new(input).with_guessed_format()?;
    let mut limits = Limits::no_limits();
    (limits.max_image_width, limits.max_image_height, limits.max_alloc) = (Some(SIDE), Some(SIDE), Some(memory));
    reader.limits(limits.clone());
    let mut decoder = reader.into_decoder()?;
    let orientation = decoder.orientation()?;
    // A decoder counts what it needs itself, and not the picture it makes, nor the copy that is turned.
    limits.reserve(decoder.total_bytes())?;
    if orientation != Orientation::NoTransforms {
        limits.reserve(decoder.total_bytes())?;
    }
    let mut picture = DynamicImage::from_decoder(decoder)?;
    picture.apply_orientation(orientation);
    Ok(picture)
}

fn read_jpeg_xl(input: BufReader<File>, memory: u64) -> Result<DynamicImage, ImageError> {
    let wrong = |error: Box<dyn std::error::Error + Send + Sync>| {
        ImageError::Decoding(DecodingError::new(ImageFormatHint::Name("JPEG XL".into()), error))
    };
    let tracker = AllocTracker::with_limit(usize::try_from(memory).unwrap_or(usize::MAX));
    let builder = JxlImage::builder().pool(JxlThreadPool::none()).alloc_tracker(tracker);
    let mut image = builder.read(input).map_err(wrong)?;
    let (width, height) = (image.width(), image.height());
    if width > SIDE || height > SIDE {
        return Err(ImageError::Limits(LimitError::from_kind(LimitErrorKind::DimensionError)));
    }
    if image.pixel_format().has_black() {
        return Err(wrong("it is in the colours of a printer".into()));
    }
    let mut limits = Limits::no_limits();
    limits.max_alloc = Some(memory);
    limits.reserve(u64::from(width) * u64::from(height) * image.pixel_format().channels() as u64)?;
    image.request_color_encoding(EnumColourEncoding::srgb(RenderingIntent::Relative));
    // It is the right way up already.
    let render = image.render_frame(0).map_err(wrong)?;
    let mut stream = render.stream();
    let mut data = vec![0; width as usize * height as usize * stream.channels() as usize];
    stream.write_to_buffer(&mut data);
    let picture = match stream.channels() {
        1 => image::GrayImage::from_raw(width, height, data).map(Into::into),
        2 => image::GrayAlphaImage::from_raw(width, height, data).map(Into::into),
        3 => image::RgbImage::from_raw(width, height, data).map(Into::into),
        4 => image::RgbaImage::from_raw(width, height, data).map(Into::into),
        _ => None,
    };
    picture.ok_or_else(|| wrong("it has other channels than a picture".into()))
}
