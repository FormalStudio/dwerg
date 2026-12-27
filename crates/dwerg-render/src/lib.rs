//! Turns a sampled [`Frame`] into Smithay render elements and draws them with GLES. Must never know Wayland objects,
//! windows, roles, or why something is where it is.
//!
//! [`Renderer::elements`] is the interface. On a display Smithay's `DrmCompositor` takes that list, decides what goes
//! on a plane and draws the rest. [`Renderer::draw`] is the caller without a display: it draws the list into an
//! [`Offscreen`] picture. Damage is Smithay's in both cases, from the elements' identities and commit counters.
//!
//! Pictures are kept by [`ContentId`] and hold on to their texture until they are replaced or dropped, not until the
//! client's surface is gone. That is what leaves the panel on the screen when the shell dies.
//!
//! A partial redraw gives the bytes of a full one, so a shader's numbers never depend on the rectangle that is drawn.
#![warn(missing_docs)]

mod blur;
mod copy;
mod element;
mod offscreen;
mod picture;
mod pool;
mod pq;
mod rehearsal;
mod renderer;
mod shape;
mod small;
mod tools;

pub use copy::Reading;
pub use dwerg_scene::{ContentId, Frame, NodeId, OutputId, Paint, Rect, Time};
pub use element::Element;
pub use offscreen::{Image, Offscreen};
pub use picture::Picture;
pub use rehearsal::REHEARSAL;
pub use renderer::{Counters, DeviceId, Drawn, Error, Memory, Renderer};
