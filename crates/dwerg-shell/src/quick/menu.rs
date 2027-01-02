//! What each menu of the quick settings offers.

use std::{
    cmp::Reverse,
    hash::{DefaultHasher, Hash, Hasher},
    mem::{Discriminant, discriminant},
};

use dwerg_services::{
    audio::{Choice, Playing, Way},
    headphones::{Headset, Noise},
    machine::{
        Known,
        bluetooth::DeviceState,
        network::{ConnectionState, Failure, Security, Snapshot, Tunnel, WifiNetwork, outdated},
        power::{Keys, Profile},
        session::{Able, End},
    },
    nearby::Protocol,
};
use dwerg_ui::gpui::SharedString;
use nd_adwaita::Glyph;
use nd_icons::Icon;

use super::{
    facts::Away,
    layout::Level,
    tiles::{What, profile_icon, signal_icon, signal_step},
};
use crate::{
    nearby::{Sides, State},
    words,
};

/// How many networks there are before the user asks for all.
const NETWORKS: usize = 8;

/// The times that the machine can be kept awake for, in minutes.
const TIMERS: [u32; 4] = [30, 60, 120, 240];

/// A menu, by what it opens from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Menu {
    /// What ends the session or the machine's day.
    Power,
    /// The speakers and the volume of each app.
    Out,
    /// The microphones.
    In,
    /// Of a tile.
    Of(What),
    /// The apps without a window.
    Away,
}

/// What a row does.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Does {
    /// Joins a wireless network or leaves it, by its name and the security that it had when the user saw it.
    Network(String, Discriminant<Security>),
    /// Shows all networks.
    More,
    /// Begins to use a private network or ends that, by its path.
    Tunnel(String),
    /// Connects a Bluetooth device or ends that, by its path.
    Device(String),
    /// Open controls for this connected device.
    Headphones(String),
    /// Set a supported noise mode.
    Noise(String, Noise),
    /// Has the machine run by a profile, by its name.
    Profile(&'static str),
    /// Keeps the machine awake for so many minutes, or for good.
    Awake(Option<u32>),
    /// Makes the keys this bright.
    Keys(u32),
    /// Has the sound go to a device or come from it.
    Use(bool, u32),
    /// Has the machine sleep.
    Suspend,
    /// Locks this session before bringing up the login screen.
    SwitchUser,
    /// Asks about the end of the session.
    End(End),
    /// Opens an app, by the id of its desktop file.
    Open(SharedString),
    /// Has an app without a window end, by the id of its sandbox.
    Quit { id: String, instances: Vec<String>, force: bool },
    /// Shows the computer to the devices of one kind or hides it, and where neither can be opens the settings.
    Nearby(Protocol),
    /// Opens the settings for that.
    Sharing,
}

impl Does {
    /// A number of its own, which it keeps wherever its row is.
    pub fn number(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        self.hash(&mut hasher);
        hasher.finish()
    }
}

/// What a row says after its name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    None,
    /// It is the one in use.
    Chosen,
    /// It is on its way.
    Busy,
}

/// A row that can be pressed.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub does: Does,
    pub icon: Option<Glyph>,
    /// Whether a small lock is beside its icon.
    pub is_locked: bool,
    pub label: SharedString,
    /// At its other end.
    pub detail: Option<SharedString>,
    pub mark: Mark,
}

impl Row {
    pub(super) fn new(does: Does, icon: Option<Glyph>, label: impl Into<SharedString>) -> Self {
        Self { does, icon, is_locked: false, label: label.into(), detail: None, mark: Mark::None }
    }

    fn mark(self, mark: Mark) -> Self {
        Self { mark, ..self }
    }

    fn chosen(self, is: bool) -> Self {
        self.mark(if is { Mark::Chosen } else { Mark::None })
    }
}

/// What a menu has under its title, one after the other.
#[derive(Clone, Debug, PartialEq)]
pub enum Line {
    Headphones(Row, Box<Headset>),
    Noise(Box<Headset>),
    Row(Row),
    Rule,
    /// Something to read.
    Words(SharedString),
    /// The volume of an app, with its name and the name of its icon.
    App(Playing),
    /// A slider of the menu itself.
    Level(Level),
    /// Where the password of a network is written.
    Password,
    /// An app without a window, with what opens it and the button that ends it.
    Away {
        icon: SharedString,
        opens: Row,
        quits: Row,
    },
}

impl Line {
    /// How high it is, at a font of 11 pt.
    pub fn high(&self) -> f32 {
        match self {
            Self::Row(_) | Self::Words(_) | Self::Level(_) => 37.,
            Self::Rule => 19.,
            Self::Headphones(..) => 52.,
            Self::Noise(_) => 58.,
            Self::App(_) | Self::Away { .. } => 48.,
            Self::Password => 45.,
        }
    }

    /// What can be pressed in it.
    pub fn rows(self) -> Vec<Row> {
        match self {
            Self::Row(row) | Self::Headphones(row, _) => vec![row],
            Self::Noise(headset) => super::headphones::modes(&headset),
            Self::Away { opens, quits, .. } => vec![opens, quits],
            _ => Vec::new(),
        }
    }

    /// The slider in it.
    pub fn level(&self) -> Option<Level> {
        match self {
            Self::App(app) => Some(Level::App(app.id)),
            Self::Level(level) => Some(*level),
            _ => None,
        }
    }
}

/// What a menu is made from.
pub struct From<'a> {
    pub known: &'a Known,
    pub can_switch: bool,
    /// The network that the user wants to join, whether its password is asked for, and why it was not joined before.
    pub joins: Option<(&'a str, bool, Option<Failure>)>,
    /// Whether all networks are shown.
    pub all: bool,
    /// Whether the machine is kept awake without an end.
    pub is_awake: bool,
    pub outputs: &'a [Choice],
    pub inputs: &'a [Choice],
    pub apps: &'a [Playing],
    pub away: &'a [Away],
    pub nearby: Option<&'a Sides>,
}

impl Menu {
    /// What stands over it.
    pub fn title(self) -> &'static str {
        match self {
            Self::Power => words::POWER_OFF,
            Self::Out => words::SOUND_OUTPUT,
            Self::In => words::SOUND_INPUT,
            Self::Of(What::Wifi) => words::WIFI,
            Self::Of(What::Tunnel) => words::VPN,
            Self::Of(What::Bluetooth) => words::BLUETOOTH,
            Self::Of(What::Profile) => words::POWER_MODE,
            Self::Of(What::Awake) => words::KEEP_AWAKE,
            Self::Of(What::Keys) => words::KEYBOARD_LIGHT,
            Self::Of(What::Nearby) => words::NEARBY_SHARING,
            Self::Of(_) => "",
            Self::Away => words::BACKGROUND_APPS,
        }
    }

    /// All that is in it.
    pub fn lines(self, from: &From) -> Vec<Line> {
        match self {
            Self::Power => power(&from.known.able, from.can_switch),
            Self::Out => {
                let mut lines = devices(from.outputs, Way::Out);
                if !lines.is_empty() && !from.apps.is_empty() {
                    lines.push(Line::Rule);
                }
                lines.extend(from.apps.iter().cloned().map(Line::App));
                lines
            }
            Self::In => devices(from.inputs, Way::In),
            Self::Of(What::Wifi) => networks(from),
            Self::Of(What::Tunnel) => from.known.tunnels.iter().map(tunnel).collect(),
            Self::Of(What::Bluetooth) => bluetooth(from.known),
            Self::Of(What::Profile) => profiles(from.known),
            Self::Of(What::Awake) => awake(from.is_awake),
            Self::Of(What::Keys) => from.known.keys.map(keys).unwrap_or_default(),
            Self::Of(What::Nearby) => from.nearby.map(nearby).unwrap_or_default(),
            Self::Of(_) => Vec::new(),
            Self::Away => away(from.away),
        }
    }
}

fn of_connection(state: ConnectionState) -> Mark {
    match state {
        ConnectionState::Connected => Mark::Chosen,
        ConnectionState::Connecting | ConnectionState::Disconnecting => Mark::Busy,
        _ => Mark::None,
    }
}

/// The wireless networks in reach: the one in use, those that are known, and the strongest first. How strong only counts
/// in the steps of the icon: every scan moves the rest a little, and a row has to stay under the pointer.
pub fn reachable(network: &Snapshot) -> Vec<&WifiNetwork> {
    let mut all: Vec<_> = network.networks.iter().filter(|one| one.visible && !one.ssid.is_empty()).collect();
    let strength = |one: &WifiNetwork| Reverse(signal_step(one.signal.to_percent().as_percent()));
    all.sort_by_key(|one| (of_connection(one.state) == Mark::None, !one.known, strength(one), one.ssid.clone()));
    all
}

/// The network of a row, unless another one has its name by now: anybody can give that to one with less security.
pub(super) fn network_of<'a>(
    known: &'a Known,
    name: &str,
    security: Discriminant<Security>,
) -> Option<&'a WifiNetwork> {
    let one = known.network.as_ref()?.networks.iter().find(|one| one.ssid == name)?;
    (discriminant(&one.security) == security).then_some(one)
}

fn networks(from: &From) -> Vec<Line> {
    let Some(network) = &from.known.network else { return Vec::new() };
    if !network.wifi_enabled {
        return vec![Line::Words(words::WIFI_OFF.into())];
    }
    let all = reachable(network);
    if all.is_empty() {
        return vec![Line::Words(words::NO_NETWORKS.into())];
    }
    let mut lines = Vec::new();
    let shown = if from.all { all.len() } else { NETWORKS };
    for one in all.iter().take(shown) {
        let icon = signal_icon(one.signal.to_percent().as_percent());
        let is_locked = one.security.is_secured();
        let does = Does::Network(one.ssid.clone(), discriminant(&one.security));
        let row = Row::new(does, Some(icon), one.ssid.clone());
        let detail = outdated(one.security).map(SharedString::from);
        lines.push(Line::Row(Row { is_locked, detail, ..row.mark(of_connection(one.state)) }));
        if let Some((_, asks, refused)) = from.joins.filter(|(name, ..)| *name == one.ssid) {
            let why = match refused {
                Some(Failure::WrongPassword) => Some(words::WRONG_PASSWORD),
                Some(Failure::Enterprise) => Some(words::ENTERPRISE),
                Some(Failure::Other | Failure::WrongCode) => Some(words::NOT_JOINED),
                Some(Failure::Password | Failure::Ended) | None => None,
            };
            lines.extend(asks.then_some(Line::Password));
            lines.extend(why.map(|why| Line::Words(why.into())));
        }
    }
    if all.len() > shown {
        lines.extend([Line::Rule, Line::Row(Row::new(Does::More, None, words::ALL_NETWORKS))]);
    }
    lines
}

fn tunnel(one: &Tunnel) -> Line {
    let icon = Glyph::symbolic(Icon::Lock, "network-vpn-symbolic");
    let row = Row::new(Does::Tunnel(one.path.to_string()), Some(icon), one.name.clone());
    Line::Row(row.mark(of_connection(one.state)))
}

fn bluetooth(known: &Known) -> Vec<Line> {
    let bluetooth = &known.bluetooth;
    if !bluetooth.is_on {
        return vec![Line::Words(words::BLUETOOTH_OFF.into())];
    }
    if bluetooth.devices.is_empty() {
        return vec![Line::Words(words::NO_DEVICES.into())];
    }
    let row = |device: &dwerg_services::machine::bluetooth::Device| {
        let row =
            Row::new(Does::Device(device.path.clone()), Some(device_icon(&device.icon)), device.label().to_owned());
        let battery = device.battery.filter(|_| device.connected);
        let detail = battery.map(|battery| words::percent(battery.as_percent().round() as u8));
        let mark = match device.state {
            DeviceState::Connected => Mark::Chosen,
            DeviceState::Connecting | DeviceState::Disconnecting => Mark::Busy,
            DeviceState::Disconnected => Mark::None,
        };
        Line::Row(Row { detail, ..row.mark(mark) })
    };
    let mut lines = Vec::new();
    for device in &bluetooth.devices {
        if device.state == DeviceState::Connected
            && let Some(set) = known.headphones.iter().find(|set| set.path == device.path)
        {
            let mut open = Row::new(Does::Headphones(device.path.clone()), None, device.label().to_owned());
            open.detail = device.battery.map(|battery| words::percent(battery.as_percent().round() as u8));
            lines.push(Line::Headphones(open, Box::new(set.clone())));
            if !set.modes.is_empty() {
                lines.push(Line::Noise(Box::new(set.clone())));
            }
        } else {
            lines.push(row(device));
        }
    }
    lines
}

/// BlueZ has names of the icon theme for what it knows, which are the only ones that anything is drawn from.
pub(crate) fn device_icon(name: &str) -> Glyph {
    let name = match name {
        "audio-headphones" => "audio-headphones-symbolic",
        "audio-headset" => "audio-headset-symbolic",
        "audio-card" => "audio-speakers-symbolic",
        "camera-photo" => "camera-photo-symbolic",
        "camera-video" => "camera-video-symbolic",
        "computer" => "computer-symbolic",
        "input-gaming" => "input-gaming-symbolic",
        "input-keyboard" => "input-keyboard-symbolic",
        "input-mouse" => "input-mouse-symbolic",
        "input-tablet" => "input-tablet-symbolic",
        "phone" => "phone-symbolic",
        "printer" => "printer-symbolic",
        _ => "bluetooth-active-symbolic",
    };
    Glyph::symbolic(Icon::Circle, name)
}

fn profiles(known: &Known) -> Vec<Line> {
    let Some(profiles) = &known.profiles else { return Vec::new() };
    let all = [Profile::Performance, Profile::Balanced, Profile::PowerSaver];
    let there = all.into_iter().filter(|profile| profiles.available.contains(profile));
    let row = |profile: Profile| {
        let row = Row::new(Does::Profile(profile.to_wire()), Some(profile_icon(profile)), words::profile(profile));
        Line::Row(row.chosen(profile == profiles.active))
    };
    there.map(row).collect()
}

fn awake(for_good: bool) -> Vec<Line> {
    let good = Row::new(Does::Awake(None), None, words::UNTIL_TURNED_OFF).chosen(for_good);
    let timers = TIMERS.map(|minutes| Line::Row(Row::new(Does::Awake(Some(minutes)), None, words::minutes(minutes))));
    [Line::Row(good), Line::Rule].into_iter().chain(timers).collect()
}

/// A row for each step where there are three, as GNOME has it, and a slider for more.
fn keys(keys: Keys) -> Vec<Line> {
    if keys.most != 2 {
        return vec![Line::Level(Level::Keys)];
    }
    let row = |(to, label)| Line::Row(Row::new(Does::Keys(to), None, label).chosen(to == keys.now));
    (0..).zip(words::LIGHTS).map(row).collect()
}

fn devices(all: &[Choice], way: Way) -> Vec<Line> {
    let row = |device: &Choice| {
        let icon = match (way, device.icon.as_str()) {
            (_, icon) if icon.starts_with("audio-headphones") => "audio-headphones-symbolic",
            (_, icon) if icon.starts_with("audio-headset") => "audio-headset-symbolic",
            (_, icon) if icon.starts_with("video-display") => "video-display-symbolic",
            (Way::Out, _) => "audio-speakers-symbolic",
            (Way::In, _) => "audio-input-microphone-symbolic",
        };
        let icon = Glyph::symbolic(if way == Way::Out { Icon::Volume2 } else { Icon::MicVocal }, icon);
        let row = Row::new(Does::Use(way == Way::Out, device.id), Some(icon), device.name.clone());
        Line::Row(row.chosen(device.is_used))
    };
    all.iter().map(row).collect()
}

/// A row for AirDrop and one for Quick Share, and what went wrong under it.
fn nearby(all: &Sides) -> Vec<Line> {
    let side = |side: &crate::nearby::Side| {
        let mark = match side.state {
            State::Visible(_) => Mark::Chosen,
            State::Starting => Mark::Busy,
            State::Off | State::Missing | State::Hidden => Mark::None,
        };
        let row = Row::new(Does::Nearby(side.protocol), None, side.protocol.name()).mark(mark);
        let row = Row { detail: Some(side.state.says()), ..row };
        let trouble = side.trouble.clone().map(|trouble| Line::Words(trouble.into()));
        std::iter::once(Line::Row(row)).chain(trouble)
    };
    let mut lines: Vec<_> = all.0.iter().flat_map(side).collect();
    if !lines.is_empty() {
        lines.push(Line::Rule);
    }
    lines.push(Line::Row(Row::new(Does::Sharing, None, words::SHARING_SETTINGS)));
    lines
}

fn away(all: &[Away]) -> Vec<Line> {
    let line = |away: &Away| {
        let opens = Row::new(Does::Open(away.app.id.clone()), None, away.app.name.clone());
        let opens = Row { detail: away.says.clone(), ..opens };
        let quit = |force| Does::Quit { id: away.id.clone(), instances: away.instances.clone(), force };
        let quits = Row::new(quit(false), None, words::quit(&away.app.name));
        let quits = quits.mark(if away.leaves { Mark::Busy } else { Mark::None });
        let normal = Line::Away { icon: away.app.icon.clone(), opens, quits };
        let force = away.offer.then(|| {
            let label = format!("{} {}", words::FORCE_QUIT, away.app.name);
            Line::Row(Row::new(quit(true), None, label))
        });
        std::iter::once(normal).chain(force)
    };
    let above = (!all.is_empty()).then(|| Line::Words(words::WITHOUT_WINDOW.into()));
    above.into_iter().chain(all.iter().flat_map(line)).collect()
}

fn power(able: &Able, can_switch: bool) -> Vec<Line> {
    let row = |does, label| Line::Row(Row::new(does, None, label));
    let mut lines = Vec::new();
    if let Some(blockers) = &able.suspend {
        lines.push(row(Does::Suspend, words::SUSPEND));
        lines.extend(blockers.iter().map(|blocker| Line::Words(words::held_up(&blocker.who, &blocker.why))));
    }
    let ends =
        [(able.restart, End::Restart, words::RESTART_ASKS), (able.power_off, End::PowerOff, words::POWER_OFF_ASKS)];
    lines.extend(ends.into_iter().filter(|(can, ..)| *can).map(|(_, end, label)| row(Does::End(end), label)));
    if !lines.is_empty() {
        lines.push(Line::Rule);
    }
    if can_switch {
        lines.push(row(Does::SwitchUser, words::SWITCH_USER_ASKS));
    }
    lines.push(row(Does::End(End::LogOut), words::LOG_OUT_ASKS));
    lines
}

#[cfg(test)]
mod tests {
    use dwerg_services::machine::{
        Told,
        network::{Link, SignalStrength},
        power::ProfilesState,
        session::Blocker,
    };

    use super::*;

    fn labels(lines: &[Line]) -> Vec<String> {
        let label = |line: &Line| match line {
            Line::Row(row) => match row.mark {
                Mark::None => row.label.to_string(),
                Mark::Chosen => format!("[{}]", row.label),
                Mark::Busy => format!("{}...", row.label),
            },
            Line::Rule => "-".into(),
            Line::Words(words) => format!("\"{words}\""),
            Line::App(app) => format!("{} {}", app.name, app.level.volume),
            Line::Password => "?".into(),
            Line::Level(level) => format!("{level:?}"),
            Line::Away { opens, .. } | Line::Headphones(opens, _) => opens.label.to_string(),
            Line::Noise(set) => format!("{:?}", set.modes),
        };
        lines.iter().map(label).collect()
    }

    fn from(known: &Known) -> From<'_> {
        From {
            known,
            can_switch: false,
            joins: None,
            all: false,
            is_awake: false,
            outputs: &[],
            inputs: &[],
            apps: &[],
            away: &[],
            nearby: None,
        }
    }

    #[test]
    fn nearby_sharing_has_a_row_for_each_kind_of_device_and_what_went_wrong_under_it() {
        let of = |all: &[(Protocol, State, Option<&str>)]| {
            let side = |(protocol, state, trouble): &(_, _, Option<&str>)| crate::nearby::Side {
                protocol: *protocol,
                state: *state,
                trouble: trouble.map(Into::into),
            };
            nearby(&Sides(all.iter().map(side).collect()))
        };
        let (apple, other) = (Protocol::AirDrop, Protocol::QuickShare);
        let lines = of(&[(apple, State::Hidden, Some("The radio is in use.")), (other, State::Visible(8), None)]);
        assert_eq!(labels(&lines), ["AirDrop", "\"The radio is in use.\"", "[Quick Share]", "-", "Sharing Settings"]);
        let details = |lines: Vec<Line>| {
            let rows = lines.into_iter().flat_map(Line::rows);
            rows.filter_map(|row| row.detail).map(|detail| detail.to_string()).collect::<Vec<_>>()
        };
        assert_eq!(details(lines), ["Hidden", "Visible, 8 min"]);
        assert_eq!(details(of(&[(apple, State::Starting, None), (other, State::Off, None)])), ["Starting", "Off"]);
        assert_eq!(labels(&of(&[])), ["Sharing Settings"]);
    }

    #[test]
    fn the_power_menu_has_what_the_machine_can_do_and_always_the_way_out() {
        let of = |able| labels(&Menu::Power.lines(&from(&Known { able, ..Known::default() })));
        assert_eq!(of(Able::default()), ["Log Out\u{2026}"]);
        assert_eq!(labels(&power(&Able::default(), true)), ["Switch User…", "Log Out…"]);
        let files = Blocker { who: "Files".into(), why: "copies a folder".into() };
        let all = Able { suspend: Some(vec![files]), restart: true, power_off: true };
        let held = "\"Files: copies a folder\"";
        let ends = ["Restart\u{2026}", "Power Off\u{2026}", "-", "Log Out\u{2026}"];
        assert_eq!(of(all), [&["Suspend", held], &ends[..]].concat());
    }

    fn one(name: &str, percent: u8, known: bool, state: ConnectionState) -> WifiNetwork {
        WifiNetwork {
            device: Default::default(),
            ssid: name.into(),
            signal: SignalStrength::from_percent(percent),
            security: Security::Wpa2Psk,
            known,
            hidden: false,
            visible: true,
            state,
            bssid: String::new(),
            frequency: None,
            max_bitrate: None,
            link: Link::default(),
        }
    }

    #[test]
    fn a_row_does_not_join_a_network_of_its_name_with_other_security() {
        let with = |security| {
            let home = WifiNetwork { security, ..one("Home", 90, false, ConnectionState::Disconnected) };
            let network = Snapshot { wifi_enabled: true, devices: Vec::new(), networks: vec![home] };
            Known { network: Some(network), ..Known::default() }
        };
        let does = |known: &Known| match networks(&from(known)).remove(0) {
            Line::Row(row) => row.does,
            line => panic!("{line:?}"),
        };
        let (secured, open, wep) = (with(Security::Wpa2Psk), with(Security::Open), with(Security::Wep));
        let joins = |does: &Does, known| {
            let Does::Network(name, security) = does else { panic!("{does:?}") };
            network_of(known, name, *security).map(|one| one.security)
        };
        assert_eq!(joins(&does(&secured), &secured), Some(Security::Wpa2Psk));
        assert_eq!(joins(&does(&secured), &open), None);
        assert_eq!(joins(&does(&secured), &wep), None);
        assert_eq!(joins(&does(&open), &open), Some(Security::Open));
        // A press finds its row by the number.
        assert_ne!(does(&secured).number(), does(&open).number());
        assert_ne!(does(&secured).number(), does(&wep).number());
    }

    #[test]
    fn a_network_with_security_of_before_wpa2_says_so() {
        let detail = |security| {
            let home = WifiNetwork { security, ..one("Home", 90, false, ConnectionState::Disconnected) };
            let network = Snapshot { wifi_enabled: true, devices: Vec::new(), networks: vec![home] };
            match networks(&from(&Known { network: Some(network), ..Known::default() })).remove(0) {
                Line::Row(row) => row.detail,
                line => panic!("{line:?}"),
            }
        };
        assert_eq!(detail(Security::WpaPsk).as_deref(), Some("WPA"));
        assert_eq!(detail(Security::Wep).as_deref(), Some("WEP"));
        assert_eq!([Security::Wpa2Psk, Security::Sae, Security::Open].map(detail), [None, None, None]);
    }

    /// A scan every few seconds measures a little more or less, and nobody may join another network for that.
    #[test]
    fn networks_only_change_places_with_their_icon() {
        let names = |ferry, harbour| {
            let networks = vec![
                one("Pier", 90, false, ConnectionState::Disconnected),
                one("Harbour", harbour, false, ConnectionState::Disconnected),
                one("Ferry", ferry, false, ConnectionState::Disconnected),
                one("Home", 10, true, ConnectionState::Disconnected),
                one("Boat", 30, true, ConnectionState::Connected),
            ];
            let all = Snapshot { wifi_enabled: true, devices: Vec::new(), networks };
            reachable(&all).into_iter().map(|one| one.ssid.clone()).collect::<Vec<_>>()
        };
        let by_name = ["Boat", "Home", "Pier", "Ferry", "Harbour"];
        assert_eq!(names(61, 64), by_name);
        assert_eq!(names(64, 61), by_name);
        assert_eq!(names(49, 50), ["Boat", "Home", "Pier", "Harbour", "Ferry"]);
    }

    #[test]
    fn profiles_are_in_gnomes_order_and_only_those_there_are() {
        let mut known = Known::default();
        let available = vec![Profile::PowerSaver, Profile::Balanced, Profile::Performance];
        known.hear(Told::Profiles(Some(ProfilesState { active: Profile::Balanced, available })));
        let lines = Menu::Of(What::Profile).lines(&from(&known));
        assert_eq!(labels(&lines), ["Performance", "[Balanced]", "Power Saver"]);
    }

    #[test]
    fn keys_with_three_steps_have_a_row_for_each() {
        let of = |now, most| {
            let known = Known { keys: Some(Keys { now, most }), ..Known::default() };
            labels(&Menu::Of(What::Keys).lines(&from(&known)))
        };
        assert_eq!(of(1, 2), ["Off", "[Low]", "High"]);
        assert_eq!(of(1, 22), ["Keys"]);
    }

    #[test]
    fn a_row_keeps_its_number_wherever_it_is() {
        let numbers = [Does::More, Does::Awake(None), Does::Awake(Some(30)), Does::Use(true, 4), Does::Use(false, 4)];
        let numbers = numbers.map(|does| does.number());
        assert!(numbers.iter().enumerate().all(|(at, one)| !numbers[..at].contains(one)));
        let harbour = || Does::Network("Harbour".into(), discriminant(&Security::Sae)).number();
        assert_eq!(harbour(), harbour());
    }
}
