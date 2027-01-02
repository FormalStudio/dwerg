//! Every text the shell shows or has read out, in one place so that it can be translated. What stands alone has header
//! capitals, as GNOME writes its menu items, buttons and tooltips. What runs on after something else has none.

use std::time::Duration;

use dwerg_services::{
    calendar::Ago,
    machine::{
        power::{Battery, Flow, Profile},
        session::End,
    },
    run::Mistake,
};
use dwerg_ui::gpui::SharedString;

pub const NEW_WINDOW: &str = "New Window";
pub const PIN: &str = "Pin to Dash";
pub const UNPIN: &str = "Unpin";
pub const QUIT: &str = "Quit";

/// The ways the windows of a workspace can be laid out.
pub const WINDOW_LAYOUT: &str = "Window Layout";
pub const FREE: &str = "Free";
pub const SPLIT: &str = "Split";
pub const SCROLLING: &str = "Scrolling";

/// The ways to use more than one display. The last ones are for a laptop, for two monitors and for more.
pub const DISPLAYS: &str = "Displays";
pub const MIRROR: &str = "Mirror";
pub const JOIN: &str = "Join Displays";
pub const EXTERNAL_ONLY: &str = "External Only";
pub const BUILT_IN_ONLY: &str = "Built-in Only";
pub const MAIN_ONLY: &str = "Main Display Only";
pub const SECOND_ONLY: &str = "Second Display Only";
pub const OTHERS_ONLY: &str = "Other Displays Only";

pub const WINDOW_MENU: &str = "Window Menu";
pub const DESKTOP_MENU: &str = "Desktop Menu";
pub const AS_THE_DISPLAY: &str = "As the Display";
pub const HIDE: &str = "Hide";
pub const MAXIMIZE: &str = "Maximize";
pub const RESTORE: &str = "Restore";
pub const MOVE: &str = "Move";
pub const RESIZE: &str = "Resize";
pub const ON_TOP: &str = "Always on Top";
pub const ON_ALL_WORKSPACES: &str = "Always on Visible Workspace";
pub const OPEN_HERE: &str = "Always Open Here";
pub const WORKSPACE_LEFT: &str = "Move to Workspace Left";
pub const WORKSPACE_RIGHT: &str = "Move to Workspace Right";
pub const DISPLAY_LEFT: &str = "Move to Monitor Left";
pub const DISPLAY_RIGHT: &str = "Move to Monitor Right";
pub const DISPLAY_UP: &str = "Move to Monitor Up";
pub const DISPLAY_DOWN: &str = "Move to Monitor Down";
pub const CLOSE: &str = "Close";

/// What the bar of the display for the volume keys measures, for a screen reader.
pub const VOLUME: &str = "Volume";
pub const MICROPHONE: &str = "Microphone";
pub const BRIGHTNESS: &str = "Brightness";
pub const EXTRA_BRIGHTNESS: &str = "Extra Brightness";

pub const TOP_BAR: &str = "Top Bar";
pub const MORE_ICONS: &str = "More Icons";
pub const SYSTEM: &str = "System";
pub const DASH: &str = "Dash";
/// The button of the app grid.
pub const APPS: &str = "Apps";
/// In the search entry while nothing is written there.
pub const SEARCH_HINT: &str = "Type to search";
pub const NO_APPS: &str = "No Apps";
pub const PREVIOUS_PAGE: &str = "Previous Page";
pub const NEXT_PAGE: &str = "Next Page";

/// The page of the grid, for a screen reader.
pub fn page(number: usize) -> SharedString {
    format!("Page {number}").into()
}

/// The range of apps shown in search.
pub fn range(start: usize, end: usize, total: usize) -> SharedString {
    if start == end { format!("{start} of {total}").into() } else { format!("{start}–{end} of {total}").into() }
}

pub const OPEN_SETTINGS_FILE: &str = "Open Settings File";
pub const SETTINGS: &str = "Settings";
pub const COPY_RESULT: &str = "Copy Result";
pub const NO_RESULTS: &str = "No Results";
/// While apps take their time.
pub const SEARCHING: &str = "Searching…";

/// What an app has found beside the results that are shown.
pub fn more_results(count: usize) -> String {
    format!("{count} More")
}

pub const CLEAR: &str = "Clear";
/// An app that says neither its name nor its id.
pub const UNKNOWN_APP: &str = "Unknown App";

/// What the desktop calls itself in a notification of its own.
pub const NOTIFICATIONS: &str = "Notifications";
pub const NO_NOTIFICATIONS: &str = "No Notifications";
pub const EXPAND: &str = "Expand";
pub const COLLAPSE: &str = "Collapse";
pub const CALENDAR: &str = "Calendar";
pub const MONTH_BEFORE: &str = "Previous Month";
pub const MONTH_AFTER: &str = "Next Month";
pub const WORLD_CLOCKS: &str = "World Clocks";
pub const TODAY: &str = "Today";
pub const TOMORROW: &str = "Tomorrow";
pub const NO_EVENTS: &str = "No Events";
pub const ALL_DAY: &str = "All Day";

/// A day that has events, for a screen reader.
pub fn with_events(day: &str) -> SharedString {
    format!("{day}, Has Events").into()
}

/// How long ago a notification came.
pub fn ago(ago: Ago) -> SharedString {
    let some = |count: u32, one: &str| match count {
        1 => format!("1 {one} ago"),
        _ => format!("{count} {one}s ago"),
    };
    let said = match ago {
        Ago::Now => "Just now".into(),
        Ago::Minutes(count) => some(count, "minute"),
        Ago::Hours(count) => some(count, "hour"),
        Ago::Yesterday => "Yesterday".into(),
        Ago::Days(count) => some(count, "day"),
        Ago::Weeks(count) => some(count, "week"),
        Ago::Months(count) => some(count, "month"),
        Ago::Years(count) => some(count, "year"),
    };
    said.into()
}

/// One for all that came while a game was played.
pub fn while_you_played(count: usize) -> String {
    format!("{count} notifications while you played")
}

/// The same for all that came while the session was locked.
pub fn while_you_were_away(count: usize) -> String {
    format!("{count} notifications while you were away")
}

/// Names in one line, like `Mail, Files and Notes`.
pub fn list(names: &[SharedString]) -> String {
    match names {
        [] => String::new(),
        [one] => one.to_string(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

/// The clock, with whether there is something the user has not seen.
pub fn with_news(clock: &str) -> SharedString {
    format!("{clock}, new notifications").into()
}

/// The week's number before its days, for a screen reader.
pub fn week(number: u32) -> SharedString {
    format!("Week {number}").into()
}

pub const EMOJI: &str = "Emoji";
/// In the picker while nothing is typed.
pub const SEARCH: &str = "Search";
/// In place of the name of an emoji that went to the clipboard.
pub const COPIED: &str = "Copied";
pub const KEEP_OPEN: &str = "Keep Open";
pub const SKIN_TONE: &str = "Skin Tone";
pub const LEFT_PERSON: &str = "Left Person";
pub const RIGHT_PERSON: &str = "Right Person";
/// The sections of the picker, in its order.
pub const EMOJI_SECTIONS: [&str; 11] = [
    "Most used",
    "Smileys and emotion",
    "People and body",
    "Animals and nature",
    "Food and drink",
    "Travel and places",
    "Activities",
    "Objects",
    "Symbols",
    "Flags",
    "Characters",
];
/// What comes after the name of an emoji with a skin tone, from none to the darkest.
pub const SKIN_TONES: [&str; 6] = ["no skin tone", "light", "medium light", "medium", "medium dark", "dark"];

pub fn nothing_found(text: &str) -> SharedString {
    format!("Nothing found for “{text}”").into()
}

/// An emoji by its name with the skin tones of one or two people.
pub fn toned(name: &str, tones: &[u8]) -> SharedString {
    let tones: Vec<_> = tones.iter().filter_map(|tone| SKIN_TONES.get(usize::from(*tone))).copied().collect();
    format!("{name}, {}", tones.join(" and ")).into()
}

pub const LOCK: &str = "Lock Screen";
pub const LOCK_HINT: &str = "Click or press a key";
pub const LOCK_SEEN: &str = "The lock screen is being shared";
pub const PASSWORD: &str = "Password";
pub const CAPS_LOCK: &str = "Caps lock is on";
pub const LOCK_WRONG: &str = "Sorry, that didn’t work. Please try again.";
pub const LOCK_STOPPED: &str = "Your password couldn’t be checked. Try again.";

/// The login screen.
pub const LOGIN: &str = "Log in";
pub const USERNAME: &str = "Username";
pub const USERS: &str = "Users";
pub const SWITCH_USER: &str = "Switch user";
pub const OTHER_USER: &str = "Other user";
pub const NOT_LISTED: &str = "Not listed?";
pub const BACK: &str = "Back";
pub const GO_ON: &str = "Next";
pub const DESKTOP: &str = "Desktop";
pub const NO_USERNAME: &str = "Enter a username.";
pub const LOGIN_CHECKS: &str = "Checking…";
pub const ANSWER: &str = "Answer";
pub const READ_MESSAGE: &str = "Read message";
pub const SYSTEM_MESSAGE: &str = "System message";
pub const EXPIRED: &str = "Your password has expired.";
pub const CURRENT_PASSWORD: &str = "Current password";
pub const NEW_PASSWORD: &str = "New password";
pub const CONFIRM_PASSWORD: &str = "Confirm new password";
pub const CHANGE_PASSWORD: &str = "Change password";
pub const NO_SESSION: &str = "The desktop couldn’t start.";
pub const TRY_AGAIN: &str = "Try again";
pub const ACCESSIBILITY: &str = "Accessibility";
pub const KEYBOARD_LAYOUT: &str = "Keyboard layout";
pub fn keyboard_layout(name: &str) -> SharedString {
    format!("Keyboard layout, {name}").into()
}
pub const LARGE_TEXT: &str = "Large text";
pub const HIGH_CONTRAST: &str = "High contrast";
pub const REDUCE_MOTION: &str = "Reduce motion";
pub const POWER: &str = "Power";
pub const RESTART_TITLE: &str = "Restart the computer?";
pub const RESTART_REFUSED: &str = "The computer couldn’t restart.";
pub const POWER_OFF_TITLE: &str = "Power off the computer?";
pub const POWER_OFF_REFUSED: &str = "The computer couldn’t power off.";
pub const CHOOSE_DESKTOP: &str = "Choose desktop";
pub fn did_not_start(desktop: &str) -> SharedString {
    format!("{desktop} couldn’t start.").into()
}
pub fn use_desktop(desktop: &str) -> SharedString {
    format!("Use {desktop}").into()
}

/// The desktop that a login opens.
pub fn desktop(name: &str) -> SharedString {
    format!("{DESKTOP}, {name}").into()
}

/// Until the next password is looked at.
pub fn lock_waits(seconds: u64) -> SharedString {
    format!("Try again in {seconds} {}", if seconds == 1 { "second" } else { "seconds" }).into()
}

/// A program that keeps a drive.
pub fn process(name: &str, id: u32) -> SharedString {
    format!("{name} ({id})").into()
}

/// The popup that runs a command.
pub const RUN: &str = "Run a Command";
pub const RUN_HINT: &str = "Press Ctrl and Enter to run it in a terminal";

/// Why a line started nothing.
pub fn mistake(mistake: &Mistake) -> SharedString {
    match mistake {
        Mistake::Empty => RUN_HINT.into(),
        Mistake::OpenQuote => "A quotation mark isn’t closed".into(),
        Mistake::NoProgram(name) => format!("“{name}” wasn’t found").into(),
    }
}

/// The dialog of polkit.
pub const AUTHENTICATION: &str = "Authentication Required";
pub const AUTHENTICATE: &str = "Authenticate";
pub const CANCEL: &str = "Cancel";
/// The user that may do everything.
pub const ADMINISTRATOR: &str = "Administrator";

/// The dialog that asks whether an app may have all keys.
pub const ALL_KEYS: &str = "Allow Use of All Keys?";
pub const ALLOW: &str = "Allow";
pub const DENY: &str = "Deny";

/// The dialog that asks what an app may see.
pub const SHARE: &str = "Share Your Screen?";
pub const SHARE_ONE: &str = "Choose a display or a window that this app can see until you stop it.";
pub const SHARE_SEVERAL: &str = "Choose the displays and windows that this app can see until you stop it.";
pub const SHARE_YES: &str = "Share";
/// The same for one that wants to use the user's hands, or to have what they do.
pub const CONTROL: &str = "Allow Remote Control?";
pub const CONTROL_AND_SHARE: &str = "Choose what this app can see. It can also use your";
pub const CONTROL_ALONE: &str = "Until you stop it, this app can use your";
pub const CAPTURE: &str = "Share Your Mouse and Keyboard?";
pub const CAPTURE_TEXT: &str =
    "When you move the pointer past the edge of a display, what you do goes to this app until you stop it.";

/// What an app can use, by whether that is the keyboard, the pointer and the touchscreen.
pub fn control(start: &str, keyboard: bool, pointer: bool, touch: bool) -> SharedString {
    let all = [(keyboard, "keyboard"), (pointer, "mouse"), (touch, "touchscreen")];
    let names: Vec<_> = all.into_iter().filter_map(|(has, name)| has.then_some(name)).collect();
    let what = match &names[..] {
        [all @ .., last] if !all.is_empty() => format!("{} and {last}", all.join(", ")),
        names => names.concat(),
    };
    format!("{start} {what}.").into()
}

/// The keys that an app hears of, in the dialog where the user can press others.
pub const PRESS_KEYS: &str = "Press Keys";
pub const NO_KEYS: &str = "None";
pub const REMEMBER: &str = "Remember for this app";
/// The same for one picture and for a colour, over the whole display.
pub const MARK_AREA: &str = "Drag over a piece of the screen, or click for all of it";
pub const PICK_COLOUR: &str = "Click on a color";

/// How large a display is.
pub fn display((width, height): (i32, i32)) -> SharedString {
    format!("{width} \u{d7} {height}").into()
}

/// The dialog over a window whose app does not answer.
pub const NOT_RESPONDING: &str = "App Is Not Responding";
pub const WAIT_OR_END: &str =
    "You can wait a while for it to go on, or force it to quit. What is not saved in it is lost then.";
pub const FORCE_QUIT: &str = "Force Quit";
pub const WAIT: &str = "Wait";

/// `way_back` is the shortcut that ends it. Without one there are the keys that nothing can take.
pub fn all_keys(way_back: &str) -> SharedString {
    let back = match way_back {
        "" => "No shortcut is set to get them back. Ctrl+Alt+F3 always takes you out of it.".into(),
        keys => format!("Press {keys} to get your shortcuts back."),
    };
    format!("This app wants to get every key you press, including desktop shortcuts. {back}").into()
}

/// The same for one that may want to draw over games.
pub const OVERLAYS: &str = "Allow Overlay Over Games?";
pub const OVERLAYS_TEXT: &str = "This app can then draw over other windows and see which game is running.";

/// The panel of what plays.
pub const NOW_PLAYING: &str = "Now Playing";
pub const OPEN_PLAYER: &str = "Open player";
pub const LIKED: &str = "Liked, remove like";
pub const NOT_LIKED: &str = "Not liked, like track";
pub const POSITION: &str = "Playback position";
pub const SHUFFLE_ON: &str = "Shuffle on";
pub const SHUFFLE_OFF: &str = "Shuffle off";
pub const PREVIOUS: &str = "Previous track";
pub const PLAY: &str = "Play";
pub const PAUSE: &str = "Pause";
pub const NEXT: &str = "Next track";
pub const REPEAT_OFF: &str = "Repeat off";
pub const REPEAT_PLAYLIST: &str = "Repeat playlist";
pub const REPEAT_TRACK: &str = "Repeat track";
pub const CONNECT: &str = "Connect to Cider";
pub const CONNECTING: &str = "Waiting for Cider…";
/// The choice of a player, one that has no name, and the choice that is made by itself.
pub const SOURCE: &str = "Source";
pub const PLAYER: &str = "Player";
pub const AUTOMATIC: &str = "Automatic";

/// Goes to the window of a player.
pub fn open(player: &str) -> SharedString {
    format!("Open {player}").into()
}

/// The quick settings: what their tiles and their menus are called.
pub const WIRED: &str = "Wired";
pub const WIFI: &str = "Wi-Fi";
pub const VPN: &str = "VPN";
pub const BLUETOOTH: &str = "Bluetooth";
pub const POWER_MODE: &str = "Power Mode";
pub const DARK_STYLE: &str = "Dark Style";
pub const NIGHT_LIGHT: &str = "Night Light";
pub const UNTIL_TOMORROW: &str = "Off Until Tomorrow";
pub const NOWHERE: &str = "Location Unknown";
pub const DO_NOT_DISTURB: &str = "Do Not Disturb";
pub const KEEP_AWAKE: &str = "Keep Awake";
pub const KEYBOARD_LIGHT: &str = "Keyboard Light";
/// The same on a tile, which has less room.
pub const KEYBOARD: &str = "Keyboard";
pub const LIGHTS: [&str; 3] = ["Off", "Low", "High"];
pub const AIRPLANE_MODE: &str = "Airplane Mode";
/// Files of devices in the same room.
pub const NEARBY_SHARING: &str = "Nearby Sharing";
/// The same on a tile, which has less room.
pub const NEARBY: &str = "Nearby";
pub const SHARING_SETTINGS: &str = "Sharing Settings";
pub const UNAVAILABLE: &str = "Unavailable";
pub const HIDDEN: &str = "Hidden";
pub const STARTING: &str = "Starting";
pub const SOUND_OUTPUT: &str = "Sound Output";
pub const SOUND_INPUT: &str = "Sound Input";
pub const POWER_MENU: &str = "Power Off Menu";
pub const SUSPEND: &str = "Suspend";
pub const RESTART: &str = "Restart";
pub const POWER_OFF: &str = "Power Off";
pub const LOG_OUT: &str = "Log Out";
pub const LOGGING_OUT: &str = "Logging Out…";
/// The same in the power menu, where a question comes first.
pub const RESTART_ASKS: &str = "Restart\u{2026}";
pub const POWER_OFF_ASKS: &str = "Power Off\u{2026}";
pub const LOG_OUT_ASKS: &str = "Log Out\u{2026}";
pub const SWITCH_USER_ASKS: &str = "Switch User\u{2026}";
pub const LOGGED_IN: &str = "Logged in";
pub const UNTIL_TURNED_OFF: &str = "Until Turned Off";
/// What a menu says when there is nothing to choose, or it did not work.
pub const WIFI_OFF: &str = "Wi-Fi is turned off";
pub const NO_NETWORKS: &str = "No networks in reach";
pub const ALL_NETWORKS: &str = "All Networks";
pub const WRONG_PASSWORD: &str = "Wrong password. Please try again.";
pub const ENTERPRISE: &str = "This network has to be set up first";
pub const NOT_JOINED: &str = "The network did not answer";
pub const BLUETOOTH_OFF: &str = "Bluetooth is turned off";
pub const NO_DEVICES: &str = "No devices are paired";
pub const BACKGROUND_APPS: &str = "Background Apps";
/// Over the apps in that menu.
pub const WITHOUT_WINDOW: &str = "Apps that run without a window";

/// Ends an app.
pub fn quit(app: &str) -> SharedString {
    format!("{QUIT} {app}").into()
}

/// What the row with those apps says.
pub fn background_apps(count: usize) -> SharedString {
    match count {
        0 => "No Background Apps".into(),
        1 => "1 Background App".into(),
        _ => format!("{count} Background Apps").into(),
    }
}

pub fn profile(profile: Profile) -> &'static str {
    match profile {
        Profile::PowerSaver => "Power Saver",
        Profile::Balanced => "Balanced",
        Profile::Performance => "Performance",
    }
}

/// How many devices are connected.
pub fn connected(count: usize) -> SharedString {
    format!("{count} Connected").into()
}

pub fn percent(percent: u8) -> SharedString {
    format!("{percent}%").into()
}

/// How long devices nearby see the computer.
pub fn visible(minutes: u32) -> SharedString {
    format!("Visible, {minutes} min").into()
}

/// The time that something is wanted for.
pub fn minutes(minutes: u32) -> SharedString {
    match (minutes / 60, minutes % 60) {
        (1, 0) => "1 Hour".into(),
        (hours, 0) => format!("{hours} Hours").into(),
        _ => format!("{minutes} Minutes").into(),
    }
}

/// How long the machine is kept awake, or an event of the day before goes on, by the clock.
pub fn until(time: &str) -> SharedString {
    format!("Until {time}").into()
}

/// The battery, for a screen reader.
pub fn battery(Battery { charge, flow }: Battery) -> SharedString {
    let time = |time: Option<Duration>, what: &str| {
        let minutes = time.map(|time| time.as_secs() / 60).filter(|minutes| *minutes > 0);
        minutes.map(|minutes| format!(", {}:{:02} {what}", minutes / 60, minutes % 60)).unwrap_or_default()
    };
    let flow = match flow {
        Flow::Out(left) => time(left, "left"),
        Flow::In(left) => format!(", charging{}", time(left, "until full")),
        Flow::Rests => ", plugged in".into(),
        Flow::Full => ", full".into(),
    };
    format!("Battery {charge}%{flow}").into()
}

/// The dialog before the session ends, which it is called by.
pub fn end(end: End) -> &'static str {
    match end {
        End::LogOut => LOG_OUT,
        End::Restart => RESTART,
        End::PowerOff => POWER_OFF,
    }
}

/// What that says when apps would lose something.
pub const UNSAVED: &str = "Some apps are busy or have unsaved work";

/// When it goes on by itself.
pub fn ends_in(end: End, seconds: u64) -> SharedString {
    let what = match end {
        End::LogOut => "You will be logged out",
        End::Restart => "The system will restart",
        End::PowerOff => "The system will power off",
    };
    let unit = if seconds == 1 { "second" } else { "seconds" };
    format!("{what} automatically in {seconds} {unit}").into()
}

/// The button of the quick settings, with how full the battery is when that is beside its icons.
pub fn system(charge: Option<u8>) -> SharedString {
    charge.map_or(SYSTEM.into(), |charge| format!("{SYSTEM}, battery {charge}%").into())
}

/// Who does not want the machine to sleep or to end now, and why, in that program's own words.
pub fn held_up(who: &str, why: &str) -> SharedString {
    if why.is_empty() { who.to_owned() } else { format!("{who}: {why}") }.into()
}

/// A name with what is under it, for a screen reader.
pub fn with(title: &str, line: &str) -> SharedString {
    format!("{title}, {line}").into()
}

/// What opens the menu of a tile or a slider.
pub fn menu_of(title: &str) -> SharedString {
    format!("{title} Menu").into()
}

pub fn mute(name: &str) -> SharedString {
    format!("Mute {name}").into()
}

pub fn source(player: &str) -> SharedString {
    format!("{SOURCE}, {player}").into()
}

/// A player in the list, and what it plays.
pub fn choice(player: &str, track: &str, is_playing: bool, is_selected: bool) -> SharedString {
    let states = [(is_playing, "playing"), (is_selected, "selected")];
    let states = states.into_iter().filter(|(is, _)| *is).map(|(_, state)| state);
    [player, track].into_iter().filter(|part| !part.is_empty()).chain(states).collect::<Vec<_>>().join(", ").into()
}

pub fn playing(title: &str, artist: &str) -> SharedString {
    if artist.is_empty() { title.to_owned() } else { format!("{title}, {artist}") }.into()
}

pub fn activities(workspace: usize, count: usize, name: Option<&str>) -> SharedString {
    let name = name.map(|name| format!(", {name}")).unwrap_or_default();
    format!("Activities, workspace {workspace} of {count}{name}").into()
}

pub fn keyboard(layout: &str) -> SharedString {
    format!("Keyboard, {layout}").into()
}

pub const DRIVES: &str = "Drives";
pub const DRIVE_IS_BUSY: &str = "An app still uses it";
pub const DRIVE_STAYS: &str = "It can't be ejected";

pub fn eject(drive: &str) -> SharedString {
    if drive.is_empty() { "Eject".into() } else { format!("Eject {drive}").into() }
}

pub fn ejecting(drive: &str) -> SharedString {
    if drive.is_empty() { "Ejecting…".into() } else { format!("Ejecting {drive}…").into() }
}

/// The button in the bar while the screen is shared.
pub const STOP_SHARING: &str = "Stop Sharing Your Screen";
pub const STOP_CONTROL: &str = "Stop Remote Control";
pub const STOP_CAPTURE: &str = "Stop Sharing Your Mouse and Keyboard";

/// What apps use of the camera, the microphone and the location.
pub fn in_use(camera: bool, microphone: bool, location: bool) -> SharedString {
    let names = [(camera, "Camera"), (microphone, "Microphone"), (location, "Location")];
    let names: Vec<_> = names.into_iter().filter(|(is_used, _)| *is_used).map(|(_, name)| name).collect();
    format!("In use: {}", names.join(", ")).into()
}

/// Which of Caps Lock and Num Lock are on.
pub fn lock_keys(caps: bool, num: bool) -> SharedString {
    match (caps, num) {
        (true, true) => "Caps Lock and Num Lock are on".into(),
        (true, false) => CAPS_LOCK.into(),
        _ => "Num Lock is on".into(),
    }
}

/// The button that closes a window.
pub fn close(title: &str) -> SharedString {
    format!("Close {title}").into()
}

pub fn app(name: &SharedString, windows: usize) -> SharedString {
    match windows {
        0 => name.clone(),
        1 => format!("{name}, 1 window").into(),
        more => format!("{name}, {more} windows").into(),
    }
}
