//! The magnifier. An output is sampled as ever and its frame made larger around a point, so all that is in it is larger:
//! windows, layer surfaces, the shell and the pointer. Places on the desktop stay what they are, and with that everything
//! that hands do but a touch, which is where the finger is on the glass. What programs capture is not larger.

use std::collections::BTreeMap;

use dwerg_layout::{OutputId, Point, Rect, Size};
use dwerg_protocol::server::dwerg_desktop_v1::DwergDesktopV1;
use dwerg_scene::Frame;
use dwerg_settings::ZoomFollow;
use smithay::reexports::wayland_server::Resource as _;

use crate::State;

/// The most there is.
const MOST: f64 = 20.;

/// How much larger one press of a key makes it, or one click of a wheel.
const STEP: f64 = 1.25;

/// How far two fingers go for the same, in logical pixels.
const WAY: f64 = 50.;

/// How near the pointer comes to the edge before it pushes the view on, in pixels of the larger picture.
const EDGE: f64 = 32.;

/// The zoom of each output.
#[derive(Default)]
pub(super) struct Zoom {
    /// Those that have another one than the settings say.
    levels: BTreeMap<OutputId, f64>,
    /// The point in the upper left corner, in the output's own logical pixels.
    from: BTreeMap<OutputId, Point>,
}

/// What has to be in the upper left corner for a pointer at this place of an output, when `before` was.
fn aim(follow: ZoomFollow, at: Point, size: Size, zoom: f64, before: Point) -> Point {
    let along = |at: f64, whole: f64, before: f64| {
        let seen = whole / zoom;
        let from = match follow {
            // The pointer is over the same pixel of the display as without zoom.
            ZoomFollow::Proportional => at * (1. - 1. / zoom),
            ZoomFollow::Centered => at - seen / 2.,
            ZoomFollow::Push => {
                let edge = (EDGE / zoom).min(seen / 4.);
                before.clamp(at + edge - seen, at - edge)
            }
        };
        from.clamp(0., whole - seen)
    };
    Point::new(along(at.x, size.width, before.x), along(at.y, size.height, before.y))
}

impl State {
    /// How many times larger an output shows everything.
    pub(crate) fn zoom_of(&self, output: OutputId) -> f64 {
        let settings = &self.settings.accessibility;
        let set = if settings.zoom { settings.zoom_factor } else { 1. };
        self.a11y.zoom.levels.get(&output).copied().unwrap_or(set)
    }

    /// The zoom of an output and the point in its upper left corner, or none without zoom.
    fn view(&self, output: OutputId) -> Option<(f64, Point)> {
        let zoom = self.zoom_of(output);
        let size = self.outputs.rect(output).filter(|_| zoom > 1.)?.size();
        let most = 1. - 1. / zoom;
        let middle = Point::new(size.width * most / 2., size.height * most / 2.);
        let from = self.a11y.zoom.from.get(&output).copied().unwrap_or(middle);
        // The output can have become smaller.
        Some((zoom, Point::new(from.x.min(size.width * most), from.y.min(size.height * most))))
    }

    /// The settings name another zoom. `anew` says that they turn it on or off, which counts for every output.
    pub(super) fn zoom_is_set(&mut self, anew: bool) {
        if anew {
            self.a11y.zoom.levels.clear();
        }
        self.outputs.ids().into_iter().for_each(|output| self.tell_zoom(output));
        self.view_follows();
        self.redraw_all();
    }

    /// Turns the zoom of the output with the pointer on or off.
    pub(crate) fn toggle_zoom(&mut self) {
        let Some(output) = self.output_in_use() else { return };
        let zoom = if self.zoom_of(output) > 1. { 1. } else { self.settings.accessibility.zoom_factor };
        self.set_zoom(output, zoom);
    }

    /// Goes nearer by so many steps, or away.
    pub(crate) fn zoom_by(&mut self, steps: f64) {
        let Some(output) = self.output_in_use() else { return };
        let zoom = self.zoom_of(output) * STEP.powf(steps);
        // What is as good as none is none, so that nothing is drawn unsharp for it.
        self.set_zoom(output, if zoom < 1.01 { 1. } else { zoom.min(MOST) });
    }

    fn set_zoom(&mut self, output: OutputId, zoom: f64) {
        if self.zoom_of(output) == zoom {
            return;
        }
        self.a11y.zoom.levels.insert(output, zoom);
        self.tell_zoom(output);
        self.view_follows();
        self.redraw(output);
    }

    /// The pointer moved, or the zoom of its output is another one. The others stay where they are.
    pub(crate) fn view_follows(&mut self) {
        let Some(output) = self.output_in_use() else { return };
        let Some(((zoom, before), rect)) = self.view(output).zip(self.outputs.rect(output)) else { return };
        let pointer = self.pointer();
        let at = Point::new(pointer.x - rect.x, pointer.y - rect.y);
        let from = aim(self.settings.accessibility.zoom_follow, at, rect.size(), zoom, before);
        if self.a11y.zoom.from.insert(output, from) != Some(from) {
            self.redraw(output);
        }
    }

    /// The place on the desktop that is shown where a finger is.
    pub(crate) fn below_finger(&self, at: Point) -> Point {
        let view = || {
            let output = self.output_at(at)?;
            Some((self.view(output)?, self.outputs.rect(output)?))
        };
        let Some(((zoom, from), rect)) = view() else { return at };
        Point::new(rect.x + from.x + (at.x - rect.x) / zoom, rect.y + from.y + (at.y - rect.y) / zoom)
    }

    /// The frame of a display as it is shown when that is not as it was sampled. `shows` is the output that it is of.
    pub(crate) fn magnified(&self, shows: OutputId, frame: &Frame) -> Option<Frame> {
        let (zoom, from) = self.view(shows)?;
        let all = Rect::new(0., 0., frame.size.0.into(), frame.size.1.into());
        let place = if frame.output == shows { all } else { self.scene.place_onto(shows, frame.size)? };
        Some(frame.clone().magnified(zoom, from, place))
    }

    /// Something scrolled with Super held. With Alt as well that is for the zoom, and without it on an output that is
    /// zoomed in on. Says whether it was.
    pub(crate) fn zoom_scrolls(&mut self, turned: Option<f64>, by: Option<f64>, natural: bool) -> bool {
        let Some(held) = self.seats.keyboard_handle().map(|keyboard| keyboard.modifier_state()) else { return false };
        let zoomed = self.output_in_use().is_some_and(|output| self.zoom_of(output) > 1.);
        if !held.logo || held.ctrl || held.shift || !(held.alt || zoomed) {
            return false;
        }
        let steps = match (turned, by) {
            (Some(turned), _) => turned / crate::input::CLICK,
            // The end of it is for whoever has the beginning.
            (None, Some(by)) if by != 0. => by / WAY,
            _ => return false,
        };
        // Up goes nearer, whichever way the content goes.
        self.zoom_by(if natural { steps } else { -steps });
        true
    }

    fn tell_zoom(&self, output: OutputId) {
        self.shell_desktops().for_each(|to| self.send_zoom(to, output));
    }

    pub(crate) fn send_zoom(&self, to: &DwergDesktopV1, output: OutputId) {
        if to.version() >= 11 {
            to.zoom(output.raw(), self.zoom_of(output));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: Size = Size { width: 800., height: 600. };

    #[test]
    fn the_pointer_stays_over_its_pixel() {
        for zoom in [1.25, 2., 7.] {
            for at in [(0., 0.), (100., 599.), (400., 300.), (800., 600.)] {
                let from = aim(ZoomFollow::Proportional, Point::new(at.0, at.1), SIZE, zoom, Point::default());
                assert!(((at.0 - from.x) * zoom - at.0).abs() < 1e-9 && ((at.1 - from.y) * zoom - at.1).abs() < 1e-9);
            }
        }
    }

    #[test]
    fn a_centered_pointer_leaves_the_middle_only_at_the_edges() {
        let from = |x, y| aim(ZoomFollow::Centered, Point::new(x, y), SIZE, 2., Point::default());
        assert_eq!(from(400., 300.), Point::new(200., 150.));
        assert_eq!(from(10., 590.), Point::new(0., 300.));
    }

    #[test]
    fn a_view_stands_still_until_it_is_pushed() {
        let from = |x, y, before| aim(ZoomFollow::Push, Point::new(x, y), SIZE, 2., before);
        let before = Point::new(200., 150.);
        for (x, y) in [(300., 200.), (584., 434.), (216., 166.)] {
            assert_eq!(from(x, y, before), before);
        }
        assert_eq!(from(604., 300., before), Point::new(220., 150.));
        assert_eq!(from(206., 300., before), Point::new(190., 150.));
        assert_eq!(from(800., 0., before), Point::new(400., 0.));
    }
}
