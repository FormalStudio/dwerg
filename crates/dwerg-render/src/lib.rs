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
//! Until WP 1B lands, quads are drawn on whole pixels as plain rectangles: no corners, fades, shadows, borders, blur
//! or shade.
#![warn(missing_docs)]

mod element;
mod offscreen;
mod renderer;

pub use dwerg_scene::{ContentId, Frame, OutputId, Rect, Time};
pub use element::Element;
pub use offscreen::{Image, Offscreen};
pub use renderer::{Counters, DeviceId, Drawn, Error, Picture, Renderer};
