//! Wheels and scrolling fingers: how far that goes, for the device and for the app under the pointer, and the wheel that
//! goes through the workspaces.

use std::time::Duration;

use dwerg_anim::Time;
use dwerg_settings::Action;
use smithay::{
    backend::input::{Axis, AxisRelativeDirection, AxisSource},
    input::pointer::AxisFrame,
};

use crate::State;

/// What a wheel counts for one click.
pub(crate) const CLICK: f64 = 120.;
/// How far one scrolls, in logical pixels.
const STEP: f64 = 10.;
/// How long the wheel does nothing after it went on by a workspace.
const NEXT: Duration = Duration::from_millis(150);

/// Something scrolled, to the right and down.
#[derive(Clone, Copy, Debug)]
pub struct Scroll {
    /// What scrolled.
    pub source: AxisSource,
    /// Logical pixels. At 0 the fingers have stopped.
    pub by: [Option<f64>; 2],
    /// For a wheel in place of that, 120ths of a click.
    pub turned: [f64; 2],
    /// How much farther that goes than usual.
    pub speed: f64,
    /// The content goes the way of the fingers.
    pub natural: bool,
}

/// What is left of a wheel's way.
#[derive(Debug, Default)]
pub(super) struct Wheel {
    /// What was too little to tell apps of, in 120ths of a click.
    rest: [f64; 2],
    /// The way to the next workspace.
    toward: f64,
    /// When it went to one.
    went: Option<Time>,
}

impl State {
    /// Scrolls what is under the pointer.
    pub(crate) fn scroll(&mut self, scroll: Scroll) {
        self.look_below_pointer();
        let turned = (scroll.source == AxisSource::Wheel).then_some(scroll.turned[1]);
        if self.zoom_scrolls(turned, scroll.by[1], scroll.natural) {
            return;
        }
        if scroll.source == AxisSource::Wheel && self.wheel_through_workspaces(scroll.turned[1]) {
            return;
        }
        let speed = scroll.speed * self.scroll_speed_here(scroll.source);
        let mut frame = AxisFrame::new(self.input_time()).source(scroll.source);
        for (i, axis) in [Axis::Horizontal, Axis::Vertical].into_iter().enumerate() {
            if scroll.source == AxisSource::Wheel {
                let turned = scroll.turned[i] * speed;
                if turned == 0. {
                    continue;
                }
                let rest = &mut self.input.wheel.rest[i];
                let all = turned + if *rest * turned > 0. { *rest } else { 0. };
                let whole = all.trunc();
                *rest = all - whole;
                frame = frame.value(axis, turned / CLICK * STEP);
                if whole != 0. {
                    frame = frame.v120(axis, whole as i32);
                }
            } else {
                match scroll.by[i] {
                    Some(0.) => frame = frame.stop(axis),
                    Some(by) => frame = frame.value(axis, by * speed),
                    None => continue,
                }
            }
            if scroll.natural {
                frame = frame.relative_direction(axis, AxisRelativeDirection::Inverted);
            }
        }
        self.pointer_axis(frame);
    }

    /// The factor of the app under the pointer.
    fn scroll_speed_here(&self, source: AxisSource) -> f64 {
        let app = || {
            let surface = self.seats.pointer_handle()?.current_focus()?;
            let window = self.xdg.window(&self.base_of(&surface))?;
            let settings = self.settings.apps.get(&self.xdg.info(window).app_id)?;
            let device = match source {
                AxisSource::Finger => settings.touchpad_scroll_speed,
                AxisSource::Wheel | AxisSource::WheelTilt | AxisSource::Continuous => settings.mouse_scroll_speed,
            };
            device.or(settings.scroll_speed)
        };
        app().unwrap_or(1.)
    }

    /// With Super held a wheel goes from workspace to workspace. True when it does.
    fn wheel_through_workspaces(&mut self, turned: f64) -> bool {
        let held = self.seats.keyboard_handle().is_some_and(|keyboard| keyboard.modifier_state().logo);
        if !held || !self.may_act(Action::WorkspaceNext) {
            self.input.wheel.toward = 0.;
            return false;
        }
        let now = self.hand_time();
        let wheel = &mut self.input.wheel;
        if wheel.went.is_some_and(|went| now - went < NEXT) {
            return true;
        }
        wheel.toward += turned;
        if wheel.toward.abs() >= CLICK {
            let next = wheel.toward > 0.;
            (wheel.toward, wheel.went) = (0., Some(now));
            self.act_for_hands(if next { Action::WorkspaceNext } else { Action::WorkspacePrevious });
        }
        true
    }
}
