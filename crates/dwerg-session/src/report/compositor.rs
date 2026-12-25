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
    pub gpu_files: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Display {
    mode: String,
    frames: u64,
    missed: u64,
    variable: u64,
    variable_refused: bool,
    pointer: BTreeMap<String, u64>,
    scanout: BTreeMap<String, u64>,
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
            let variable = match (display.variable, display.variable_refused) {
                (0, true) => "none, the driver or the display has no such thing".into(),
                (0, false) => "none seen".into(),
                (frames, _) => format!("{frames} frames"),
            };
            writeln!(text, "  variable rate: {variable}")?;
            for (what, counts) in [("pointer", &display.pointer), ("scanout", &display.scanout)] {
                let counts: Vec<_> = counts.iter().map(|(name, frames)| format!("{name} {frames}")).collect();
                writeln!(text, "  {what}: {}", if counts.is_empty() { "none seen".into() } else { counts.join(", ") })?;
            }
        }
        if !self.steps.is_empty() {
            writeln!(text, "\nChanges of the displays, by seconds since the machine was started")?;
        }
        for Step { at, display, what, milliseconds, error } in &self.steps {
            let error = error.as_ref().map(|error| format!(", {error}")).unwrap_or_default();
            writeln!(text, "  {at:.3} {display}: {what} {milliseconds:.1} ms{error}")?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_not_named_here_is_not_in_the_report() {
        let said = r#"{
            "driver": "apple", "realtime": true, "title": "SECRET",
            "displays": { "eDP-1": { "mode": "3024x1964@120", "frames": 100, "missed": 2, "variable": 7, "app": "SECRET",
                "pointer": { "Plane": 90, "Transparent": 10 }, "last-key": "SECRET" } },
            "steps": [{ "at": 1.5, "display": "DP-1", "what": "link", "milliseconds": 1234.56, "error": null }],
            "gaps": [{ "at": 2, "display": "eDP-1", "during": "DP-1", "milliseconds": 33.3, "call": 30 }]
        }"#;
        let mut text = String::new();
        serde_json::from_str::<Said>(said).unwrap().write(&mut text).unwrap();
        assert!(!text.contains("SECRET"), "{text}");
        for line in [
            "The compositor runs before all ordinary programs.",
            "  100 frames, 2 seen later than planned",
            "  variable rate: 7 frames",
            "  pointer: Plane 90, Transparent 10",
            "  scanout: none seen",
            "  1.500 DP-1: link 1234.6 ms",
            "  2.000 eDP-1: 33.3 ms during DP-1, 30.0 ms of it in the kernel's call",
        ] {
            assert!(text.lines().any(|one| one == line), "no {line:?} in\n{text}");
        }
    }
}
