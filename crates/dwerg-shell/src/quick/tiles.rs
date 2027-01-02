//! What each tile of the quick settings is of, and what it says.

use dwerg_protocol::client::dwerg_desktop_v1::NightLight;
use dwerg_services::machine::{
    Known,
    network::{ConnectionState, DeviceKind, Snapshot, WifiNetwork},
    power::{Battery, Flow, Profile},
};
use dwerg_ui::gpui::SharedString;
use nd_adwaita::Glyph;
use nd_icons::Icon;

use crate::{
    nearby::{Sides, State},
    words,
};

/// Something that a tile turns on and off.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum What {
    Wired,
    Wifi,
    Tunnel,
    Bluetooth,
    Profile,
    Dark,
    Night,
    Extra,
    Quiet,
    Awake,
    Keys,
    Airplane,
    Nearby,
}

impl What {
    /// Those of these names in the settings, once each.
    pub fn of(names: &[String]) -> Vec<Self> {
        let mut all = Vec::new();
        for name in names {
            let what = match name.as_str() {
                "wired" => Self::Wired,
                "wi-fi" => Self::Wifi,
                "vpn" => Self::Tunnel,
                "bluetooth" => Self::Bluetooth,
                "power-mode" => Self::Profile,
                "dark-style" => Self::Dark,
                "night-light" => Self::Night,
                "do-not-disturb" => Self::Quiet,
                "keep-awake" => Self::Awake,
                "keyboard-light" => Self::Keys,
                "airplane-mode" => Self::Airplane,
                "nearby" => Self::Nearby,
                // Parts of the shell that bring their own.
                "window-layout" => continue,
                other => {
                    tracing::warn!("the quick settings have no tile {other:?}");
                    continue;
                }
            };
            if !all.contains(&what) {
                all.push(what);
            }
        }
        // The panel brings this tile with it, even with a tile order from before it existed.
        let at = all.iter().position(|what| *what == Self::Dark).map_or(all.len(), |at| at + 1);
        all.insert(at, Self::Extra);
        all
    }
}

/// What the tiles are drawn from.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Around<'a> {
    pub known: &'a Known,
    pub is_dark: bool,
    pub night: Option<NightLight>,
    pub extra: Option<bool>,
    pub is_quiet: bool,
    /// Until when the machine stays awake, as it is written, while the user wants that.
    pub awake: Option<&'a SharedString>,
    pub nearby: Option<&'a Sides>,
}

/// A tile as it is now.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Tile {
    pub what: What,
    pub icon: Glyph,
    pub title: SharedString,
    /// The line under that.
    pub line: Option<SharedString>,
    pub is_on: bool,
    pub has_menu: bool,
}

impl Tile {
    /// The tiles that this machine has something for, in this order.
    pub fn all(order: &[What], around: Around) -> Vec<Self> {
        order.iter().filter_map(|what| Self::new(*what, around)).collect()
    }

    fn new(what: What, around: Around) -> Option<Self> {
        let Around { known, is_dark, night, extra, is_quiet, awake, nearby } = around;
        let tile = |icon, title: &'static str, line: Option<SharedString>, is_on, has_menu| {
            Some(Self { what, icon, title: title.into(), line, is_on, has_menu })
        };
        match what {
            What::Wired => {
                let network = known.network.as_ref()?;
                let device = wired(network)?;
                tile(wired_icon(device.state), words::WIRED, None, device.state != ConnectionState::Disconnected, false)
            }
            What::Wifi => {
                let network = known.network.as_ref().filter(|network| has_wifi(network))?;
                let line = joined(network).map(|joined| joined.ssid.clone().into());
                tile(wifi_icon(network), words::WIFI, line, network.wifi_enabled, true)
            }
            What::Tunnel => {
                let first = known.tunnels.first()?;
                let active = known.tunnels.iter().find(|tunnel| tunnel.state != ConnectionState::Disconnected);
                let icon = tunnel_icon(active.map_or(first.state, |tunnel| tunnel.state));
                tile(icon, words::VPN, active.map(|tunnel| tunnel.name.clone().into()), active.is_some(), true)
            }
            What::Bluetooth => {
                let bluetooth = Some(&known.bluetooth).filter(|bluetooth| bluetooth.exists)?;
                let mut connected = bluetooth.devices.iter().filter(|device| device.connected);
                let headset =
                    connected.clone().find(|device| known.headphones.iter().any(|set| set.path == device.path));
                let line = match (connected.next(), connected.count()) {
                    _ if !bluetooth.is_on => None,
                    (None, _) => None,
                    (Some(_), _) if let Some(set) = headset => Some(set.label().to_owned().into()),
                    (Some(one), 0) => Some(one.label().to_owned().into()),
                    (Some(_), others) => Some(words::connected(others + 1)),
                };
                let icon = match (bluetooth.turns, bluetooth.is_on) {
                    (true, _) => "bluetooth-acquiring-symbolic",
                    (false, true) => "bluetooth-active-symbolic",
                    (false, false) => "bluetooth-disabled-symbolic",
                };
                tile(Glyph::symbolic(Icon::Settings, icon), words::BLUETOOTH, line, bluetooth.is_on, true)
            }
            What::Profile => {
                let profiles = known.profiles.as_ref().filter(|profiles| profiles.available.len() > 1)?;
                let (icon, has_menu) = (profile_icon(profiles.active), profiles.available.len() > 2);
                let line = words::profile(profiles.active).into();
                tile(icon, words::POWER_MODE, Some(line), profiles.active != Profile::Balanced, has_menu)
            }
            What::Extra => tile(crate::osd::BRIGHTNESS, words::EXTRA_BRIGHTNESS, None, extra?, false),
            What::Dark => {
                let icon = Glyph::symbolic(Icon::Moon, "weather-clear-night-symbolic");
                tile(icon, words::DARK_STYLE, None, is_dark, false)
            }
            What::Night => {
                let (icon, line, is_on) = match night? {
                    NightLight::Off => ("night-light-disabled-symbolic", None, false),
                    NightLight::Skipped => ("night-light-disabled-symbolic", Some(words::UNTIL_TOMORROW), false),
                    NightLight::Nowhere => ("night-light-symbolic", Some(words::NOWHERE), true),
                    _ => ("night-light-symbolic", None, true),
                };
                tile(Glyph::symbolic(Icon::Moon, icon), words::NIGHT_LIGHT, line.map(Into::into), is_on, false)
            }
            What::Quiet => {
                let icon = Glyph::symbolic(Icon::BellOff, "notifications-disabled-symbolic");
                tile(icon, words::DO_NOT_DISTURB, None, is_quiet, false)
            }
            What::Awake => tile(AWAKE, words::KEEP_AWAKE, awake.cloned(), awake.is_some(), true),
            What::Keys => {
                let keys = known.keys?;
                tile(crate::osd::KEYS, words::KEYBOARD, None, keys.now > 0, keys.most > 1)
            }
            What::Airplane => {
                let radios = Some(&known.radios).filter(|radios| radios.any())?;
                let icon = Glyph::symbolic(Icon::Send, "airplane-mode-symbolic");
                tile(icon, words::AIRPLANE_MODE, None, radios.are_off(), false)
            }
            What::Nearby => {
                let sum = nearby?.sum();
                let line = (sum != State::Hidden).then(|| sum.says());
                tile(NEARBY, words::NEARBY, line.clone(), line.is_some(), true)
            }
        }
    }
}

/// The user keeps the machine awake.
const AWAKE: Glyph = Glyph::symbolic(Icon::Eye, "view-reveal-symbolic");

/// Files of devices in the same room.
const NEARBY: Glyph = Glyph::symbolic(Icon::Share, "folder-publicshare-symbolic");

/// The first wired device with something plugged into it.
pub(crate) fn wired(network: &Snapshot) -> Option<&dwerg_services::machine::network::Device> {
    network
        .devices
        .iter()
        .find(|device| device.kind == DeviceKind::Wired && device.managed() && device.state != ConnectionState::Unknown)
}

fn has_wifi(network: &Snapshot) -> bool {
    network.devices.iter().any(|device| device.kind == DeviceKind::Wifi && device.managed())
}

/// The wireless network that is in use, or about to be.
pub(crate) fn joined(network: &Snapshot) -> Option<&WifiNetwork> {
    let is_joined =
        |joined: &&WifiNetwork| matches!(joined.state, ConnectionState::Connected | ConnectionState::Connecting);
    network.networks.iter().find(is_joined).filter(|_| network.wifi_enabled)
}

fn wired_icon(state: ConnectionState) -> Glyph {
    let name = match state {
        ConnectionState::Connected => "network-wired-symbolic",
        ConnectionState::Connecting => "network-wired-acquiring-symbolic",
        _ => "network-wired-disconnected-symbolic",
    };
    Glyph::symbolic(Icon::Globe, name)
}

fn tunnel_icon(state: ConnectionState) -> Glyph {
    let name = match state {
        ConnectionState::Connected => "network-vpn-symbolic",
        ConnectionState::Connecting => "network-vpn-acquiring-symbolic",
        _ => "network-vpn-disconnected-symbolic",
    };
    Glyph::symbolic(Icon::Lock, name)
}

/// How well a wireless network is received, in GNOME's steps from 0 to 4.
pub(super) fn signal_step(percent: f64) -> usize {
    [20., 40., 50., 80.].into_iter().filter(|from| percent >= *from).count()
}

/// The icon of that.
pub(crate) fn signal_icon(percent: f64) -> Glyph {
    let names = [
        "network-wireless-signal-none-symbolic",
        "network-wireless-signal-weak-symbolic",
        "network-wireless-signal-ok-symbolic",
        "network-wireless-signal-good-symbolic",
        "network-wireless-signal-excellent-symbolic",
    ];
    Glyph::symbolic(Icon::Globe, names[signal_step(percent)])
}

fn wifi_icon(network: &Snapshot) -> Glyph {
    match joined(network) {
        _ if !network.wifi_enabled => Glyph::symbolic(Icon::Globe, "network-wireless-disabled-symbolic"),
        None => Glyph::symbolic(Icon::Globe, "network-wireless-offline-symbolic"),
        Some(joined) if joined.state == ConnectionState::Connecting => {
            Glyph::symbolic(Icon::Globe, "network-wireless-acquiring-symbolic")
        }
        Some(joined) => signal_icon(joined.signal.to_percent().as_percent()),
    }
}

pub(crate) fn profile_icon(profile: Profile) -> Glyph {
    let name = match profile {
        Profile::PowerSaver => "power-profile-power-saver-symbolic",
        Profile::Balanced => "power-profile-balanced-symbolic",
        Profile::Performance => "power-profile-performance-symbolic",
    };
    Glyph::symbolic(Icon::Settings, name)
}

/// The icon of a battery, which has a step for every tenth.
pub(crate) fn battery_icon(battery: Battery) -> Glyph {
    macro_rules! steps {
        ($($tenth:literal)*) => {
            match (battery.charge / 10, battery.flow) {
                (_, Flow::Full) | (10.., Flow::In(_)) => "battery-level-100-charged-symbolic",
                (10.., Flow::Out(_)) => "battery-level-100-symbolic",
                (10.., Flow::Rests) => "battery-level-100-plugged-in-symbolic",
                $(
                    ($tenth, Flow::Out(_)) => concat!("battery-level-", $tenth, "0-symbolic"),
                    ($tenth, Flow::In(_)) => concat!("battery-level-", $tenth, "0-charging-symbolic"),
                    ($tenth, Flow::Rests) => concat!("battery-level-", $tenth, "0-plugged-in-symbolic"),
                )*
                (0, Flow::Out(_)) => "battery-level-0-symbolic",
                (0, Flow::In(_)) => "battery-level-0-charging-symbolic",
                (0, Flow::Rests) => "battery-level-0-plugged-in-symbolic",
            }
        };
    }
    Glyph::symbolic(Icon::Circle, steps!(1 2 3 4 5 6 7 8 9))
}

/// The icons for the bar, in GNOME's order: the sound's is given by who knows of it.
pub(crate) fn status(known: &Known, is_awake: bool, sound: Option<Glyph>) -> Vec<Glyph> {
    let mut all = Vec::new();
    all.extend(is_awake.then_some(AWAKE));
    let profile = known.profiles.as_ref().map(|profiles| profiles.active);
    all.extend(profile.filter(|active| *active != Profile::Balanced).map(profile_icon));
    if let Some(network) = &known.network {
        let wired = wired(network).filter(|device| device.state != ConnectionState::Disconnected);
        match wired {
            Some(device) => all.push(wired_icon(device.state)),
            None if has_wifi(network) && network.wifi_enabled => all.push(wifi_icon(network)),
            None => {}
        }
    }
    let tunnel = known.tunnels.iter().find(|tunnel| tunnel.state != ConnectionState::Disconnected);
    all.extend(tunnel.map(|tunnel| tunnel_icon(tunnel.state)));
    if known.bluetooth.is_on && known.bluetooth.devices.iter().any(|device| device.connected) {
        all.push(Glyph::symbolic(Icon::Settings, "bluetooth-active-symbolic"));
    }
    if known.radios.are_off() {
        all.push(Glyph::symbolic(Icon::Send, "airplane-mode-symbolic"));
    }
    all.extend(sound);
    all.push(match known.battery {
        Some(battery) => battery_icon(battery),
        None => Glyph::symbolic(Icon::Settings, "system-shutdown-symbolic"),
    });
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extra_brightness_only_appears_for_a_supported_panel() {
        let order = What::of(&["dark-style".into(), "do-not-disturb".into()]);
        let known = Known::default();
        let tiles = |extra| {
            Tile::all(
                &order,
                Around {
                    known: &known,
                    is_dark: false,
                    night: None,
                    extra,
                    is_quiet: false,
                    awake: None,
                    nearby: None,
                },
            )
        };
        assert_eq!(tiles(None).len(), 2);
        for on in [true, false] {
            let tiles = tiles(Some(on));
            assert_eq!(tiles.len(), 3);
            assert_eq!(tiles[1].what, What::Extra);
            assert_eq!(tiles[1].is_on, on);
            assert!(!tiles[1].has_menu);
        }
    }
}
