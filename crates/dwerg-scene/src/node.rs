use std::sync::Arc;

use dwerg_anim::Motion;
use dwerg_layout::{Level, Point, Rect};

use crate::NodeId;

/// A progress several values follow, made with [`Scene::add_progress`](crate::Scene::add_progress).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ProgressId(pub(crate) u64);

/// A picture the renderer keeps under this number. Whoever makes pictures gives the numbers out and tells the renderer
/// what they are; the scene only passes them on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ContentId(pub u64);

/// One number of a node.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// At rest, or on its way by itself.
    Own(Motion),
    /// Between stops, by a shared progress. The stops rise by their position, and below the first and above the last
    /// one the value stays what it is there. A stop can move as well: a window that is resized while the overview
    /// closes.
    Shared {
        /// What it follows.
        progress: ProgressId,
        /// Positions and values.
        stops: Vec<(f64, Motion)>,
    },
    /// Between stops that are themselves between stops of another progress. The place of a workspace is between the one on
    /// the desktop and the one in the overview, and each of these goes from workspace to workspace.
    Nested {
        /// What it follows.
        progress: ProgressId,
        /// What each of its stops follows.
        inner: ProgressId,
        /// Positions of the first, and for each the positions and values of the second.
        stops: Vec<(f64, Vec<(f64, Motion)>)>,
    },
}

impl Value {
    /// Where it is going, for one that moves by itself; one that follows a progress counts as at its first stop.
    pub fn at_rest(&self) -> f64 {
        let first = |stops: &[(f64, Motion)]| stops.first().map_or(0., |(_, motion)| motion.target());
        match self {
            Self::Own(motion) => motion.target(),
            Self::Shared { stops, .. } => first(stops),
            Self::Nested { stops, .. } => stops.first().map_or(0., |(_, stops)| first(stops)),
        }
    }
}

impl From<f64> for Value {
    fn from(value: f64) -> Self {
        Self::Own(Motion::at(value))
    }
}

/// A rectangle whose four numbers move.
#[derive(Clone, Debug, PartialEq)]
pub struct RectValue {
    /// Left edge.
    pub x: Value,
    /// Upper edge.
    pub y: Value,
    /// Width.
    pub width: Value,
    /// Height.
    pub height: Value,
}

impl From<Rect> for RectValue {
    fn from(r: Rect) -> Self {
        Self { x: r.x.into(), y: r.y.into(), width: r.width.into(), height: r.height.into() }
    }
}

impl RectValue {
    /// Where it is going, for one whose numbers move by themselves; a shared one counts as at 0 there.
    pub fn at_rest(&self) -> Rect {
        Rect::new(self.x.at_rest(), self.y.at_rest(), self.width.at_rest(), self.height.at_rest())
    }

    /// A rectangle that goes from stop to stop by a shared progress.
    pub fn shared(progress: ProgressId, stops: &[(f64, Rect)]) -> Self {
        let pick = |of: fn(&Rect) -> f64| Value::Shared {
            progress,
            stops: stops.iter().map(|(at, r)| (*at, Motion::at(of(r)))).collect(),
        };
        Self { x: pick(|r| r.x), y: pick(|r| r.y), width: pick(|r| r.width), height: pick(|r| r.height) }
    }
}

/// An sRGB colour, not multiplied by its alpha. Each part goes from 0 to 1.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Color {
    /// Red.
    pub r: f32,
    /// Green.
    pub g: f32,
    /// Blue.
    pub b: f32,
    /// Alpha.
    pub a: f32,
}

impl Color {
    /// From 0xAARRGGBB, as the shell protocol writes it.
    pub fn from_argb(argb: u32) -> Self {
        let part = |shift: u32| ((argb >> shift) & 0xff) as f32 / 255.;
        Self { r: part(16), g: part(8), b: part(0), a: part(24) }
    }
}

/// One of something for each corner of a rectangle.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Corners<T> {
    /// Upper left.
    pub top_left: T,
    /// Upper right.
    pub top_right: T,
    /// Lower right.
    pub bottom_right: T,
    /// Lower left.
    pub bottom_left: T,
}

impl<T> Corners<T> {
    /// Something else for each corner, made from what is there.
    pub fn map<U>(&self, mut to: impl FnMut(&T) -> U) -> Corners<U> {
        Corners {
            top_left: to(&self.top_left),
            top_right: to(&self.top_right),
            bottom_right: to(&self.bottom_right),
            bottom_left: to(&self.bottom_left),
        }
    }
}

impl From<f64> for Corners<f64> {
    fn from(all: f64) -> Self {
        Self { top_left: all, top_right: all, bottom_right: all, bottom_left: all }
    }
}

impl From<f64> for Corners<Value> {
    fn from(all: f64) -> Self {
        Corners::<f64>::from(all).map(|radius| Value::from(*radius))
    }
}

/// A colour whose four numbers move.
#[derive(Clone, Debug, PartialEq)]
pub struct ColorValue {
    /// Red.
    pub r: Value,
    /// Green.
    pub g: Value,
    /// Blue.
    pub b: Value,
    /// Alpha.
    pub a: Value,
}

impl From<Color> for ColorValue {
    fn from(c: Color) -> Self {
        let value = |v: f32| f64::from(v).into();
        Self { r: value(c.r), g: value(c.g), b: value(c.b), a: value(c.a) }
    }
}

/// What a node draws in its rectangle, under its children.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Content {
    /// Nothing: it groups its children.
    #[default]
    None,
    /// One colour.
    Color(ColorValue),
    /// A picture, scaled to the rectangle.
    Picture {
        /// Which one.
        id: ContentId,
        /// The piece of it to show, in the picture's logical pixels. It moves in a title that scrolls.
        source: RectValue,
    },
    /// Another node with all that is in it, its upper left corner at that of this one. For what lies across two outputs. It
    /// shows nothing where it is in another one's.
    Same(NodeId),
    /// A picture that covers what is behind it and of which the renderer keeps a blurred copy, made once for each
    /// picture and size. The overview fades between the two.
    Wallpaper {
        /// Which one.
        id: ContentId,
        /// The piece of it to show, in the picture's logical pixels.
        source: Rect,
        /// The radius and brightness of the copy.
        blur: Blur,
        /// How much of the copy shows, from 0 to 1.
        blurred: Value,
    },
}

/// What is behind a node: the look of a popup or the panel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Material {
    /// Over what is behind it.
    pub color: Color,
    /// How what is behind it is blurred, if at all. [`Node::blurred`] says how much of that shows.
    pub blur: Option<Blur>,
    /// A line inside the edge, under the content: its colour and width.
    pub border: Option<(Color, f64)>,
}

/// A blur of what is behind a node.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Blur {
    /// In logical pixels, as in GNOME and in a shadow of CSS: twice the standard deviation.
    pub radius: f64,
    /// Multiplies the blurred picture.
    pub brightness: f32,
}

/// A shadow around a node's rectangle and corners. Nothing of it is drawn inside them. Without blur it is a line
/// outside the edge, as wide as its spread.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shadow {
    /// How far down.
    pub offset: f64,
    /// How soft, as in CSS.
    pub blur: f64,
    /// How much larger than the node, as in CSS.
    pub spread: f64,
    /// Its colour.
    pub color: Color,
}

impl Shadow {
    /// How far it goes beyond its spread. As CSS has it, a blur is twice the standard deviation, and after three of
    /// those nothing is left.
    pub fn reach(&self) -> f64 {
        1.5 * self.blur
    }
}

/// A shadow whose numbers move, for something that is lifted.
#[derive(Clone, Debug, PartialEq)]
pub struct ShadowValue {
    /// How far down.
    pub offset: Value,
    /// How soft, as in CSS.
    pub blur: Value,
    /// How much larger than the node, as in CSS.
    pub spread: Value,
    /// Its colour.
    pub color: ColorValue,
}

impl From<Shadow> for ShadowValue {
    fn from(s: Shadow) -> Self {
        Self { offset: s.offset.into(), blur: s.blur.into(), spread: s.spread.into(), color: s.color.into() }
    }
}

/// Moves and scales a node with its children, after its rectangle is known.
#[derive(Clone, Debug, PartialEq)]
pub struct Transform {
    /// 1 for its own size.
    pub scale: Value,
    /// By how much more it is scaled across and down, for a picture that is shown in another shape than it was drawn in.
    /// Lines, corners and shadows keep theirs.
    pub stretch: (Value, Value),
    /// The point that stays where it is, from 0 to 1 over the rectangle.
    pub origin: Point,
    /// To the right.
    pub x: Value,
    /// Down.
    pub y: Value,
}

impl Default for Transform {
    fn default() -> Self {
        Self {
            scale: 1.0.into(),
            stretch: (1.0.into(), 1.0.into()),
            origin: Point::new(0.5, 0.5),
            x: 0.0.into(),
            y: 0.0.into(),
        }
    }
}

/// Something on an output. Drawn from the back: shadows, material, content, children, hairline.
///
/// At rest its edges are on whole device pixels, a child's counted from its parent, so that a picture is sharp and stays
/// where it is in a window that moves. On the way there it is anywhere, unless it is [`Snap::Whole`].
#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    /// In the coordinates of its parent, before the transform.
    pub rect: RectValue,
    /// Applied to it and its children.
    pub transform: Transform,
    /// Multiplies its own and its children's.
    pub opacity: Value,
    /// How dark it and its children are, from 0 to 1 for black. A window under a modal dialog.
    pub shade: Value,
    /// Of each corner. A window that is clipped has 0 where the app drew its own.
    pub radius: Corners<Value>,
    /// How far in from the left and the right edge its content goes from nothing to all.
    pub fade: (Value, Value),
    /// Whether its children end at its rectangle and corners.
    pub clip: bool,
    /// Whether children that are clipped stay where they are outside the rectangle, so that only its corners are cut off.
    /// For a window whose shadow is a part of its picture.
    pub open: bool,
    /// How far over each side what is in it goes, from the left one, clockwise. What it clips ends there, and so does what
    /// is confined to it. For an app that drew the pixel that an edge of its window goes through.
    pub beyond: [f64; 4],
    /// Whether it ends at its parent's rectangle and corners, while others in the same parent need not.
    pub confined: bool,
    /// Around it, the one in front first.
    pub shadows: Vec<ShadowValue>,
    /// Behind its content.
    pub material: Option<Material>,
    /// How much of the material's blur shows, from 0 for what is behind it as it is to 1.
    pub blurred: Value,
    /// The parts of it that have the material, in its own coordinates, or none when all of it has.
    pub region: Option<Arc<[Rect]>>,
    /// In it.
    pub content: Content,
    /// A line inside the edge, over content and children: its colour and width.
    pub hairline: Option<(Color, f64)>,
    /// Whether an opacity below 1 is that of all of it as one picture, so that what is behind something in it does not
    /// show through. Costs a pass while it is not 1. One inside another is part of the outer one.
    pub group: bool,
    /// How it rests on whole pixels.
    pub snap: Snap,
    /// What it is in front of among its parent's children. After a change, [`Scene::restack`](crate::Scene::restack)
    /// puts it there.
    pub level: Level,
    /// Whether [`Scene::hit`](crate::Scene::hit) finds it.
    pub input: bool,
    /// How far around its rectangle it finds the shadow, whatever `input` says. The border of a window.
    pub reach: f64,
    /// Whether it and its children are drawn.
    pub visible: bool,
}

/// What of a node is on whole pixels while it rests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Snap {
    /// Nothing, and nothing of its children. What a hand carries.
    Off,
    /// Its upper left corner and its size, so it is as large in one place as in another. A window that floats.
    Size,
    /// The same, but the right or the lower edge in place of the left or the upper one. A window whose other border is
    /// pulled, so that this one stays.
    SizeFrom {
        /// The right edge.
        right: bool,
        /// The lower edge.
        bottom: bool,
    },
    /// Each edge, so that two that touch still do. A window beside another, and the parts of one.
    #[default]
    Edges,
    /// The same, and on the way there as well: every edge goes in steps of a pixel, and one that moves without a change of
    /// its size keeps its pixels. Windows that move beside each other, with nothing seen between them.
    Whole,
}

impl Node {
    /// A plain node with this content.
    pub fn new(rect: impl Into<RectValue>, content: Content) -> Self {
        Self {
            rect: rect.into(),
            transform: Transform::default(),
            opacity: 1.0.into(),
            shade: 0.0.into(),
            radius: 0.0.into(),
            fade: (0.0.into(), 0.0.into()),
            clip: false,
            open: false,
            beyond: [0.; 4],
            confined: false,
            shadows: Vec::new(),
            material: None,
            blurred: 1.0.into(),
            region: None,
            content,
            hairline: None,
            group: false,
            snap: Snap::Edges,
            level: Level::Normal,
            input: false,
            reach: 0.,
            visible: true,
        }
    }
}
