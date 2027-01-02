//! What the displays did since the start, for `dwerg-session report`. It is counted all the time and written when it is asked
//! for with `SIGUSR1`, to `dwerg-displays.json` in `$XDG_RUNTIME_DIR`.

use std::{
    collections::{BTreeMap, VecDeque},
    io,
    path::PathBuf,
    time::Duration,
};

use dwerg_comp::{Timings, surface::Found};
use dwerg_render::{DeviceId, Time};
use serde::Serialize;

use crate::vrr::Refusal;

/// Of what happens now and then, as many of the last ones are kept.
const LAST: usize = 200;

#[derive(Default, Serialize)]
pub struct Report {
    pub driver: String,
    /// Whether the main thread had the right to go before all ordinary ones.
    pub realtime: bool,
    /// By the name of the connector.
    pub displays: BTreeMap<String, Display>,
    pub steps: VecDeque<Step>,
    pub gaps: VecDeque<Gap>,
    /// The name of each open card, by its number in `copies`.
    pub cards: BTreeMap<u32, String>,
    /// How pictures went from one card to another, and which pitches were read right.
    pub copies: Vec<Found>,
    /// The mode that is set at the moment on each card, or was last: of which display, from when, and until when.
    #[serde(skip)]
    setting: BTreeMap<DeviceId, (String, Time, Option<Time>)>,
}

/// What a display showed in the mode it has.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Display {
    pub mode: String,
    /// What the monitor says it takes, or nothing when it takes no HDR.
    pub hdr: Option<Hdr>,
    pub frames: u64,
    /// Those that were seen later than planned.
    pub missed: u64,
    /// Those of them that were ready in time, on a display that takes frames at steps and not at each.
    pub refused: u64,
    /// Those with a variable rate.
    pub variable: u64,
    /// Why it did not vary when it was last tried.
    pub variable_refused: Option<Refusal>,
    /// How often it was shown its picture again, for a game below its lowest rate.
    pub repeated: u64,
    /// Those frames of such a game that waited for the end of a refresh without a new picture.
    pub behind_repeat: u64,
    /// Frames by what became of the pointer: `Plane`, or why it was drawn.
    pub pointer: BTreeMap<String, u64>,
    /// Frames by the rows of what ends scanout.
    pub scanout: BTreeMap<String, u64>,
    /// Where the time of the last frames went.
    pub timings: Timings,
}

/// The HDR a monitor takes, from its EDID. The light is in candela to the square metre, or 0.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Hdr {
    pub pq: bool,
    pub hlg: bool,
    pub brightest: f32,
    pub brightest_all_over: f32,
    pub darkest: f32,
}

/// A part of a change of the displays.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum What {
    /// The monitor was asked what it is.
    Probe,
    Preparation,
    /// From the commit that sets the mode until its picture is seen.
    Link,
    /// It was gone for so long.
    Loss,
    /// The other displays gave up their overlay planes to make room for it.
    Room,
    /// A frame of it was refused.
    Refusal,
}

#[derive(Debug, Serialize)]
pub struct Step {
    /// Seconds since the machine was started.
    at: f64,
    display: String,
    what: What,
    milliseconds: f64,
    error: Option<String>,
}

/// A display that stays showed nothing new while another one was given a mode.
#[derive(Debug, Serialize)]
pub struct Gap {
    at: f64,
    display: String,
    /// The one that was given a mode.
    during: String,
    /// How much later than planned the frame was seen.
    milliseconds: f64,
    /// How long the kernel kept the thread that handed it over. Close to the whole, the picture stood still in that call.
    /// Otherwise the driver has set the display anew.
    call: f64,
}

fn seconds(at: Time) -> f64 {
    at.since_start().as_secs_f64()
}

fn milliseconds(time: Duration) -> f64 {
    time.as_secs_f64() * 1000.
}

fn keep<T>(list: &mut VecDeque<T>, new: T) {
    if list.len() == LAST {
        list.pop_front();
    }
    list.push_back(new);
}

impl Report {
    pub fn of(driver: String) -> Self {
        Self { driver, ..Default::default() }
    }

    pub fn step(&mut self, at: Time, name: &str, what: What, took: Duration, error: Option<String>) {
        tracing::info!(output = name, ?what, ?took, error, "a step of a change of the displays");
        let step = Step { at: seconds(at), display: name.into(), what, milliseconds: milliseconds(took), error };
        keep(&mut self.steps, step);
    }

    /// A display is about to get a mode, or to be switched off.
    pub fn sets(&mut self, device: DeviceId, name: &str, at: Time) {
        self.setting.insert(device, (name.into(), at, None));
    }

    pub fn has_set(&mut self, device: DeviceId, at: Time) {
        self.setting.get_mut(&device).into_iter().for_each(|(_, _, end)| *end = Some(at));
    }

    /// A frame of a display was seen, which was begun and planned for these times. The call that handed it over took this
    /// long.
    pub fn seen(&mut self, name: &str, began: Time, planned: Time, at: Time, period: Duration, call: Duration) {
        // The locks of a card are its own, but the thread that hands frames over is one for all.
        let beside = |(during, from, until): &&(String, Time, Option<Time>)| {
            during != name && *from <= at && until.is_none_or(|until| until >= began)
        };
        let Some((during, ..)) = self.setting.values().find(beside).filter(|_| at > planned + period * 3 / 2) else {
            return;
        };
        let late = at - planned;
        tracing::warn!(output = name, during, ?late, ?call, driver = self.driver, "a display that stays stood still");
        let gap = Gap {
            at: seconds(at),
            display: name.into(),
            during: during.clone(),
            milliseconds: milliseconds(late),
            call: milliseconds(call),
        };
        keep(&mut self.gaps, gap);
    }

    pub fn write(&self) -> io::Result<PathBuf> {
        let dir = std::env::var_os("XDG_RUNTIME_DIR").ok_or_else(|| io::Error::other("no XDG_RUNTIME_DIR"))?;
        let path = PathBuf::from(dir).join("dwerg-displays.json");
        let new = path.with_extension("new");
        std::fs::write(&new, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(new, &path)?;
        Ok(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_late_frame_is_a_gap_only_beside_a_display_that_gets_a_mode() {
        let ms = |ms: u64| Time::from_start(Duration::from_millis(ms));
        let period = Duration::from_millis(10);
        let mut report = Report::default();
        let seen = |report: &mut Report, name: &str, planned: u64, at: u64| {
            report.seen(name, ms(planned - 5), ms(planned), ms(at), period, Duration::ZERO);
            report.gaps.len()
        };
        assert_eq!(seen(&mut report, "A", 100, 180), 0, "no mode is set");
        report.sets(DeviceId(0), "B", ms(200));
        assert_eq!(seen(&mut report, "A", 210, 220), 0, "one refresh late is a missed frame");
        assert_eq!(seen(&mut report, "B", 210, 290), 0, "the one that gets it");
        assert_eq!(seen(&mut report, "A", 220, 290), 1);
        report.has_set(DeviceId(0), ms(300));
        assert_eq!(seen(&mut report, "A", 304, 400), 2, "it was begun before the end");
        assert_eq!(seen(&mut report, "A", 410, 500), 2);
        assert_eq!((report.gaps[0].milliseconds, report.gaps[0].during.as_str()), (70., "B"));
    }
}
