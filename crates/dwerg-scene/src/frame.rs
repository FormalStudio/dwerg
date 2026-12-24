use dwerg_anim::Time;
use dwerg_layout::{OutputId, Rect};

use crate::{Color, ContentId, Corners, Material, NodeId, Shadow};

/// All there is to draw on an output at one moment. Two equal frames look the same, unless a picture in them changed.
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    /// The output it is for.
    pub output: OutputId,
    /// The moment it shows.
    pub time: Time,
    /// Width and height in device pixels.
    pub size: (i32, i32),
    /// Device pixels in a logical one.
    pub scale: f64,
    /// What shows where no quad is.
    pub background: Color,
    /// The one in front comes first.
    pub quads: Vec<Quad>,
    /// Whether a later frame looks different by itself. When not, no further frame is needed.
    pub moving: bool,
}

/// A rectangle to draw.
#[derive(Clone, Debug, PartialEq)]
pub struct Quad {
    /// The node it comes from. A node has at most one quad of each kind of paint.
    pub node: NodeId,
    /// Where, in device pixels. On whole pixels at rest, anywhere during a motion.
    pub rect: Rect,
    /// Of its corners, in device pixels.
    pub radius: Corners<f64>,
    /// How far in from the left and the right edge it goes from nothing to all, in device pixels.
    pub fade: (f64, f64),
    /// 0 to 1, with that of all its parents.
    pub opacity: f32,
    /// How dark it is, from 0 to 1 for black, with that of all its parents.
    pub shade: f32,
    /// What it is cut off by, the outermost first.
    pub clips: Vec<Clip>,
    /// What to draw.
    pub paint: Paint,
}

/// A rectangle with round corners, in device pixels, outside of which nothing is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Clip {
    /// The rectangle.
    pub rect: Rect,
    /// Of its corners.
    pub radius: Corners<f64>,
}

/// What a quad shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Paint {
    /// The shadow of a rectangle of the quad's size. It reaches beyond the quad.
    Shadow(Shadow),
    /// The surface behind a popup or the panel.
    Material(Material),
    /// One colour.
    Color(Color),
    /// A picture.
    Picture {
        /// Which one.
        id: ContentId,
        /// The piece of it, in the picture's logical pixels.
        source: Rect,
    },
}
