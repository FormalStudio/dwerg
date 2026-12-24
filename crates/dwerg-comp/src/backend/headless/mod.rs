//! A backend without a display. It draws into memory with Mesa's software renderer, at the rate its outputs say.

use std::{collections::BTreeMap, str::FromStr, time::Duration};

use dwerg_anim::Time;
use dwerg_layout::{OutputId, Rect};
use dwerg_render::{Counters, Image, Offscreen, Renderer};
use dwerg_scene::Frame;

use super::{Backend, BackendError, OutputInfo, Schedule, Submission};
use crate::ClockKind;

/// An output that is not there: `1920x1080@120`, with `*2` for a scale and `+notch=200x32` for a notch in the middle
/// of its upper edge, in device pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct HeadlessOutput {
    /// Width and height in device pixels.
    pub size: (i32, i32),
    /// Frames a second.
    pub refresh: i32,
    /// Its scale.
    pub scale: f64,
    /// Width and height of the notch.
    pub notch: Option<(i32, i32)>,
}

impl FromStr for HeadlessOutput {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let wrong = || format!("{text:?} is not like 1920x1080@120*2+notch=200x32");
        let pair = |text: &str| {
            let (w, h) = text.split_once('x')?;
            Some((w.parse().ok().filter(|w| *w > 0)?, h.parse().ok().filter(|h| *h > 0)?))
        };
        let (rest, notch) = match text.split_once("+notch=") {
            Some((rest, notch)) => (rest, Some(pair(notch).ok_or_else(wrong)?)),
            None => (text, None),
        };
        let (rest, scale) = rest.split_once('*').unwrap_or((rest, "1"));
        let (size, refresh) = rest.split_once('@').unwrap_or((rest, "60"));
        Ok(Self {
            size: pair(size).ok_or_else(wrong)?,
            refresh: refresh.parse().ok().filter(|r| (1..=1000).contains(r)).ok_or_else(wrong)?,
            scale: scale.parse().ok().filter(|s| (0.5..=8.).contains(s)).ok_or_else(wrong)?,
            notch,
        })
    }
}

struct Screen {
    info: OutputInfo,
    target: Offscreen,
}

/// Outputs in memory.
pub struct Headless {
    renderer: Renderer,
    screens: BTreeMap<OutputId, Screen>,
    clock: ClockKind,
}

impl Headless {
    /// How long before a frame is seen it is made when the clock is virtual, so that everything a test does within one
    /// period is in the same frame.
    const LATCH: Duration = Duration::from_millis(1);

    /// Outputs named `HEADLESS-1` and so on.
    pub fn open(outputs: &[HeadlessOutput], clock: ClockKind) -> Result<Box<dyn Backend>, BackendError> {
        let mut renderer = Renderer::software()?;
        let mut screens = BTreeMap::new();
        for (output, number) in outputs.iter().zip(1..) {
            let Some(id) = OutputId::new(number) else { continue };
            let notch = output
                .notch
                .map(|(w, h)| Rect::new(f64::from((output.size.0 - w) / 2), 0., f64::from(w), f64::from(h)));
            let info = OutputInfo {
                id,
                name: format!("HEADLESS-{number}"),
                description: format!("Headless {number}"),
                size: output.size,
                millimetres: (0, 0),
                scale: output.scale,
                refresh: output.refresh * 1000,
                builtin: notch.is_some(),
                notch,
            };
            screens.insert(id, Screen { info, target: renderer.offscreen(output.size)? });
        }
        Ok(Box::new(Self { renderer, screens, clock }))
    }

    fn screen(&mut self, output: OutputId) -> Result<(&mut Renderer, &mut Screen), BackendError> {
        let screen = self.screens.get_mut(&output).ok_or(BackendError::NoOutput(output))?;
        Ok((&mut self.renderer, screen))
    }
}

impl Backend for Headless {
    fn outputs(&self) -> Vec<OutputInfo> {
        self.screens.values().map(|screen| screen.info.clone()).collect()
    }

    fn renderer(&mut self) -> &mut Renderer {
        &mut self.renderer
    }

    fn schedule(&self, output: OutputId, now: Time) -> Schedule {
        let period = self.period(output).as_nanos();
        let step = now.since_start().as_nanos() / period + 1;
        let mut shown_at = Time::from_start(Duration::from_nanos((step * period) as u64));
        if self.clock == ClockKind::Real {
            return Schedule { draw_at: now, shown_at };
        }
        if shown_at - now < Self::LATCH {
            shown_at = shown_at + self.period(output);
        }
        Schedule { draw_at: now + ((shown_at - now) - Self::LATCH), shown_at }
    }

    fn submit(&mut self, frame: &Frame) -> Result<(Submission, Counters), BackendError> {
        let (renderer, screen) = self.screen(frame.output)?;
        let drawn = renderer.draw(frame, &mut screen.target)?;
        let submission = if drawn.damage.is_empty() { Submission::Unchanged } else { Submission::Timed };
        Ok((submission, drawn.counters))
    }

    fn capture(&mut self, output: OutputId) -> Result<Image, BackendError> {
        let (renderer, screen) = self.screen(output)?;
        Ok(renderer.read(&mut screen.target)?)
    }

    fn period(&self, output: OutputId) -> Duration {
        let refresh = self.screens.get(&output).map_or(60_000, |screen| screen.info.refresh);
        Duration::from_nanos(1_000_000_000_000 / refresh.max(1) as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_output_is_read_from_text() {
        let output: HeadlessOutput = "3024x1964@120*2+notch=400x64".parse().unwrap();
        assert_eq!(output, HeadlessOutput { size: (3024, 1964), refresh: 120, scale: 2., notch: Some((400, 64)) });
        assert_eq!("800x600".parse::<HeadlessOutput>().unwrap().refresh, 60);
        for wrong in ["", "800", "0x600", "800x600@0", "800x600*0", "800x600+notch=1"] {
            assert!(wrong.parse::<HeadlessOutput>().is_err(), "{wrong}");
        }
    }
}
