//! Extra Brightness follows the panel's presentation clock, even when the desktop is still.

use std::time::Duration;

use dwerg_anim::Time;
use dwerg_layout::OutputId;
use dwerg_protocol::server::dwerg_desktop_v1::DwergDesktopV1;
use smithay::reexports::wayland_server::Resource;

use crate::State;

#[derive(Default)]
pub(super) struct Brightness {
    panel: Option<OutputId>,
    on: bool,
    fade: Option<Fade>,
    retries: usize,
    retry: Option<crate::TimerId>,
}

struct Fade {
    start: Duration,
    from: f32,
}

impl Brightness {
    // Hardware retaining PQ is not permission to boost a new shell's backlight.
    fn refused(&mut self, retained: bool) -> Option<Duration> {
        self.fade = None;
        self.on &= retained;
        if !retained || self.on || self.retry.is_some() {
            return None;
        }
        let delay = *[50, 200, 800, 3200].get(self.retries)?;
        self.retries += 1;
        Some(Duration::from_millis(delay))
    }

    fn level(&self, at: Duration) -> (f32, bool) {
        let target = if self.on { 1. } else { 0. };
        let Some(fade) = &self.fade else { return (target, false) };
        let t = at.saturating_sub(fade.start).as_secs_f32() / 0.6;
        if t >= 1. {
            return (target, false);
        }
        (target + (fade.from - target) * (1. - t).powi(2), true)
    }

    fn set(&mut self, on: bool, at: Duration, instant: bool) {
        if self.on != on || instant {
            let from = self.level(at).0;
            self.fade = (!instant).then_some(Fade { start: at, from });
            self.on = on;
        }
    }
}

// The extension eases the display gain in gamma space. The renderer takes linear white in nits.
fn white(level: f32) -> f32 {
    let peak = (1600_f32 / 600.).powf(1. / 2.2);
    (600. * (1. + level * (peak - 1.)).powf(2.2)).clamp(600., 1600.)
}

impl State {
    pub(super) fn send_brightness(&self, to: &DwergDesktopV1) {
        if to.version() >= 4 {
            let b = &self.shell.brightness;
            to.extra_brightness(b.panel.is_some().into(), b.on.into());
        }
    }

    fn tell_brightness(&self) {
        self.shell_desktops().for_each(|to| self.send_brightness(to));
    }

    pub(crate) fn boost_capability_changed(&mut self) {
        let panel = self.backend.extra_brightness_output();
        let b = &mut self.shell.brightness;
        if b.panel != panel {
            let old = b.panel;
            if let Some(timer) = b.retry.take() {
                self.cancel(timer);
            }
            if let Some(old) = old {
                self.backend.set_extra_brightness(old, None);
                self.redraw(old);
            }
            self.shell.brightness = Brightness { panel, ..Default::default() };
            self.tell_brightness();
        }
    }

    pub(crate) fn boost_panel(&mut self, on: bool) {
        let on = on && !self.is_ending();
        if let Some(timer) = self.shell.brightness.retry.take() {
            self.cancel(timer);
        }
        self.shell.brightness.retries = 0;
        if let Some(panel) = self.shell.brightness.panel {
            let instant = self.settings.motion.reduced || self.shell.desktops.is_empty() || self.is_ending();
            let at = self.now().since_start();
            self.shell.brightness.set(on, at, instant);
            // An instant return to SDR has no fade to drive its last frame.
            if instant && !on && !self.backend.set_extra_brightness(panel, None) {
                self.panel_refused(panel, true);
                return;
            }
            self.redraw(panel);
        }
        self.tell_brightness();
    }

    pub(crate) fn panel_frame(&mut self, output: OutputId, at: Time) -> bool {
        let b = &mut self.shell.brightness;
        if b.panel != Some(output) || (!b.on && b.fade.is_none()) {
            return false;
        }
        let (level, moving) = b.level(at.since_start());
        if !moving {
            b.fade = None;
        }
        let nits = (moving || b.on).then(|| white(level));
        if !self.backend.set_extra_brightness(output, nits) {
            let retained = self.backend.extra_brightness_failed(output).unwrap_or(!b.on);
            self.panel_refused(output, retained);
            return false;
        }
        moving
    }

    pub(crate) fn panel_refused(&mut self, output: OutputId, retained: bool) {
        let b = &mut self.shell.brightness;
        if b.panel == Some(output) {
            let retry = b.refused(retained);
            if retained && !b.on {
                // Keep the correct encoding at normal white until the next modeset.
                self.backend.set_extra_brightness(output, Some(600.));
            }
            if let Some(wait) = retry {
                let timer = self.after(wait, move |state| {
                    state.shell.brightness.retry = None;
                    if state.backend.set_extra_brightness(output, None) {
                        state.redraw(output);
                    } else {
                        state.panel_refused(output, true);
                    }
                });
                self.shell.brightness.retry = Some(timer);
            }
            self.tell_brightness();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refusing_sdr_never_enables_a_replacement_shell_and_retries_stop() {
        let mut b = Brightness::default();
        for delay in [50, 200, 800, 3200] {
            assert_eq!(b.refused(true), Some(Duration::from_millis(delay)));
            assert!(!b.on);
        }
        assert_eq!(b.refused(true), None);
        b.set(true, Duration::ZERO, false);
        assert_eq!(b.refused(false), None);
        assert!(!b.on);
        assert_eq!(b.level(Duration::ZERO), (0., false));
    }

    #[test]
    fn ease_the_gain_before_converting_to_linear_white() {
        let mut b = Brightness::default();
        b.set(true, Duration::ZERO, false);
        assert_eq!(b.level(Duration::ZERO), (0., true));
        assert_eq!(b.level(Duration::from_millis(300)), (0.75, true));
        assert_eq!(b.level(Duration::from_millis(600)), (1., false));
        assert_eq!(white(0.), 600.);
        assert!((white(1.) - 1600.).abs() < 0.001);
        assert!(white(0.75) < 1350.);
    }

    #[test]
    fn reversing_continues_from_the_same_white_and_reduced_motion_settles_at_once() {
        let mut b = Brightness::default();
        let halfway = Duration::from_millis(300);
        b.set(true, Duration::ZERO, false);
        b.set(true, halfway, false);
        b.set(false, halfway, false);
        assert_eq!(b.level(halfway), (0.75, true));
        assert_eq!(b.level(halfway * 3), (0., false));
        b.set(true, halfway, true);
        assert_eq!(b.level(halfway), (1., false));
        b.set(false, halfway, true);
        assert_eq!(b.level(halfway), (0., false));
    }
}
