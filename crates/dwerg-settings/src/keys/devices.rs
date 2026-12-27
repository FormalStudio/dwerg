//! Touchpads, mice and pointing sticks, and what one of them has of its own.

use toml::Value;

use crate::record::{Plugin, choices, table};

const SPEED: Option<(f64, f64)> = Some((-1., 1.));
/// What a scroll speed can be, as a factor.
pub(crate) const SCROLL: Option<(f64, f64)> = Some((0.05, 5.));

fn acceleration(said: &[Option<&Value>]) -> Option<Value> {
    match said[0]?.as_str()? {
        "default" | "adaptive" => Some("adaptive".into()),
        "flat" => Some("flat".into()),
        _ => None,
    }
}

choices! {
    /// When a touchpad works.
    pub enum Enabled {
        /// Whatever else there is.
        Always = "always": "Always",
        /// As long as there is no mouse.
        NoMouse = "no-mouse": "Without a Mouse",
        /// Not at all.
        Never = "never": "Never",
    }

    /// How far the pointer goes when a finger or a mouse moves faster.
    pub enum Acceleration {
        /// Farther.
        Adaptive = "adaptive": "Adaptive",
        /// As far as when it moves slowly.
        Flat = "flat": "None",
    }

    /// What scrolls on a touchpad.
    pub enum ScrollMethod {
        /// Two fingers.
        TwoFingers = "two-fingers": "Two Fingers",
        /// One finger along the edge.
        Edge = "edge": "Edge",
    }

    /// What a secondary click is on a touchpad without buttons.
    pub enum SecondaryClick {
        /// One with two fingers.
        TwoFingers = "two-fingers": "Two Fingers",
        /// One in the lower corner.
        Corner = "corner": "Corner",
        /// There is none.
        None = "none": "None",
    }

    /// A button of a mouse.
    pub enum Button {
        /// The left one.
        Left = "left": "Left",
        /// The right one.
        Right = "right": "Right",
    }
}

table! {
    /// Touchpads.
    pub struct Touchpad {
        /// When it works.
        pub enabled: Enabled = Enabled::Always => Pointing / Shown: "Touchpad" {
            words: "off disable trackpad", plugin: Plugin::Never, gnome: &["org.gnome.desktop.peripherals.touchpad send-events"],
            import: Some(|said| Some(match said[0]?.as_str()? {
                "enabled" => "always",
                "disabled-on-external-mouse" => "no-mouse",
                "disabled" => "never",
                _ => return None,
            }.into())),
        },
        /// The speed of the pointer.
        pub speed: f64 = 0. => Pointing / Shown: "Touchpad Speed" {
            range: SPEED, words: "pointer sensitivity tracking trackpad", gnome: &["org.gnome.desktop.peripherals.touchpad speed"],
        },
        /// Whether the pointer goes farther when the finger is fast.
        pub acceleration: Acceleration = Acceleration::Adaptive => Pointing / Shown: "Touchpad Acceleration" {
            words: "flat profile trackpad", gnome: &["org.gnome.desktop.peripherals.touchpad accel-profile"], import: Some(acceleration),
        },
        /// How far it scrolls, as a factor on how far the fingers move.
        pub scroll_speed: f64 = 1. => Pointing / Shown: "Touchpad Scroll Speed" {
            range: SCROLL, words: "trackpad sensitivity", gnome: &["org.gnome.desktop.peripherals.touchpad scroll-speed"],
        },
        /// Whether the content goes the way of the fingers.
        pub natural_scroll: bool = true => Pointing / Shown: "Natural Scrolling on the Touchpad" {
            words: "reverse direction trackpad", note: "Move content in the direction your fingers move.", gnome: &["org.gnome.desktop.peripherals.touchpad natural-scroll"],
        },
        /// What scrolls.
        pub scroll_method: ScrollMethod = ScrollMethod::TwoFingers => Pointing / Shown: "Scroll Method" {
            words: "edge touchpad trackpad",
            gnome: &[
                "org.gnome.desktop.peripherals.touchpad two-finger-scrolling-enabled",
                "org.gnome.desktop.peripherals.touchpad edge-scrolling-enabled",
            ],
            import: Some(|said| match (said[0].and_then(Value::as_bool), said[1].and_then(Value::as_bool)) {
                (None | Some(true), _) => Some("two-fingers".into()),
                (_, Some(true)) => Some("edge".into()),
                // Neither scrolls.
                _ => None,
            }),
        },
        /// Whether a tap is a click.
        pub tap_to_click: bool = true => Pointing / Shown: "Tap to Click" {
            words: "touchpad trackpad", gnome: &["org.gnome.desktop.peripherals.touchpad tap-to-click"],
        },
        /// Whether a tap and a finger that moves right after it drags.
        pub tap_and_drag: bool = true => Pointing / Advanced: "Tap and Drag" {
            words: "touchpad trackpad", gnome: &["org.gnome.desktop.peripherals.touchpad tap-and-drag"],
        },
        /// Whether such a drag goes on when the finger is lifted for a moment.
        pub drag_lock: bool = false => Pointing / Advanced: "Keep Dragging When Lifted" {
            words: "tap drag lock touchpad trackpad", gnome: &["org.gnome.desktop.peripherals.touchpad tap-and-drag-lock"],
        },
        /// Whether three fingers drag. There are no gestures of three fingers then.
        pub three_finger_drag: bool = false => Pointing / Advanced: "Drag with Three Fingers" {
            words: "touchpad trackpad",
        },
        /// What a secondary click is.
        pub secondary_click: SecondaryClick = SecondaryClick::TwoFingers => Pointing / Shown: "Secondary Click" {
            words: "right button touchpad trackpad", gnome: &["org.gnome.desktop.peripherals.touchpad click-method"],
            // Its default is another one for each touchpad.
            import: Some(|said| Some(match said[0]?.as_str()? {
                "fingers" => "two-fingers",
                "areas" => "corner",
                "none" => "none",
                _ => return None,
            }.into())),
        },
        /// How long after a key it does nothing. At 0 it always works.
        pub off_while_typing: u32 = 500 => Pointing / Shown: "Off While Typing" {
            range: Some((0., 5000.)), zero: "Off", unit: "ms", words: "disable palm touchpad trackpad",
            gnome: &[
                "org.gnome.desktop.peripherals.touchpad disable-while-typing",
                "org.gnome.desktop.peripherals.touchpad disable-while-typing-timeout",
            ],
            import: Some(|said| match said[0].and_then(Value::as_bool) {
                Some(false) => Some(0.into()),
                _ => Some(said[1].cloned().unwrap_or_else(|| 500.into())),
            }),
        },
    }

    /// Mice.
    pub struct Mouse {
        /// The speed of the pointer.
        pub speed: f64 = 0. => Pointing / Shown: "Mouse Speed" {
            range: SPEED, words: "pointer sensitivity tracking", gnome: &["org.gnome.desktop.peripherals.mouse speed"],
        },
        /// Whether the pointer goes farther when the mouse is fast.
        pub acceleration: Acceleration = Acceleration::Adaptive => Pointing / Shown: "Mouse Acceleration" {
            words: "flat profile", gnome: &["org.gnome.desktop.peripherals.mouse accel-profile"], import: Some(acceleration),
        },
        /// How far a click of the wheel scrolls, as a factor.
        pub scroll_speed: f64 = 1. => Pointing / Shown: "Mouse Scroll Speed" { range: SCROLL, words: "wheel sensitivity" },
        /// Whether the content goes the way of the finger on the wheel.
        pub natural_scroll: bool = false => Pointing / Shown: "Natural Scrolling with the Mouse" {
            words: "reverse direction wheel", note: "Roll the wheel down to move content down.", gnome: &["org.gnome.desktop.peripherals.mouse natural-scroll"],
        },
        /// The button for ordinary clicks.
        pub primary_button: Button = Button::Left => Pointing / Shown: "Primary Button" {
            words: "left-handed", gnome: &["org.gnome.desktop.peripherals.mouse left-handed"],
            import: Some(|said| Some(if said[0]?.as_bool()? { "right" } else { "left" }.into())),
        },
        /// Whether the middle button pastes what is selected.
        pub middle_click_paste: bool = false => Pointing / Shown: "Middle Click Paste" {
            words: "primary selection clipboard button", gnome: &["org.gnome.desktop.interface gtk-enable-primary-paste"],
        },
        /// How long after the first click a second one makes a double click.
        pub double_click: u32 = 400 => Pointing / Advanced: "Double Click Time" {
            range: Some((100., 1000.)), unit: "ms", words: "delay speed button",
            gnome: &["org.gnome.desktop.peripherals.mouse double-click"],
        },
    }

    /// The sticks between the keys of some laptops.
    pub struct PointingStick {
        /// The speed of the pointer.
        pub speed: f64 = 0. => Pointing / Shown: "Pointing Stick Speed" {
            range: SPEED, words: "trackpoint", gnome: &["org.gnome.desktop.peripherals.pointingstick speed"],
        },
        /// Whether the pointer goes farther still when the stick is pushed harder.
        pub acceleration: Acceleration = Acceleration::Adaptive => Pointing / Shown: "Pointing Stick Acceleration" {
            words: "flat profile trackpoint", gnome: &["org.gnome.desktop.peripherals.pointingstick accel-profile"], import: Some(acceleration),
        },
    }

    /// Single devices.
    pub struct Input {
        /// What differs for one device, by the name that the kernel has for it. The rest is as for all of its kind.
        pub device: Vec<Device> = Vec::new() => Pointing / Shown: "Devices" {
            words: "mouse touchpad trackpad", plugin: Plugin::Never,
        },
    }

    /// What differs for one device: `[[input.device]]`.
    pub struct Device {
        /// The name that the kernel has for it.
        pub name: Option<String> = None => Pointing / Shown: "Name",
        /// When it works.
        pub enabled: Option<Enabled> = None => Pointing / Shown: "Touchpad",
        /// The speed of the pointer.
        pub speed: Option<f64> = None => Pointing / Shown: "Speed" { range: SPEED },
        /// Whether the pointer goes farther when it is fast.
        pub acceleration: Option<Acceleration> = None => Pointing / Shown: "Acceleration",
        /// How far it scrolls, as a factor.
        pub scroll_speed: Option<f64> = None => Pointing / Shown: "Scroll Speed" { range: SCROLL },
        /// Whether the content goes the way of the fingers.
        pub natural_scroll: Option<bool> = None => Pointing / Shown: "Natural Scrolling",
        /// What scrolls.
        pub scroll_method: Option<ScrollMethod> = None => Pointing / Shown: "Scroll Method",
        /// Whether a tap is a click.
        pub tap_to_click: Option<bool> = None => Pointing / Shown: "Tap to Click",
        /// Whether a tap and a finger that moves right after it drags.
        pub tap_and_drag: Option<bool> = None => Pointing / Advanced: "Tap and Drag",
        /// Whether such a drag goes on when the finger is lifted for a moment.
        pub drag_lock: Option<bool> = None => Pointing / Advanced: "Keep Dragging When Lifted",
        /// Whether three fingers drag.
        pub three_finger_drag: Option<bool> = None => Pointing / Advanced: "Drag with Three Fingers",
        /// What a secondary click is.
        pub secondary_click: Option<SecondaryClick> = None => Pointing / Shown: "Secondary Click",
        /// How long after a key it does nothing.
        pub off_while_typing: Option<u32> = None => Pointing / Shown: "Off While Typing" {
            range: Some((0., 5000.)), unit: "ms",
        },
        /// The button for ordinary clicks.
        pub primary_button: Option<Button> = None => Pointing / Shown: "Primary Button",
    }
}

impl Input {
    fn own(&self, name: &str) -> Device {
        self.device.iter().find(|device| device.name.as_deref() == Some(name)).cloned().unwrap_or_default()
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
            // These are the apps' to look at, which know no single device.
            middle_click_paste: all.middle_click_paste,
            double_click: all.double_click,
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
