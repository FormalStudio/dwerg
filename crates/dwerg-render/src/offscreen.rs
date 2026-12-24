use smithay::backend::renderer::{damage::OutputDamageTracker, gles::GlesTexture};

/// A picture in memory that frames are drawn into, one after the other.
#[derive(Debug)]
pub struct Offscreen {
    pub(crate) texture: GlesTexture,
    pub(crate) tracker: OutputDamageTracker,
    pub(crate) drawn: bool,
}

/// Pixels in main memory: red, green, blue and alpha, a byte each, the upper row first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    /// Pixels in a row.
    pub width: u32,
    /// Rows.
    pub height: u32,
    /// Four bytes for each pixel.
    pub pixels: Vec<u8>,
}
