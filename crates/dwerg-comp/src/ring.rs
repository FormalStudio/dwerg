//! The last seconds of frames of an output, for `dwerg-session report` and later the game panel. Nothing in it says whose
//! windows they are, or which key was pressed when (`docs/design/games.md`, "The last seconds of frames").

use std::{cmp::Reverse, time::Duration};

use dwerg_anim::Time;
use serde::{Deserialize, Serialize};

use crate::scanout::Scanout;

/// How many frames are kept: 34 seconds at 240 Hz.
const FRAMES: usize = 8192;

/// Of the longest gaps, as many are in the report.
const GAPS: usize = 20;

/// A frame that was seen. Its times are nanoseconds of the clock.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Record {
    /// When the first change came in that it shows.
    pub changed: u64,
    pub began: u64,
    pub handed: u64,
    /// The GPU was done.
    pub drawn: u64,
    pub planned: u64,
    pub seen: u64,
    /// How long before its beginning a hand did something, in microseconds, while one waits.
    pub since_input: Option<u32>,
    pub scanout: Scanout,
    /// Whether the fullscreen window has a new picture in it.
    pub fresh: bool,
    pub panel: bool,
    /// It was seen from the middle of a refresh on.
    pub tore: bool,
    pub click_us: u32,
}

const _: () = assert!(size_of::<Record>() == 64);

pub(crate) fn nanos(at: Time) -> u64 {
    at.since_start().as_nanos() as u64
}

/// The last frames of an output. Its memory is there from the start, so that a frame takes none.
pub(crate) struct Ring {
    records: Vec<Record>,
    /// Where the next one goes once it is full, which is where the oldest one is.
    next: usize,
}

impl Default for Ring {
    fn default() -> Self {
        Self { records: Vec::with_capacity(FRAMES), next: 0 }
    }
}

impl Ring {
    pub fn push(&mut self, record: Record) {
        if self.records.len() < FRAMES {
            self.records.push(record);
        } else {
            self.records[self.next] = record;
            self.next = (self.next + 1) % FRAMES;
        }
    }

    pub fn last(&self) -> Option<&Record> {
        self.records[..self.next].last().or(self.records.last())
    }

    /// From the oldest to the newest.
    pub(crate) fn iter(&self) -> impl Iterator<Item = &Record> {
        self.records[self.next..].iter().chain(&self.records[..self.next])
    }

    pub fn timings(&self, now: Time) -> Timings {
        let mut before = None;
        let gap = |record: &Record| {
            // What came in while the frame before was still on its way had to wait for that one, and is part of its gap.
            let from = before.replace(record.seen).map_or(record.changed, |seen| record.changed.max(seen));
            Gap {
                seconds_ago: ms(nanos(now), record.seen) / 1000.,
                milliseconds: ms(record.seen, from),
                waited: ms(record.began, from),
                thread: ms(record.handed, record.began),
                gpu: ms(record.drawn, record.handed),
                display: ms(record.seen, record.drawn),
                late: ms(record.seen, record.planned),
                scanout: record.scanout,
            }
        };
        let mut gaps: Vec<_> = self.iter().map(gap).collect();
        let of = |stage: fn(&Gap) -> f64| Spread::of(gaps.iter().map(stage).collect());
        let input = |record: &Record| Some(ms(record.seen, record.began) + f64::from(record.since_input?) / 1000.);
        let mut timings = Timings {
            frames: gaps.len(),
            fresh: self.iter().filter(|record| record.fresh).count(),
            waited: of(|gap| gap.waited),
            thread: of(|gap| gap.thread),
            gpu: of(|gap| gap.gpu),
            display: of(|gap| gap.display),
            late: of(|gap| gap.late),
            input: Spread::of(self.iter().filter_map(input).collect()),
            gaps: Vec::new(),
        };
        gaps.sort_by_key(|gap| Reverse(Duration::from_secs_f64(gap.milliseconds)));
        gaps.truncate(GAPS);
        timings.gaps = gaps;
        timings
    }
}

fn ms(to: u64, from: u64) -> f64 {
    to.saturating_sub(from) as f64 / 1e6
}

/// Where the time of the last frames of an output went, in milliseconds.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Timings {
    /// How many frames these are.
    pub frames: usize,
    /// Those with a new picture of a fullscreen window.
    pub fresh: usize,
    /// From the first change until the frame was begun.
    pub waited: Spread,
    /// Until it was handed over.
    pub thread: Spread,
    /// Until it was drawn.
    pub gpu: Spread,
    /// Until it was seen.
    pub display: Spread,
    /// How much later than planned it was seen.
    pub late: Spread,
    /// From the last thing a hand did until it was seen, of the frames that a hand waited for.
    pub input: Spread,
    /// The longest times for which an old picture was seen although there was something newer.
    pub gaps: Vec<Gap>,
}

/// How a number is spread.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Spread {
    /// Half are below it.
    pub median: f64,
    /// 95 of 100 are below it.
    pub most: f64,
    /// The highest.
    pub highest: f64,
}

impl Spread {
    fn of(mut all: Vec<f64>) -> Self {
        all.sort_unstable_by(f64::total_cmp);
        let at = |share: usize| all.get(all.len().saturating_sub(1) * share / 100).copied().unwrap_or_default();
        Self { median: at(50), most: at(95), highest: at(100) }
    }
}

/// A long time without a newer picture, by its stages.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Gap {
    /// How long before the report it ended.
    pub seconds_ago: f64,
    /// All of it.
    pub milliseconds: f64,
    /// Until the frame that ended it was begun.
    pub waited: f64,
    /// Until that was handed over.
    pub thread: f64,
    /// Until that was drawn.
    pub gpu: f64,
    /// Until that was seen.
    pub display: f64,
    /// How much later than planned that was.
    pub late: f64,
    /// How that came to the screen.
    pub scanout: Scanout,
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: u64 = 1_000_000;

    /// Every 4 ms one, which takes 1 ms at each stage.
    fn record(n: u64) -> Record {
        let changed = n * 4 * MS;
        let [began, handed, drawn, seen] = [1, 2, 3, 4].map(|stage| changed + stage * MS);
        let (since_input, scanout) = (Some(500), Scanout::Desktop);
        Record {
            changed,
            began,
            handed,
            drawn,
            planned: seen,
            seen,
            since_input,
            scanout,
            fresh: n < 50,
            panel: false,
            tore: false,
            click_us: 0,
        }
    }

    fn at(ms: u64) -> Time {
        Time::from_start(Duration::from_millis(ms))
    }

    #[test]
    fn the_last_frames_are_kept_in_order_and_take_no_more_memory() {
        let mut ring = Ring::default();
        assert!(ring.last().is_none());
        let memory = (ring.records.as_ptr(), ring.records.capacity());
        let all = FRAMES as u64 + 100;
        for n in 0..all {
            ring.push(record(n));
            assert_eq!(ring.last().unwrap().changed, record(n).changed);
        }
        assert_eq!((ring.records.as_ptr(), ring.records.capacity()), memory);
        let kept: Vec<_> = ring.iter().map(|record| record.changed / 4 / MS).collect();
        assert_eq!(kept, (100..all).collect::<Vec<_>>());
    }

    #[test]
    fn a_gap_names_the_stage_that_took_long_and_what_waited_for_it_is_no_second_one() {
        let mut ring = Ring::default();
        for n in 0..100 {
            let mut record = record(n);
            if n == 50 {
                record.drawn += 30 * MS;
                record.seen += 30 * MS;
            } else if n > 50 {
                // The next change comes in at its usual time and has to wait.
                let times = [&mut record.began, &mut record.handed, &mut record.drawn, &mut record.planned];
                times.into_iter().for_each(|time| *time += 30 * MS);
                record.seen += 30 * MS;
            }
            ring.push(record);
        }
        let timings = ring.timings(at(1000));
        assert_eq!((timings.frames, timings.fresh, timings.gaps.len()), (100, 50, GAPS));
        let long = timings.gaps[0];
        assert_eq!([long.milliseconds, long.waited, long.thread, long.gpu, long.display], [34., 1., 1., 31., 1.]);
        assert_eq!((long.late, long.seconds_ago), (30., 0.766));
        assert!(timings.gaps[1..].iter().all(|gap| gap.milliseconds == 4.), "{:?}", timings.gaps);
        assert_eq!(timings.gpu, Spread { median: 1., most: 1., highest: 31. });
        assert_eq!(timings.input, Spread { median: 3.5, most: 3.5, highest: 33.5 });
    }

    #[test]
    fn an_output_without_frames_has_no_timings() {
        assert_eq!(Ring::default().timings(at(5)), Timings::default());
    }
}
