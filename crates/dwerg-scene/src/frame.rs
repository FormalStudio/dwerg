use std::ops::Range;

use dwerg_anim::Time;
use dwerg_layout::{OutputId, Rect};

use crate::{Blur, Color, ContentId, Corners, NodeId, Shadow};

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
    /// The one in front comes first. What has no pixel on the output, or none inside its clips, is not here.
    pub quads: Vec<Quad>,
    /// The ones that are drawn as one picture, which [`Quad::group`] counts in.
    pub groups: Vec<Group>,
    /// The node that is the pointer, whose quad nothing is in front of but those of its children: an app can draw the pointer
    /// with more than one surface. [`Scene::sample`](crate::Scene::sample) does not know it.
    pub cursor: Option<NodeId>,
    /// The fullscreen window, if there is one. [`Scene::sample`](crate::Scene::sample) does not know it.
    pub fullscreen: Option<Fullscreen>,
    /// Whether a later frame looks different by itself. When not, no further frame is needed.
    pub moving: bool,
}

/// What a display has to know of a window that covers it.
#[derive(Clone, Debug, PartialEq)]
pub struct Fullscreen {
    /// Which of the quads are its own.
    pub quads: Range<usize>,
    /// Whether it is a game.
    pub game: bool,
    /// Whether it asked to be shown at once, in the middle of a refresh.
    pub tears: bool,
    /// Override the display setting while this game fills it.
    pub variable: Option<bool>,
    /// Allow a separate overlay plane.
    pub overlays: bool,
}

/// Quads that follow each other and are drawn as one picture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Group {
    /// The node it comes from.
    pub node: NodeId,
    /// 0 to 1, with that of all its parents. Its quads have their own only.
    pub opacity: f32,
}

/// A rectangle to draw.
#[derive(Clone, Debug, PartialEq)]
pub struct Quad {
    /// The node it comes from.
    pub node: NodeId,
    /// Tells the quads of a node apart, and is the same in every frame.
    pub part: u8,
    /// The group it is drawn in.
    pub group: Option<usize>,
    /// Where, in device pixels. On whole pixels at rest, anywhere during a motion.
    pub rect: Rect,
    /// How large it is drawn against its own size, with that of all its parents. Below 1 in an overview.
    pub zoom: f64,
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
    /// The parts of it that are drawn, in device pixels, or none when all of it is.
    pub region: Option<Vec<Rect>>,
    /// What to draw.
    pub paint: Paint,
}

/// A rectangle with round corners, in device pixels, that cuts off what is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Clip {
    /// The rectangle.
    pub rect: Rect,
    /// Of its corners.
    pub radius: Corners<f64>,
    /// Whether what is outside the rectangle stays, so that only its corners are cut off.
    pub open: bool,
}

/// What a quad shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Paint {
    /// The shadow of a rectangle of the quad's size, in device pixels. It is around the quad and not in it.
    Shadow(Shadow),
    /// What is behind the quad, blurred, and a colour over it.
    Material {
        /// Over the blur.
        color: Color,
        /// In device pixels.
        blur: Blur,
        /// How much of the blur shows, over what is there without it.
        blurred: f32,
    },
    /// A line inside the quad's edge: its colour, and its width in device pixels.
    Hairline(Color, f64),
    /// One colour.
    Color(Color),
    /// A picture.
    Picture {
        /// Which one.
        id: ContentId,
        /// The piece of it, in the picture's logical pixels.
        source: Rect,
    },
    /// A picture and its blurred copy.
    Wallpaper {
        /// Which one.
        id: ContentId,
        /// The piece of it, in the picture's logical pixels.
        source: Rect,
        /// How the copy is made, in device pixels.
        blur: Blur,
        /// How much of the copy shows.
        blurred: f32,
    },
}

impl Frame {
    /// With nothing but a colour.
    pub(crate) fn empty(output: OutputId, time: Time, size: (i32, i32), scale: f64, background: Color) -> Self {
        let (quads, groups) = (Vec::new(), Vec::new());
        Self { output, time, size, scale, background, quads, groups, cursor: None, fullscreen: None, moving: false }
    }
}

/// Left, top, right and bottom.
fn sides(r: Rect) -> (f64, f64, f64, f64) {
    (r.x, r.y, r.x + r.width, r.y + r.height)
}

impl Quad {
    /// The sides of all that is drawn of it without its clips.
    fn reach(&self) -> (f64, f64, f64, f64) {
        let all = sides(self.rect);
        let Paint::Shadow(shadow) = &self.paint else { return all };
        let more = shadow.spread + shadow.reach();
        (all.0 - more, all.1 - more + shadow.offset, all.2 + more, all.3 + more + shadow.offset)
    }

    /// Whether it draws nothing outside of a rectangle, also without its clips.
    pub(crate) fn is_within(&self, rect: Rect) -> bool {
        let (all, rect) = (self.reach(), sides(rect));
        all.0 >= rect.0 && all.1 >= rect.1 && all.2 <= rect.2 && all.3 <= rect.3
    }

    /// Whether any of it is inside its clips and an output of this size.
    pub(crate) fn is_on(&self, size: (i32, i32)) -> bool {
        let mut all = self.reach();
        let output = Rect::new(0., 0., f64::from(size.0), f64::from(size.1));
        for within in self.clips.iter().filter(|clip| !clip.open).map(|clip| clip.rect).chain([output]) {
            let (left, top, right, bottom) = sides(within);
            all = (all.0.max(left), all.1.max(top), all.2.min(right), all.3.min(bottom));
        }
        all.0 < all.2 && all.1 < all.3
    }
}
