//! The picture of a user, made from any picture.

use std::{
    io::{Cursor, Write},
    path::Path,
};

use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, imageops::FilterType};
use tempfile::NamedTempFile;

use crate::Error;

/// AccountsService takes no file of more than a MiB, which so many pixels are not even when nothing of them can be packed.
const SIDE: u32 = 480;

/// A square picture that is small enough to keep for a user.
#[derive(Clone, PartialEq, Eq)]
pub struct Avatar(Vec<u8>);

impl Avatar {
    /// The middle of the picture in a file: a PNG, JPEG or WebP. It reads and draws, so it belongs on a thread that may wait.
    pub fn from_file(file: &Path) -> Result<Self, Error> {
        let wrong = |error: image::ImageError| Error::NoPicture(error.to_string());
        let mut decoder = ImageReader::open(file)?.with_guessed_format()?.into_decoder().map_err(wrong)?;
        // A camera writes down how it was held, and turns nothing.
        let turn = decoder.orientation().map_err(wrong)?;
        let mut picture = DynamicImage::from_decoder(decoder).map_err(wrong)?;
        picture.apply_orientation(turn);
        let side = picture.width().min(picture.height());
        let (left, top) = ((picture.width() - side) / 2, (picture.height() - side) / 2);
        let mut square = picture.crop_imm(left, top, side, side);
        if side > SIDE {
            square = square.resize_exact(SIDE, SIDE, FilterType::Lanczos3);
        }
        let mut png = Cursor::new(Vec::new());
        // Sixteen bits for a colour would be twice as large.
        DynamicImage::from(square.into_rgba8()).write_to(&mut png, ImageFormat::Png).map_err(wrong)?;
        Ok(Self(png.into_inner()))
    }

    /// The picture, as the bytes of a PNG.
    pub fn png(&self) -> &[u8] {
        &self.0
    }

    /// A file with it, for as long as this is kept.
    pub(super) fn file(&self) -> Result<NamedTempFile, Error> {
        let mut file = NamedTempFile::new()?;
        file.write_all(&self.0)?;
        Ok(file)
    }
}

impl std::fmt::Debug for Avatar {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Avatar({} bytes)", self.0.len())
    }
}
