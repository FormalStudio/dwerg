//! The compositor's part of the report, which `dwerg-tty` writes. Only what is named here is taken from it.

use std::{
    collections::BTreeMap,
    fmt::{self, Write},
    path::PathBuf,
};

use serde::Deserialize;

use crate::Failure;

/// `SIGUSR1`.
pub const TELL: i32 = 10;

pub fn file() -> Result<PathBuf, Failure> {
    let folder = std::env::var_os("XDG_RUNTIME_DIR").ok_or("there is no XDG_RUNTIME_DIR")?;
    Ok(PathBuf::from(folder).join("dwerg-displays.json"))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Said {
    realtime: bool,
    displays: BTreeMap<String, Display>,
    steps: Vec<Step>,
    gaps: Vec<Gap>,
    cards: BTreeMap<u32, String>,
    copies: Vec<Copies>,
}

/// From one graphics card to another.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Copies {
    from: u32,
    to: u32,
    pitches: BTreeMap<u32, bool>,
    vulkan: Option<Vulkan>,
    ways: BTreeMap<String, Took>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Vulkan {
    copies_only: bool,
    layouts: Vec<Layout>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Layout {
    modifier: u64,
    pitch: u32,
    into: u32,
    is_right: bool,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Took {
    copies: u64,
    milliseconds: f64,
    longest: f64,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Display {
    mode: String,
    frames: u64,
    missed: u64,
    variable: u64,
    variable_refused: Option<String>,
    repeated: u64,
    behind_repeat: u64,
    pointer: BTreeMap<String, u64>,
    scanout: BTreeMap<String, u64>,
    timings: Timings,
}

/// Of the last frames, in milliseconds.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Timings {
    frames: usize,
    waited: Spread,
    thread: Spread,
    gpu: Spread,
    display: Spread,
    late: Spread,
    gaps: Vec<Old>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Spread {
    median: f64,
    most: f64,
}

/// A time for which an old picture was seen although there was something newer, by the stages of the frame that ended it.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Old {
    seconds_ago: f64,
    milliseconds: f64,
    waited: f64,
    thread: f64,
    gpu: f64,
    display: f64,
    late: f64,
}

/// Until the frame was begun, handed over, drawn and seen. Why one took long is not known here.
const STAGES: [&str; 4] = ["before it was begun", "Dwerg's thread", "the GPU", "the display"];

impl Timings {
    fn write(&self, text: &mut String) -> fmt::Result {
        if self.frames == 0 {
            return writeln!(text, "  no frame is kept to tell where its time went");
        }
        writeln!(
            text,
            "  where the time of the last {} frames went: half of them took up to, 95 of 100 up to",
            self.frames
        )?;
        let stages = STAGES.into_iter().zip([&self.waited, &self.thread, &self.gpu, &self.display]);
        for (what, Spread { median, most }) in stages.chain([("later than planned", &self.late)]) {
            writeln!(text, "    {what}: {median:.1} ms, {most:.1} ms")?;
        }
        if !self.gaps.is_empty() {
            writeln!(text, "  the longest times with an old picture, each with what took the most of it first")?;
        }
        for gap in &self.gaps {
            let mut stages: Vec<_> = STAGES.into_iter().zip([gap.waited, gap.thread, gap.gpu, gap.display]).collect();
            stages.sort_by(|(_, a), (_, b)| b.total_cmp(a));
            let all: Vec<_> = stages.iter().map(|(what, took)| format!("{what} {took:.1}")).collect();
            let Old { seconds_ago, milliseconds, late, .. } = gap;
            writeln!(
                text,
                "    {milliseconds:.1} ms, {seconds_ago:.1} s ago: {}, and {late:.1} later than planned",
                all.join(", ")
            )?;
        }
        Ok(())
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Step {
    at: f64,
    display: String,
    what: String,
    milliseconds: f64,
    error: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Gap {
    at: f64,
    display: String,
    during: String,
    milliseconds: f64,
    call: f64,
}

impl Said {
    pub fn write(&self, text: &mut String) -> fmt::Result {
        let first = if self.realtime {
            "before all ordinary programs"
        } else {
            "as an ordinary program, so a busy machine can make frames late"
        };
        writeln!(text, "\nThe compositor runs {first}.")?;
        for (name, display) in &self.displays {
            writeln!(text, "\n{name}, {}", display.mode)?;
            writeln!(text, "  {} frames, {} seen later than planned", display.frames, display.missed)?;
            let variable = match display.variable {
                0 => "none seen".into(),
                frames => format!("{frames} frames"),
            };
            let refused = display.variable_refused.as_deref().map(refusal).unwrap_or_default();
            writeln!(text, "  variable rate: {variable}{refused}")?;
            if display.repeated > 0 {
                let Display { repeated, behind_repeat, .. } = display;
                writeln!(
                    text,
                    "  below its lowest rate: shown again {repeated} times, frames that waited: {behind_repeat}"
                )?;
            }
            for (what, counts) in [("pointer", &display.pointer), ("scanout", &display.scanout)] {
                let counts: Vec<_> = counts.iter().map(|(name, frames)| format!("{name} {frames}")).collect();
                writeln!(text, "  {what}: {}", if counts.is_empty() { "none seen".into() } else { counts.join(", ") })?;
            }
            display.timings.write(text)?;
        }
        self.write_copies(text)?;
        if !self.steps.is_empty() {
            writeln!(text, "\nChanges of the displays, by seconds since the machine was started")?;
        }
        for Step { at, display, what, milliseconds, error } in &self.steps {
            let failed = error.as_ref().map(|error| failure(error)).unwrap_or_default();
            writeln!(text, "  {at:.3} {display}: {what} {milliseconds:.1} ms{failed}")?;
        }
        if !self.gaps.is_empty() {
            writeln!(text, "\nDisplays that stood still while another one got its mode")?;
        }
        for Gap { at, display, during, milliseconds, call } in &self.gaps {
            writeln!(
                text,
                "  {at:.3} {display}: {milliseconds:.1} ms during {during}, {call:.1} ms of it in the kernel's call"
            )?;
        }
        Ok(())
    }
}

/// The ways of a picture to another card, as `dwerg-comp` names them.
const WAYS: [(&str, &str); 4] = [
    ("imported", "read by the other card"),
    ("between", "through a buffer that both read"),
    ("vulkan", "copied by Vulkan"),
    ("read", "through ordinary memory"),
];

impl Said {
    fn write_copies(&self, text: &mut String) -> fmt::Result {
        if !self.copies.is_empty() {
            writeln!(text, "\nPictures that went from one graphics card to another")?;
        }
        let name = |card: &u32| self.cards.get(card).map_or("one that is closed", String::as_str);
        for Copies { from, to, pitches, vulkan, ways } in &self.copies {
            writeln!(text, "  {} to {}", name(from), name(to))?;
            for (way, words) in WAYS {
                let Some(Took { copies, milliseconds, longest }) = ways.get(way) else { continue };
                let each = milliseconds / (*copies).max(1) as f64;
                writeln!(text, "    {words}: {copies} copies, {each:.2} ms on average, {longest:.2} ms the longest")?;
            }
            for (is_right, words) in [(true, "right"), (false, "wrongly or not at all")] {
                let all: Vec<_> =
                    pitches.iter().filter(|(_, it)| **it == is_right).map(|(at, _)| at.to_string()).collect();
                if !all.is_empty() {
                    writeln!(text, "    a pattern was read {words} with {} bytes from row to row", all.join(", "))?;
                }
            }
            if let Some(Vulkan { copies_only, layouts }) = vulkan {
                let queue = if *copies_only { "a queue that does nothing else" } else { "the queue that draws" };
                writeln!(text, "    Vulkan copies by {queue}")?;
                for Layout { modifier, pitch, into, is_right } in layouts {
                    let words = if *is_right { "right" } else { "wrongly or not at all" };
                    writeln!(
                        text,
                        "    a pattern with modifier {modifier:#x} came {words} from {pitch} bytes a row to {into}"
                    )?;
                }
            }
        }
        Ok(())
    }
}

/// Why a rate did not vary when it was last tried, as `dwerg-tty` names it.
fn refusal(why: &str) -> &'static str {
    match why {
        "missing" => ", the driver or the display has no such thing",
        "unknown" => ", the driver did not say whether there is one",
        "switch" => ", the driver refused the last switch to it",
        "mode" => ", the last switch to it would have set the mode anew",
        "frame" => ", the driver refused the last frame with it",
        _ => ", the last switch to it failed",
    }
}

/// An error's own words can have anything in them, a path for one, so only the kernel's number of it is told.
fn failure(error: &str) -> String {
    let number = error.split_once("(os error ").and_then(|(_, rest)| rest.split_once(')')?.0.parse::<u32>().ok());
    number.map_or_else(|| ", which failed".into(), |number| format!(", which failed with the kernel's error {number}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_not_named_here_is_not_in_the_report() {
        let said = r#"{
            "driver": "apple", "realtime": true, "title": "SECRET",
            "displays": { "eDP-1": { "mode": "3024x1964@120", "frames": 100, "missed": 2, "variable": 7, "app": "SECRET",
                "pointer": { "Plane": 90, "Transparent": 10 }, "last-key": "SECRET",
                "timings": { "frames": 90, "app": "SECRET", "gpu": { "median": 1.04, "most": 2, "highest": 31 }, "gaps": [
                    { "seconds_ago": 0.76, "milliseconds": 34, "waited": 1, "thread": 1, "gpu": 31, "display": 1, "late": 30,
                      "scanout": "SECRET" }] } },
                "HDMI-A-1": { "mode": "1920x1080@60", "variable_refused": "missing" },
                "DP-2": { "mode": "2560x1440@144", "variable": 3, "variable_refused": "frame",
                    "repeated": 20, "behind_repeat": 1 },
                "DP-3": { "mode": "2560x1440@60", "variable_refused": "SECRET" } },
            "steps": [{ "at": 1.5, "display": "DP-1", "what": "link", "milliseconds": 1234.56, "error": null },
                { "at": 2.5, "display": "DP-1", "what": "refusal", "milliseconds": 1, "error": "/home/SECRET: no (os error 22)" },
                { "at": 3.5, "display": "DP-1", "what": "refusal", "milliseconds": 1, "error": "SECRET" }],
            "gaps": [{ "at": 2, "display": "eDP-1", "during": "DP-1", "milliseconds": 33.3, "call": 30 }],
            "cards": { "0": "card1", "2": "card0" },
            "copies": [{ "from": 0, "to": 2, "app": "SECRET", "pitches": { "1200": false, "1216": false, "1280": true },
                "vulkan": { "copies_only": true, "error": "SECRET",
                    "layouts": [{ "modifier": 16, "format": "SECRET", "pitch": 1280, "into": 1536, "is_right": true }] },
                "ways": { "between": { "copies": 4, "milliseconds": 10, "longest": 4 }, "SECRET": { "copies": 1 } } }]
        }"#;
        let mut text = String::new();
        serde_json::from_str::<Said>(said).unwrap().write(&mut text).unwrap();
        assert!(!text.contains("SECRET"), "{text}");
        for line in [
            "The compositor runs before all ordinary programs.",
            "  100 frames, 2 seen later than planned",
            "  variable rate: 7 frames",
            "  variable rate: none seen, the driver or the display has no such thing",
            "  variable rate: 3 frames, the driver refused the last frame with it",
            "  variable rate: none seen, the last switch to it failed",
            "  below its lowest rate: shown again 20 times, frames that waited: 1",
            "  pointer: Plane 90, Transparent 10",
            "  scanout: none seen",
            "  where the time of the last 90 frames went: half of them took up to, 95 of 100 up to",
            "    the GPU: 1.0 ms, 2.0 ms",
            "    later than planned: 0.0 ms, 0.0 ms",
            "    34.0 ms, 0.8 s ago: the GPU 31.0, before it was begun 1.0, Dwerg's thread 1.0, the display 1.0, and 30.0 later than planned",
            "  no frame is kept to tell where its time went",
            "  1.500 DP-1: link 1234.6 ms",
            "  2.500 DP-1: refusal 1.0 ms, which failed with the kernel's error 22",
            "  3.500 DP-1: refusal 1.0 ms, which failed",
            "  card1 to card0",
            "    through a buffer that both read: 4 copies, 2.50 ms on average, 4.00 ms the longest",
            "    Vulkan copies by a queue that does nothing else",
            "    a pattern with modifier 0x10 came right from 1280 bytes a row to 1536",
            "    a pattern was read right with 1280 bytes from row to row",
            "    a pattern was read wrongly or not at all with 1200, 1216 bytes from row to row",
            "  2.000 eDP-1: 33.3 ms during DP-1, 30.0 ms of it in the kernel's call",
        ] {
            assert!(text.lines().any(|one| one == line), "no {line:?} in\n{text}");
        }
    }
}
