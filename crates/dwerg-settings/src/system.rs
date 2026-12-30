//! What the machine does by itself: the light at night, power, the lock, sound and the workspaces.

use toml::Value;

use crate::{
    layouts::{WorkspaceLayout, WorkspacePin},
    record::{Either, Kind, Plugin, Setting, choices, table},
};

/// A day, the longest that anything here waits.
const DAY: Option<(f64, f64)> = Some((0., 86_400.));

/// A number of seconds that GNOME has beside what it does then, where doing nothing is 0 here. What is neither that nor
/// to sleep can not be had here.
fn until_sleep(said: &[Option<&Value>]) -> Option<Value> {
    match said[1].and_then(Value::as_str) {
        Some("nothing") => Some(0.into()),
        Some("suspend") | None => said[0].cloned().or_else(|| Some(900.into())),
        Some(_) => None,
    }
}

table! {
    /// The colder and warmer light of the displays.
    pub struct NightLight {
        /// When the displays are warmer: never, from sunset to sunrise, or from one time to another as `20:00-06:00`.
        pub when: Either<Night, Times> = Either::This(Night::Off) => Displays / Shown: "Night Light" {
            words: "blue warm colour color temperature schedule",
            gnome: &[
                "org.gnome.settings-daemon.plugins.color night-light-enabled",
                "org.gnome.settings-daemon.plugins.color night-light-schedule-automatic",
                "org.gnome.settings-daemon.plugins.color night-light-schedule-from",
                "org.gnome.settings-daemon.plugins.color night-light-schedule-to",
            ],
            import: Some(night),
        },
        /// How warm, in kelvin. Less is warmer.
        pub temperature: u32 = 2700 => Displays / Shown: "Color Temperature" {
            range: Some((1700., 4700.)), unit: "K", words: "night light warm blue",
            gnome: &["org.gnome.settings-daemon.plugins.color night-light-temperature"],
        },
    }

    /// Power.
    pub struct Power {
        /// Seconds without input before the screensaver, or the automatic time for this display.
        pub screensaver: Option<u32> = None => Screensaver / Shown: "Screensaver" {
            note: "Automatic starts after 3 minutes on OLED displays and with the default screen timeout, or 5 minutes with a longer timeout.", range: DAY, zero: "Never", unit: "s", words: "screen saver oled burn-in idle", plugin: Plugin::Never,
        },
        /// The picture shown while the screen stays on.
        pub screensaver_style: ScreensaverStyle = ScreensaverStyle::Ascii => Screensaver / Shown: "Style" {
            words: "screensaver screen saver ascii clock ribbons blank", plugin: Plugin::Never,
        },
        /// Choose a visible style each time the screensaver starts.
        pub screensaver_shuffle: bool = false => Screensaver / Shown: "Shuffle Styles" {
            note: "Choose a different style each time from ASCII Art, Clock and Ribbons.", words: "screensaver random automatic", plugin: Plugin::Never,
        },
        /// Change the typeface each time the banner appears.
        pub shuffle_font: bool = true => Screensaver / Shown: "Shuffle Font" {
            note: "Change the ASCII lettering each time the screensaver starts.", words: "screensaver random automatic", plugin: Plugin::Never,
        },
        /// Words to render as ASCII art. Shown even when the session is locked.
        pub screensaver_text: String = "Dwerg".into() => Screensaver / Shown: "Text" {
            words: "screensaver screen saver ascii banner message", plugin: Plugin::Never,
        },
        /// The time without input, gamepads included, until a game no longer keeps a display on that is marked as OLED. By
        /// itself that is ten minutes.
        pub game_idle: Option<u32> = None => Power / Advanced: "Screensaver During Games" {
            note: "Gamepad input counts as activity.", range: DAY, zero: "Never", unit: "s", words: "oled burn-in paused gamepad", plugin: Plugin::Never,
        },
        /// The time without input until the screen goes off.
        pub screen_off: u32 = 300 => Power / Shown: "Turn Screen Off After" {
            range: DAY, zero: "Never", unit: "s", words: "blank idle delay sleep", gnome: &["org.gnome.desktop.session idle-delay"], plugin: Plugin::Never,
        },
        /// The time without input until the machine sleeps while it is plugged in.
        pub suspend_plugged: u32 = 900 => Power / Shown: "Suspend When Plugged In" {
            range: DAY, zero: "Never", unit: "s", words: "automatic sleep idle", plugin: Plugin::Never,
            gnome: &[
                "org.gnome.settings-daemon.plugins.power sleep-inactive-ac-timeout",
                "org.gnome.settings-daemon.plugins.power sleep-inactive-ac-type",
            ],
            import: Some(until_sleep),
        },
        /// The time without input until it sleeps on battery.
        pub suspend_battery: u32 = 900 => Power / Shown: "Suspend on Battery" {
            range: DAY, zero: "Never", unit: "s", words: "automatic sleep idle", plugin: Plugin::Never,
            gnome: &[
                "org.gnome.settings-daemon.plugins.power sleep-inactive-battery-timeout",
                "org.gnome.settings-daemon.plugins.power sleep-inactive-battery-type",
            ],
            import: Some(until_sleep),
        },
        /// Whether the screen is darker for a while before it goes off.
        pub dim: bool = true => Power / Shown: "Dim Screen Before It Turns Off" {
            words: "idle brightness", gnome: &["org.gnome.settings-daemon.plugins.power idle-dim"], plugin: Plugin::Never,
        },
        /// What the power button does.
        pub button: PowerButton = PowerButton::Suspend => Power / Shown: "Power Button" {
            words: "sleep shut down hibernate", gnome: &["org.gnome.settings-daemon.plugins.power power-button-action"],
            plugin: Plugin::Never,
            import: Some(|said| Some(match said[0]?.as_str()? {
                "suspend" => "suspend",
                "hibernate" => "hibernate",
                "interactive" => "ask",
                "nothing" => "nothing",
                _ => return None,
            }.into())),
        },
        /// What closing the lid does, without another display.
        pub lid: Lid = Lid::Suspend => Power / Shown: "When the Lid Closes" {
            note: "Applies when there’s no external display.", words: "laptop sleep suspend lock closed", plugin: Plugin::Never,
        },
        /// The same while there is another display.
        pub lid_docked: Lid = Lid::Nothing => Power / Advanced: "When the Lid Closes with an External Display" {
            words: "laptop sleep suspend lock dock monitor closed another", plugin: Plugin::Never,
        },
        /// How long the machine sleeps before it hibernates, where it can. Counts each time it goes to sleep, whatever had it
        /// do so.
        pub hibernate_after: u32 = 0 => Power / Shown: "Hibernate After" {
            note: "Suspend uses a little power. Hibernation uses none and takes longer to wake.",
            range: DAY, zero: "Never", unit: "s", words: "hibernation sleep suspend battery drain disk", plugin: Plugin::Never,
        },
        /// How full the battery is charged, in percent, where the machine has a limit for it.
        pub charge_limit: u32 = 100 => Power / Shown: "Charge Limit" {
            note: "A battery that is not charged all the way lasts for more years.",
            range: Some((50., 100.)), unit: "%", words: "battery health threshold maximum stop charging 80", plugin: Plugin::Never,
        },
        /// Whether a battery that is low turns on the power saver.
        pub saver_on_low_battery: bool = true => Power / Shown: "Power Saver on Low Battery" {
            words: "battery low profile automatic", plugin: Plugin::Never,
            gnome: &["org.gnome.settings-daemon.plugins.power power-saver-profile-on-low-battery"],
        },
        /// Whether the built-in display follows the light in the room, where a sensor sees it. A brightness that the user
        /// sets is kept as the distance from that.
        pub automatic_brightness: bool = true => Displays / Shown: "Automatic Brightness" {
            words: "ambient light sensor adaptive dim bright", plugin: Plugin::Never,
            gnome: &["org.gnome.settings-daemon.plugins.power ambient-enabled"],
        },
        /// Whether the keyboard is lit in the dark and not in the light, where a sensor sees it.
        pub automatic_keyboard_light: bool = false => Keyboard / Shown: "Automatic Keyboard Light" {
            words: "ambient light sensor backlight keys glow", plugin: Plugin::Never,
        },
    }

    /// The lock screen.
    pub struct Lock {
        /// Require authentication as soon as the screensaver starts, before the screen-off delay.
        pub on_screensaver: bool = false => Privacy / Shown: "Lock When the Screensaver Starts" {
            words: "screensaver password idle", plugin: Plugin::Never,
        },
        /// Whether the screen is locked after it went off.
        pub on_screen_off: bool = true => Privacy / Shown: "Automatic Screen Lock" {
            words: "password blank", gnome: &["org.gnome.desktop.screensaver lock-enabled"], plugin: Plugin::Never, opens: true,
        },
        /// The time from then until it is locked.
        pub delay: u32 = 0 => Privacy / Shown: "Screen Lock Delay" {
            range: DAY, zero: "At Once", unit: "s", words: "password blank", gnome: &["org.gnome.desktop.screensaver lock-delay"],
            plugin: Plugin::Never, opens: true,
        },
        /// Whether a finger unlocks it, where there is a reader.
        pub fingerprint: bool = true => Fingerprint / Shown: "Unlock with Fingerprint" {
            note: "Applies to the lock screen, not to password dialogs.",
            words: "touch id finger biometric", plugin: Plugin::Never,
        },
    }

    /// What is seen to while nobody looks.
    pub struct Housekeeping {
        /// Whether apps that nobody sees or hears run on the efficient cores.
        pub efficiency_cores: bool = true => Power / Shown: "Hidden Apps on Efficient Cores" {
            note: "For processors with two kinds of cores. Apps you can't see or hear use less power. Games and terminals keep all cores.",
            words: "battery cpu processor performance background efficiency saving", plugin: Plugin::Never,
        },
    }

    /// What the next login begins with.
    pub struct Session {
        /// Whether windows come back where they were.
        pub restore: bool = true => Privacy / Shown: "Restore Windows After Login" {
            note: "Windows go back to their display, workspace and size when their app opens them again.",
            words: "session logout log out reopen remember position forget saved", plugin: Plugin::Never,
        },
    }

    /// New versions of what is installed.
    pub struct Updates {
        /// How often they are looked for.
        pub check: UpdateCheck = UpdateCheck::Daily => About / Shown: "Check for Updates" {
            note: "You get one notification when there are updates. Nothing is installed by itself.",
            words: "software system firmware packages upgrade automatic new version", plugin: Plugin::Never,
        },
    }

    /// Sound.
    pub struct Sound {
        /// How much a press of a volume key changes, in percent.
        pub volume_step: u32 = 6 => Sound / Advanced: "Volume Step" {
            range: Some((1., 20.)), unit: "%", words: "keys louder",
            gnome: &["org.gnome.settings-daemon.plugins.media-keys volume-step"],
        },
        /// The loudest there is, in percent.
        pub maximum: u32 = 100 => Sound / Shown: "Loudest Volume" {
            range: Some((100., 150.)), unit: "%", words: "over-amplification above 100 louder",
            gnome: &["org.gnome.desktop.sound allow-volume-above-100-percent"],
            import: Some(|said| Some(if said[0]?.as_bool()? { 150 } else { 100 }.into())),
        },
    }

    /// Notifications.
    pub struct Notifications {
        /// Where their banners are.
        pub position: Position = Position::Top => Notifications / Shown: "Position" { words: "banner place corner edge" },
        /// How many seconds a banner stays, or `until-closed`.
        pub time: Either<UntilClosed, u32> = Either::That(4) => Notifications / Shown: "Time on Screen" {
            range: Some((1., 60.)), unit: "s", words: "banner duration seconds stay",
        },
        /// Whether they go into the list without a banner.
        pub do_not_disturb: bool = false => Notifications / Shown: "Do Not Disturb" {
            words: "banner silent quiet focus", gnome: &["org.gnome.desktop.notifications show-banners"],
            import: Some(|said| Some((!said[0]?.as_bool()?).into())),
        },
    }

    /// Workspaces.
    pub struct Workspaces {
        /// How workspaces move when leaving a free workspace.
        pub free_direction: WorkspaceDirection = WorkspaceDirection::Horizontal => Workspaces / Shown: "Free" {
            words: "switch direction axis horizontal vertical floating swipe",
        },
        /// How workspaces move when leaving a split workspace.
        pub dwindle_direction: WorkspaceDirection = WorkspaceDirection::Horizontal => Workspaces / Shown: "Split" {
            words: "switch direction axis horizontal vertical dwindle tiling swipe",
        },
        /// Keep sideways movement for columns by default.
        pub scrolling_direction: WorkspaceDirection = WorkspaceDirection::Vertical => Workspaces / Shown: "Scrolling" {
            words: "switch direction axis horizontal vertical tiling swipe",
        },
        /// How many there are, or `dynamic` for one more than are in use.
        pub count: Either<Dynamic, u32> = Either::This(Dynamic::Dynamic) => Workspaces / Shown: "Number of Workspaces" {
            range: Some((1., 36.)), words: "virtual desktops fixed dynamic",
            gnome: &["org.gnome.mutter dynamic-workspaces", "org.gnome.desktop.wm.preferences num-workspaces"],
            import: Some(|said| match said[0].and_then(Value::as_bool) {
                Some(false) => Some(said[1].cloned().unwrap_or_else(|| 4.into())),
                _ => Some("dynamic".into()),
            }),
        },
        /// Display names by workspace number, shown beside the dots in the bar. Leave a name empty to skip it.
        pub names: Vec<String> = Vec::new() => Workspaces / Shown: "Names" {
            words: "workspace display names rename labels virtual desktops bar", gnome: &["org.gnome.desktop.wm.preferences workspace-names"],
        },
        /// Which displays have them.
        pub displays: Workspread = Workspread::Primary => Workspaces / Shown: "Displays" {
            words: "monitors virtual desktops switch independent together separate per",
            gnome: &["org.gnome.mutter workspaces-only-on-primary"],
            import: Some(|said| Some(if said[0]?.as_bool()? { "primary" } else { "together" }.into())),
        },
        /// Which display has a workspace, by its number. It counts while each display has its own ones and their number is
        /// a fixed one. The others are on the primary display.
        pub pin: Vec<WorkspacePin> = Vec::new() => Workspaces / Shown: "Workspaces of a Display" {
            words: "monitors pin assign",
        },
        /// How windows share single workspaces, by their numbers. It counts while there is a fixed number of workspaces.
        pub layout: Vec<WorkspaceLayout> = Vec::new() => Workspaces / Shown: "Layouts" {
            words: "tiling", plugin: Plugin::Read,
        },
    }
}

choices! {
    /// What is over a display before it switches off.
    pub enum ScreensaverStyle {
        /// Custom text as ASCII art.
        Ascii = "ascii": "ASCII Art",
        /// The local time.
        Clock = "clock": "Clock",
        /// Light against black.
        Ribbons = "ribbons": "Ribbons",
        /// Black only.
        Blank = "blank": "Blank",
    }

    /// The axis along which the next workspace comes into view.
    pub enum WorkspaceDirection {
        /// Left and right.
        Horizontal = "horizontal": "Horizontal",
        /// Up and down.
        Vertical = "vertical": "Vertical",
    }

    /// Which displays have workspaces.
    pub enum Workspread {
        /// The primary one. Every other one has a single workspace that stays.
        Primary = "primary": "Primary Display Only",
        /// All, which switch as one.
        Together = "together": "All Displays Together",
        /// All, and each switches by itself.
        Separate = "separate": "Each Display by Itself",
    }

    /// When the night light is on without times of the user's own.
    pub enum Night {
        /// Never.
        Off = "off": "Off",
        /// From sunset to sunrise.
        Sun = "sun": "Sunset to Sunrise",
    }

    /// What a press of the power button does.
    pub enum PowerButton {
        /// Has the machine sleep.
        Suspend = "suspend": "Suspend",
        /// Has it write its memory to the disk and go off. Where it can not, it sleeps.
        Hibernate = "hibernate": "Hibernate",
        /// Asks.
        Ask = "ask": "Ask What to Do",
        /// Turns it off.
        PowerOff = "power-off": "Power Off",
        /// Nothing.
        Nothing = "nothing": "Do Nothing",
    }

    /// How often updates are looked for.
    pub enum UpdateCheck {
        /// Once a day.
        Daily = "daily": "Daily",
        /// Once a week.
        Weekly = "weekly": "Weekly",
        /// Only when the user asks.
        Never = "never": "Never",
    }

    /// What happens when the lid is closed.
    pub enum Lid {
        /// The session is locked and the machine sleeps.
        Suspend = "suspend": "Suspend",
        /// The session is locked and the machine hibernates. Where it can not, it sleeps.
        Hibernate = "hibernate": "Hibernate",
        /// The session is locked.
        Lock = "lock": "Lock",
        /// Nothing.
        Nothing = "nothing": "Do Nothing",
    }

    /// Where the banners of notifications are.
    pub enum Position {
        /// In the upper left corner.
        TopLeft = "top-left": "Top Left",
        /// In the middle of the upper edge.
        Top = "top": "Top",
        /// In the upper right corner.
        TopRight = "top-right": "Top Right",
        /// In the lower left corner.
        BottomLeft = "bottom-left": "Bottom Left",
        /// In the middle of the lower edge.
        Bottom = "bottom": "Bottom",
        /// In the lower right corner.
        BottomRight = "bottom-right": "Bottom Right",
    }

    /// A banner without an end.
    pub enum UntilClosed {
        /// It stays until somebody closes it.
        UntilClosed = "until-closed": "Until Closed",
    }

    /// As many workspaces as are needed.
    pub enum Dynamic {
        /// One more than are in use.
        Dynamic = "dynamic": "Dynamic",
    }
}

fn night(said: &[Option<&Value>]) -> Option<Value> {
    if !said[0]?.as_bool()? {
        return Some("off".into());
    }
    if said[1].and_then(Value::as_bool).unwrap_or(true) {
        return Some("sun".into());
    }
    let time = |said: Option<&Value>, usual: f64| {
        let minutes = (said.and_then(Value::as_float).unwrap_or(usual) * 60.).round() as u32 % Times::DAY;
        format!("{:02}:{:02}", minutes / 60, minutes % 60)
    };
    Some(format!("{}-{}", time(said[2], 20.), time(said[3], 6.)).into())
}

/// From one time of the day to another, which may be the next day's: `20:00-06:00`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Times {
    /// Where it begins, in minutes after midnight.
    pub from: u32,
    /// Where it ends.
    pub to: u32,
}

impl Times {
    const DAY: u32 = 24 * 60;

    /// Whether a minute of the day is in it.
    pub fn contains(&self, minute: u32) -> bool {
        let after = |minute: u32| (minute + Self::DAY - self.from) % Self::DAY;
        after(minute) < after(self.to)
    }
}

impl TryFrom<String> for Times {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        let time = |text: &str| {
            let (hour, minute) = text.split_once(':')?;
            let number = |text: &str, end: u32| {
                let digits = (1..=2).contains(&text.len()) && text.bytes().all(|digit| digit.is_ascii_digit());
                digits.then(|| text.parse::<u32>().ok()).flatten().filter(|number| *number < end)
            };
            Some(number(hour, 24)? * 60 + number(minute, 60)?)
        };
        let both = text.split_once('-').and_then(|(from, to)| Some((time(from.trim())?, time(to.trim())?)));
        both.filter(|(from, to)| from != to).map(|(from, to)| Self { from, to }).ok_or("no two times")
    }
}

impl From<Times> for String {
    fn from(Times { from, to }: Times) -> Self {
        format!("{:02}:{:02}-{:02}:{:02}", from / 60, from % 60, to / 60, to % 60)
    }
}

impl Setting for Times {
    fn kind() -> Kind {
        Kind::Times
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_go_over_midnight() {
        let times = |text: &str| Times::try_from(text.to_owned());
        let night = times("20:00-6:30").unwrap();
        assert_eq!(String::from(night), "20:00-06:30");
        assert_eq!([19 * 60 + 59, 20 * 60, 0, 389, 390].map(|at| night.contains(at)), [false, true, true, true, false]);
        assert!(times("9:00-17:00").unwrap().contains(600));
        for wrong in ["", "20:00", "24:00-6:00", "20:60-6:00", "+1:00-2:00", "6:00-06:00", "20-6"] {
            times(wrong).unwrap_err();
        }
    }
}
