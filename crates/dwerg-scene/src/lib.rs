//! What is on the screens, as a tree whose numbers are functions of time. Must never know Wayland, a GPU, whose
//! picture it shows, or what has changed inside one.
//!
//! [`Scene`] keeps [`Node`]s. Each number of a node is a [`Value`]: at rest, on its way by a
//! [`Motion`](dwerg_anim::Motion), or in between stops by a progress it shares with others, which is how windows, dash
//! and panel follow one finger. [`Scene::sample`] works all of it out for the moment an output's next frame is seen
//! and returns a [`Frame`], a flat list of [`Quad`]s in device pixels.
//!
//! Damage is not here. `dwerg-render` hands Smithay one render element for each quad, and Smithay finds the damage for
//! a texture as well as for a display's planes.
#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod carried;
mod frame;
mod magnify;
mod node;
mod progress;
mod scene;

pub use carried::Carried;
pub use dwerg_anim::{Motion, Time};
pub use dwerg_layout::{Level, OutputId, Point, Rect, Size};
pub use frame::{Clip, Frame, Fullscreen, Group, Paint, Quad};
pub use node::{
    Blur, Color, ColorValue, Content, ContentId, Corners, Material, Node, ProgressId, RectValue, Shadow, ShadowValue,
    Snap, Transform, Value,
};
pub use scene::{Audience, NodeId, Replacement, Scene};
