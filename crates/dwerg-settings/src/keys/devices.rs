//! Touchpads, mice and pointing sticks, and what one of them has of its own.

use super::*;

/// When a touchpad works.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Enabled {
    /// Whatever else there is.
    #[default]
    Always,
    /// As long as there is no mouse.
    NoMouse,
    /// Not at all.
    Never,
}

/// How far the pointer goes when a finger or a mouse moves faster.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Acceleration {
    /// Farther.
    #[default]
    Adaptive,
    /// As far as when it moves slowly.
    Flat,
}

/// What scrolls on a touchpad.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ScrollMethod {
    /// Two fingers.
    #[default]
    TwoFingers,
    /// One finger along the edge.
    Edge,
}

/// What a secondary click is on a touchpad without buttons.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SecondaryClick {
    /// One with two fingers.
    #[default]
    TwoFingers,
    /// One in the lower corner.
    Corner,
    /// There is none.
    None,
}

/// A button of a mouse.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[allow(missing_docs, reason = "they are what they are called")]
pub enum Button {
    #[default]
    Left,
    Right,
}

/// Touchpads.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Touchpad {
    /// When it works.
    pub enabled: Enabled,
    /// The speed of the pointer, from -1 to 1.
    #[serde(deserialize_with = "speed")]
    pub speed: f64,
    /// Whether the pointer is faster than the finger when that is fast.
    pub acceleration: Acceleration,
    /// How far it scrolls, from 0.05 to 5 times as far as the fingers move.
    #[serde(deserialize_with = "scroll_speed")]
    pub scroll_speed: f64,
    /// Whether the content goes the way of the fingers.
    pub natural_scroll: bool,
    /// What scrolls.
    pub scroll_method: ScrollMethod,
    /// Whether a tap is a click.
    pub tap_to_click: bool,
    /// Whether a tap and a finger that moves right after it drags.
    pub tap_and_drag: bool,
    /// Whether such a drag goes on when the finger is lifted for a moment.
    pub drag_lock: bool,
    /// Whether three fingers drag. There are no gestures of three fingers then.
    pub three_finger_drag: bool,
    /// What a secondary click is.
    pub secondary_click: SecondaryClick,
    /// For how many milliseconds after a key it does nothing, up to 5000.
    #[serde(deserialize_with = "typing")]
    pub off_while_typing: u32,
}

impl Default for Touchpad {
    fn default() -> Self {
        Self {
            enabled: Enabled::Always,
            speed: 0.,
            acceleration: Acceleration::Adaptive,
            scroll_speed: 1.,
            natural_scroll: true,
            scroll_method: ScrollMethod::TwoFingers,
            tap_to_click: true,
            tap_and_drag: true,
            drag_lock: false,
            three_finger_drag: false,
            secondary_click: SecondaryClick::TwoFingers,
            off_while_typing: 500,
        }
    }
}

/// Mice.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Mouse {
    /// The speed of the pointer, from -1 to 1.
    #[serde(deserialize_with = "speed")]
    pub speed: f64,
    /// Whether the pointer is faster than the mouse when that is fast.
    pub acceleration: Acceleration,
    /// How far a click of the wheel scrolls, from 0.05 to 5 times as far as is usual.
    #[serde(deserialize_with = "scroll_speed")]
    pub scroll_speed: f64,
    /// Whether the content goes the way of the finger on the wheel.
    pub natural_scroll: bool,
    /// The button for ordinary clicks.
    pub primary_button: Button,
}

impl Default for Mouse {
    fn default() -> Self {
        Self {
            speed: 0.,
            acceleration: Acceleration::Adaptive,
            scroll_speed: 1.,
            natural_scroll: false,
            primary_button: Button::Left,
        }
    }
}

/// The sticks between the keys of some laptops.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct PointingStick {
    /// The speed of the pointer, from -1 to 1.
    #[serde(deserialize_with = "speed")]
    pub speed: f64,
    /// Whether the pointer is faster still when the stick is pushed harder.
    pub acceleration: Acceleration,
}

/// What differs for one device: `[[input.device]]`. What is not there is as for all of its kind.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
#[allow(missing_docs, reason = "each is that of its kind")]
pub struct Device {
    /// The name that the kernel has for it.
    #[serde(deserialize_with = "some_name")]
    pub name: String,
    pub enabled: Option<Enabled>,
    #[serde(deserialize_with = "own_speed")]
    pub speed: Option<f64>,
    pub acceleration: Option<Acceleration>,
    #[serde(deserialize_with = "own_scroll_speed")]
    pub scroll_speed: Option<f64>,
    pub natural_scroll: Option<bool>,
    pub scroll_method: Option<ScrollMethod>,
    pub tap_to_click: Option<bool>,
    pub tap_and_drag: Option<bool>,
    pub drag_lock: Option<bool>,
    pub three_finger_drag: Option<bool>,
    pub secondary_click: Option<SecondaryClick>,
    #[serde(deserialize_with = "own_typing")]
    pub off_while_typing: Option<u32>,
    pub primary_button: Option<Button>,
}

/// Single devices.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Input {
    /// What differs for each of them.
    pub device: Vec<Device>,
}

impl Input {
    fn own(&self, name: &str) -> Device {
        self.device.iter().find(|device| device.name == name).cloned().unwrap_or_default()
    }

    /// The settings of the touchpad with this name.
    pub fn touchpad(&self, all: &Touchpad, name: &str) -> Touchpad {
        let own = self.own(name);
        Touchpad {
            enabled: own.enabled.unwrap_or(all.enabled),
            speed: own.speed.unwrap_or(all.speed),
            acceleration: own.acceleration.unwrap_or(all.acceleration),
            scroll_speed: own.scroll_speed.unwrap_or(all.scroll_speed),
            natural_scroll: own.natural_scroll.unwrap_or(all.natural_scroll),
            scroll_method: own.scroll_method.unwrap_or(all.scroll_method),
            tap_to_click: own.tap_to_click.unwrap_or(all.tap_to_click),
            tap_and_drag: own.tap_and_drag.unwrap_or(all.tap_and_drag),
            drag_lock: own.drag_lock.unwrap_or(all.drag_lock),
            three_finger_drag: own.three_finger_drag.unwrap_or(all.three_finger_drag),
            secondary_click: own.secondary_click.unwrap_or(all.secondary_click),
            off_while_typing: own.off_while_typing.unwrap_or(all.off_while_typing),
        }
    }

    /// The settings of the mouse with this name.
    pub fn mouse(&self, all: &Mouse, name: &str) -> Mouse {
        let own = self.own(name);
        Mouse {
            speed: own.speed.unwrap_or(all.speed),
            acceleration: own.acceleration.unwrap_or(all.acceleration),
            scroll_speed: own.scroll_speed.unwrap_or(all.scroll_speed),
            natural_scroll: own.natural_scroll.unwrap_or(all.natural_scroll),
            primary_button: own.primary_button.unwrap_or(all.primary_button),
        }
    }

    /// The settings of the pointing stick with this name.
    pub fn pointing_stick(&self, all: &PointingStick, name: &str) -> PointingStick {
        let own = self.own(name);
        PointingStick {
            speed: own.speed.unwrap_or(all.speed),
            acceleration: own.acceleration.unwrap_or(all.acceleration),
        }
    }
}

fn speed<'de, D: Deserializer<'de>>(from: D) -> Result<f64, D::Error> {
    between(from, -1., 1.)
}

pub(crate) fn scroll_speed<'de, D: Deserializer<'de>>(from: D) -> Result<f64, D::Error> {
    between(from, 0.05, 5.)
}

fn typing<'de, D: Deserializer<'de>>(from: D) -> Result<u32, D::Error> {
    between(from, 0, 5000)
}

fn own_speed<'de, D: Deserializer<'de>>(from: D) -> Result<Option<f64>, D::Error> {
    speed(from).map(Some)
}

pub(crate) fn own_scroll_speed<'de, D: Deserializer<'de>>(from: D) -> Result<Option<f64>, D::Error> {
    scroll_speed(from).map(Some)
}

fn own_typing<'de, D: Deserializer<'de>>(from: D) -> Result<Option<u32>, D::Error> {
    typing(from).map(Some)
}

fn some_name<'de, D: Deserializer<'de>>(from: D) -> Result<String, D::Error> {
    let name = String::deserialize(from)?;
    if name.is_empty() { Err(D::Error::custom("a device has a name")) } else { Ok(name) }
}

#[cfg(test)]
mod tests {
    use crate::{Origin, Settings};

    #[test]
    fn a_device_has_what_is_its_own_and_else_what_its_kind_has() {
        let text = "touchpad.scroll-speed = 0.5\ntouchpad.speed = 0.2\n\
                    [[input.device]]\nname = \"Pad\"\nscroll-speed = 2\ntap-to-click = false\nspeed = 3\n\
                    [[input.device]]\nname = \"Desk\"\nscroll-speed = 3";
        let (settings, mistakes) = Settings::from_layers([(Origin::User, text.into())], &Settings::default());
        assert_eq!(mistakes.len(), 1, "a speed of 3: {mistakes:?}");
        let text = text.replace("\nspeed = 3\n", "\n");
        let (settings, mistakes) = Settings::from_layers([(Origin::User, text)], &settings);
        assert!(mistakes.is_empty(), "{mistakes:?}");
        let pad = |name| settings.input.touchpad(&settings.touchpad, name);
        assert_eq!((pad("Pad").scroll_speed, pad("Pad").tap_to_click, pad("Pad").speed), (2., false, 0.2));
        assert_eq!((pad("Other").scroll_speed, pad("Other").tap_to_click), (0.5, true));
        assert_eq!(settings.input.mouse(&settings.mouse, "Desk").scroll_speed, 3.);
        assert_eq!(settings.input.mouse(&settings.mouse, "Mouse").scroll_speed, 1.);
    }
}
