//! What makes the desktop usable with other eyes and hands: contrast, larger text, zoom, and help with the keyboard.

use crate::record::{Plugin, choices, table};

/// How much larger all text is with [`Accessibility::large_text`], which is GNOME's step.
const LARGE: f64 = 1.25;

/// How long a delay of the keyboard can be, in milliseconds.
const DELAY: Option<(f64, f64)> = Some((0., 2000.));

choices! {
    /// How the desktop says that a key was held back, or that a modifier is held or let go for the user.
    pub enum KeyFeedback {
        /// Nothing.
        None = "none": "None",
        /// A short sound.
        Sound = "sound": "Sound",
        /// The display lights up for a moment.
        Flash = "flash": "Flash",
    }

    /// What an output that is zoomed in on shows around the pointer.
    pub enum ZoomFollow {
        /// The pointer is as far across the display as it is across what the display would show without zoom.
        Proportional = "proportional": "In Proportion",
        /// The pointer stays in the middle, except at the edges of the output.
        Centered = "centered": "Centered",
        /// The view stands still until the pointer pushes against its edge.
        Push = "push": "At the Edges",
    }
}

table! {
    /// Accessibility.
    pub struct Accessibility {
        /// Whether Orca reads the desktop aloud.
        pub screen_reader: bool = false => Accessibility / Shown: "Screen Reader" {
            words: "orca speech seeing blind", gnome: &["org.gnome.desktop.a11y.applications screen-reader-enabled"],
            plugin: Plugin::Never,
        },
        /// Whether the screen lights up for an alert sound.
        pub visual_alerts: bool = false => Accessibility / Shown: "Visual Alerts" {
            words: "hearing deaf flash bell", note: "Flash the screen for alerts.", plugin: Plugin::Read,
        },
        /// Whether the keyboard also opens for a field chosen without touching the screen.
        pub on_screen_keyboard: bool = false => Accessibility / Shown: "On-Screen Keyboard" {
            words: "typing touch virtual osk", note: "Show when typing, even without a touchscreen.",
            gnome: &["org.gnome.desktop.a11y.applications screen-keyboard-enabled"], plugin: Plugin::Never,
        },
        /// Whether lines and text stand out more, in the shell and in apps that ask for it.
        pub high_contrast: bool = false => Accessibility / Shown: "High Contrast" {
            words: "seeing vision borders outline", gnome: &["org.gnome.desktop.a11y.interface high-contrast"],
            plugin: Plugin::Read,
        },
        /// Whether all text is a quarter larger than its size in the settings of fonts.
        pub large_text: bool = false => Accessibility / Shown: "Large Text" {
            words: "seeing vision font size bigger", plugin: Plugin::Read,
        },
        /// Whether every output is zoomed in on from the start.
        pub zoom: bool = false => Accessibility / Shown: "Zoom" {
            words: "seeing vision magnifier magnify enlarge",
            gnome: &["org.gnome.desktop.a11y.applications screen-magnifier-enabled"], plugin: Plugin::Read,
        },
        /// How many times larger everything is when the zoom is turned on.
        pub zoom_factor: f64 = 2.0 => Accessibility / Shown: "Zoom Level" {
            range: Some((1.25, 20.)), words: "magnifier magnify factor", plugin: Plugin::Read,
            gnome: &["org.gnome.desktop.a11y.magnifier mag-factor"],
        },
        /// Which part of the output is shown as the pointer moves.
        pub zoom_follow: ZoomFollow = ZoomFollow::Proportional => Accessibility / Shown: "Zoom Follows the Pointer" {
            words: "magnifier magnify mouse tracking centered push edges", plugin: Plugin::Read,
            gnome: &["org.gnome.desktop.a11y.magnifier mouse-tracking"],
            import: Some(|said| match said[0]?.as_str()? {
                follow @ ("proportional" | "centered" | "push") => Some(follow.into()),
                _ => None,
            }),
        },
        /// Whether a modifier that is tapped counts for the next key, and one that is tapped twice until it is tapped again.
        pub sticky_keys: bool = false => Accessibility / Shown: "Sticky Keys" {
            words: "typing keyboard modifiers shift ctrl alt super latch lock", plugin: Plugin::Read,
            gnome: &["org.gnome.desktop.a11y.keyboard stickykeys-enable"],
        },
        /// Whether sticky keys turn off when a modifier and another key are pressed at once.
        pub sticky_keys_two_keys_off: bool = false => Accessibility / Shown: "Turn Off Sticky Keys with Two Keys" {
            words: "typing keyboard modifiers together", plugin: Plugin::Read,
            gnome: &["org.gnome.desktop.a11y.keyboard stickykeys-two-key-off"],
        },
        /// Whether a key counts only once it was held for a while.
        pub slow_keys: bool = false => Accessibility / Shown: "Slow Keys" {
            words: "typing keyboard hold accept", plugin: Plugin::Read,
            gnome: &["org.gnome.desktop.a11y.keyboard slowkeys-enable"],
        },
        /// How long that is.
        pub slow_keys_delay: u32 = 300 => Accessibility / Shown: "Slow Keys Delay" {
            range: DELAY, unit: "ms", words: "typing keyboard acceptance", plugin: Plugin::Read,
            gnome: &["org.gnome.desktop.a11y.keyboard slowkeys-delay"],
        },
        /// Whether a key that is pressed again right after it was let go does not count.
        pub bounce_keys: bool = false => Accessibility / Shown: "Bounce Keys" {
            words: "typing keyboard repeated double tremor debounce", plugin: Plugin::Read,
            gnome: &["org.gnome.desktop.a11y.keyboard bouncekeys-enable"],
        },
        /// How long after that it counts again.
        pub bounce_keys_delay: u32 = 300 => Accessibility / Shown: "Bounce Keys Delay" {
            range: DELAY, unit: "ms", words: "typing keyboard debounce", plugin: Plugin::Read,
            gnome: &["org.gnome.desktop.a11y.keyboard bouncekeys-delay"],
        },
        /// How sticky, slow and bounce keys say that they did something.
        pub key_feedback: KeyFeedback = KeyFeedback::Sound => Accessibility / Shown: "Keyboard Feedback" {
            words: "typing beep flash visual bell
 sticky slow bounce", plugin: Plugin::Read,
        },
    }
}

impl Accessibility {
    /// How much larger text is than the settings of fonts say.
    pub fn text(&self) -> f64 {
        if self.large_text { LARGE } else { 1. }
    }
}

#[cfg(test)]
mod tests {
    use crate::tests::read;

    #[test]
    fn large_text_is_a_quarter_larger_everywhere_and_leaves_the_users_scale() {
        let settings = read("[fonts]\nscale = 2.0\n[accessibility]\nlarge-text = true\n");
        assert_eq!((settings.fonts.scale, settings.accessibility.text()), (2., 1.25));
        assert_eq!(settings.title_bar().text_size, 44. / 3. * 2.5);
        assert_eq!(read("").accessibility.text(), 1.);
    }
}
