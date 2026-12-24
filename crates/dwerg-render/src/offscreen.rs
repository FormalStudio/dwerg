use smithay::backend::renderer::{Color32F, damage::OutputDamageTracker, gles::GlesTexture};

use crate::element::Key;

/// A picture in memory that frames are drawn into, one after the other.
#[derive(Debug)]
pub struct Offscreen {
    pub(crate) texture: GlesTexture,
    pub(crate) tracker: OutputDamageTracker,
    /// What is in it. Nothing is asked of the GPU for a frame that is the same.
    pub(crate) shows: Option<Shows>,
}

impl Offscreen {
    /// Has the next frame drawn whole, whatever it shows. For a picture that did not get to where it is seen.
    pub fn forget(&mut self) {
        self.shows = None;
    }
}

/// The elements of a frame, by what tells whether one is different.
#[derive(Debug, PartialEq)]
pub(crate) struct Shows {
    pub(crate) clear: Color32F,
    pub(crate) elements: Vec<Key>,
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
