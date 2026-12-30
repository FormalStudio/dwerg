//! What is said of a setting on its page, where that depends on what is set.

use dwerg_settings::{Applies, Record};
use toml::Value;

use crate::{Model, gestures, keyboard, windows, workspaces};

/// What a setting is called under a heading that says the rest of its label.
pub fn short(record: &Record, model: &Model) -> &'static str {
    match &*record.key {
        "touchpad.enabled" => "Use Touchpad",
        "touchpad.speed" | "mouse.speed" => "Pointer Speed",
        "touchpad.scroll-speed" | "mouse.scroll-speed" => "Scroll Speed",
        "touchpad.natural-scroll" | "mouse.natural-scroll" => "Natural Scrolling",
        "touchpad.acceleration" | "mouse.acceleration" => "Pointer Acceleration",
        "power.screensaver" => "Start After",
        "power.suspend-battery" => "On Battery",
        "power.suspend-plugged" => "When Plugged In",
        "updates.check" => "Automatic Checks",
        "switcher.alt-tab" => "Alt+Tab",
        "switcher.super-tab" => "Super+Tab",
        _ => found(record, model),
    }
}

/// What it is called with the reader there is.
pub fn found(record: &Record, model: &Model) -> &'static str {
    match &*record.key {
        "lock.fingerprint" if model.reader().is_some_and(|reader| reader.is_touch_id) => "Unlock with Touch ID",
        _ => record.about.label,
    }
}

/// The lines under a label: what is wrong, or else what the label does not say.
pub fn under(record: &Record, trouble: Option<String>, model: &Model) -> Vec<String> {
    if let Some(trouble) = trouble {
        return vec![trouble];
    }
    let lost: Vec<_> = model.bindings().lost(&record.key).map(|(_, line)| line.clone()).collect();
    if !lost.is_empty() {
        return lost;
    }
    let more = &record.about.more;
    let is = |value: Option<&str>| model.now(&record.key).and_then(Value::as_str) == value;
    let has_modifier = || model.now("windows.modifier").and_then(Value::as_str) != Some("none");
    let note = match &*record.key {
        "headphones.auto-connect" if !has_effect(&record.key, model) => "Bluetooth can’t detect nearby charging cases.",
        "appearance.matugen-style" if is(Some("off")) => "Tint windows using the accent color or wallpaper.",
        "appearance.matugen-style" if model.now("appearance.accent").and_then(Value::as_str) == Some("wallpaper") => {
            "Window colors follow the current wallpaper."
        }
        "appearance.matugen-style" => {
            "Window colors follow the selected accent. Choose From Wallpaper for automatic colors."
        }
        "power.screensaver" | "switcher.workspace" if model.now(&record.key).is_some() => "",
        "power.screensaver-text" => "Up to 128 characters.",
        "power.screensaver" => match model.now("power.screen-off").and_then(Value::as_integer) {
            Some(300) => "Starts after 3 minutes.",
            Some(seconds) if seconds > 300 => "Starts after 5 minutes, or 3 minutes on OLED displays.",
            _ => "Starts after 3 minutes on OLED displays only.",
        },
        "power.game-idle" if model.now(&record.key).is_none() => {
            "On OLED displays, games can keep the screen awake for 10 minutes after you stop playing."
        }
        "windows.focus" if !is(Some("mouse")) => "",
        "updates.check" => "",
        "windows.modifier" | "windows.modifier-resizes" if !has_modifier() => "",
        key if gestures::is_gesture(key) => gestures::help(record, model),
        key if !workspaces::needs(key, model).is_empty() => workspaces::needs(key, model),
        _ => more.note,
    };
    let is_later = more.applies == Applies::NextLogin && !record.about.label.ends_with("at Login");
    let later = is_later.then_some("Takes effect the next time you sign in.");
    [note].into_iter().filter(|note| !note.is_empty()).chain(later).map(ToOwned::to_owned).collect()
}

/// Whether a page has it now. A search finds it always.
pub fn is_shown(record: &Record, model: &Model) -> bool {
    match &*record.key {
        "power.screensaver-text" | "power.shuffle-font" => {
            model.now("power.screensaver-style").and_then(Value::as_str) == Some("ascii")
                || model.now("power.screensaver-shuffle").and_then(Value::as_bool) == Some(true)
        }
        "tiling.column-width" => windows::has_columns(model),
        "keyboard.layout-per-window" => keyboard::has_two(model),
        "power.automatic-brightness" => {
            model.outputs().iter().any(|output| crate::displays::is_built_in(&output.monitor))
        }
        "power.automatic-keyboard-light" => model.machine().known().keys.is_some(),
        key => workspaces::needs(key, model).is_empty() || !model.entries(key).is_empty(),
    }
}

/// Whether it does something with what else is set.
pub fn has_effect(key: &str, model: &Model) -> bool {
    match key {
        "headphones.auto-connect" => model.machine().known().headphone_monitor,
        "power.dim" => model.now("power.screen-off").and_then(Value::as_integer) != Some(0),
        // Three fingers drag then.
        key if key.starts_with("gestures.three-") => {
            model.now("touchpad.three-finger-drag").and_then(Value::as_bool) != Some(true)
        }
        "windows.modifier-resizes" => model.now("windows.modifier").and_then(Value::as_str) != Some("none"),
        _ => true,
    }
}
