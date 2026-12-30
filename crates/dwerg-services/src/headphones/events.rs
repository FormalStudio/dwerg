//! Connection and charge edges. A second reading on the same connection only updates its values.
use super::{Headset, Level};
use crate::machine::{
    Known,
    bluetooth::{Device, DeviceState},
};
use std::collections::HashMap;

/// The battery that crossed a warning threshold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Battery {
    /// Left earbud.
    Left,
    /// Right earbud.
    Right,
    /// Both earbuds in the same report.
    Both,
    /// One headset battery.
    Single,
}

/// What has changed for a paired headset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// A case opened but automatic connection is unavailable.
    Offer,
    /// Start one connection.
    Connect,
    /// The audio link came up.
    Connected,
    /// One or both batteries crossed a threshold.
    Low(Battery),
    /// A new reading on the current link.
    Reading,
    /// The link ended.
    Disconnected,
}

#[derive(Default)]
struct Last {
    connected: bool,
    lowest: [Option<u8>; 3],
}

/// Per-device history for the active desktop.
#[derive(Default)]
pub struct Events {
    devices: HashMap<String, Last>,
    started: bool,
}

impl Events {
    /// Consume every transition, including ones hidden by the lock or notification preferences.
    pub fn hear(&mut self, known: &Known, auto: bool, mut emit: impl FnMut(&Device, Event, Headset)) {
        let radio = &known.bluetooth;
        self.devices.retain(|path, _| radio.devices.iter().any(|d| d.path == *path));
        for device in radio.devices.iter().filter(|d| d.paired) {
            let path = &device.path;
            let nearby = known.nearby.iter().find(|it| it.set.path == *path);
            let channel = known.headphones.iter().find(|set| set.path == *path);
            if nearby.is_none() && channel.is_none() && !matches!(&*device.icon, "audio-headphones" | "audio-headset") {
                continue;
            }
            let last = self.devices.entry(path.clone()).or_default();
            let fresh = nearby.is_some_and(super::Nearby::take);
            let was = std::mem::replace(&mut last.connected, device.connected);
            if !device.connected {
                last.lowest = [None; 3];
                if was {
                    emit(device, Event::Disconnected, Headset::default());
                }
                if let Some(near) = nearby {
                    let event = if fresh && !was && device.state == DeviceState::Disconnected && radio.is_on {
                        if auto && device.trusted && near.busy == Some(false) { Event::Connect } else { Event::Offer }
                    } else {
                        Event::Reading
                    };
                    emit(device, event, near.set.clone());
                }
                continue;
            }

            let mut set = channel.cloned().unwrap_or_else(|| Headset { path: path.clone(), ..Default::default() });
            if let Some(near) = nearby {
                if set.model.is_empty() {
                    set.model.clone_from(&near.set.model);
                }
                if set.left.is_none() && set.right.is_none() && set.single.is_none() {
                    set.left = near.set.left;
                    set.right = near.set.right;
                    set.case = near.set.case;
                }
            }
            if set.left.is_none() && set.right.is_none() && set.single.is_none() {
                set.single = device.battery.map(|b| Level { percent: b.as_percent().round() as u8, charging: false });
            }
            let mut warning = None;
            let levels = [(Battery::Left, set.left), (Battery::Right, set.right), (Battery::Single, set.single)];
            for (lowest, (part, level)) in last.lowest.iter_mut().zip(levels) {
                let Some(level) = level else { continue };
                if level.charging {
                    *lowest = None;
                    continue;
                }
                let now = level.percent;
                if lowest.is_some_and(|was| [20, 10].iter().any(|&limit| was > limit && now <= limit)) {
                    warning = match (warning, part) {
                        (Some(Battery::Left), Battery::Right) => Some(Battery::Both),
                        (Some(previous), _) => Some(previous),
                        (None, _) => Some(part),
                    };
                }
                *lowest = Some(lowest.map_or(now, |was| was.min(now)));
            }
            let event = if !was && self.started {
                Event::Connected
            } else if let Some(part) = warning {
                Event::Low(part)
            } else {
                Event::Reading
            };
            emit(device, event, set);
        }
        self.started |= radio.exists;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{headphones::Nearby, machine::bluetooth::Bluetooth};

    fn paired() -> Known {
        let device = Device { paired: true, trusted: true, icon: "audio-headset".into(), ..Default::default() };
        Known {
            bluetooth: Bluetooth { exists: true, is_on: true, devices: vec![device], ..Default::default() },
            ..Default::default()
        }
    }

    #[test]
    fn a_failure_or_a_change_of_preference_does_not_repeat_an_attempt() {
        for (auto, trusted, busy, expected) in [
            (true, true, Some(false), Event::Connect),
            (true, false, Some(false), Event::Offer),
            (false, true, Some(false), Event::Offer),
            (true, true, Some(true), Event::Offer),
            (true, true, None, Event::Offer),
        ] {
            let mut known = paired();
            known.bluetooth.devices[0].trusted = trusted;
            known.nearby.push(Nearby::opened(Headset::default(), 1, busy));
            let mut history = Events::default();
            let mut events = Vec::new();
            history.hear(&known, auto, |_, event, _| events.push(event));
            known.nearby[0].busy = Some(false);
            history.hear(&known, true, |_, event, _| events.push(event));
            history.hear(&Known::default(), true, |_, _, _| panic!("adapter gone"));
            history.hear(&known, true, |_, event, _| events.push(event));
            assert_eq!(events, [expected, Event::Reading, Event::Reading]);
        }
    }

    #[test]
    fn each_bud_crosses_each_threshold_independently() {
        let mut known = paired();
        known.bluetooth.devices[0].connected = true;
        let mut history = Events::default();
        let mut lows = Vec::new();
        for (left, right) in [(25, 30), (19, 25), (11, 20), (10, 15), (9, 10), (8, 8)] {
            let level = |percent| Some(Level { percent, charging: false });
            known.headphones = vec![Headset { left: level(left), right: level(right), ..Default::default() }];
            history.hear(&known, true, |_, event, _| {
                if let Event::Low(part) = event {
                    lows.push(part);
                }
            });
        }
        assert_eq!(lows, [Battery::Left, Battery::Right, Battery::Left, Battery::Right]);
    }

    #[test]
    fn simultaneous_crossings_make_one_warning_for_both_buds() {
        let mut known = paired();
        known.bluetooth.devices[0].connected = true;
        let mut history = Events::default();
        for (left, right, expected) in [
            (25, 30, Event::Reading),
            (20, 19, Event::Low(Battery::Both)),
            (19, 18, Event::Reading),
            (9, 10, Event::Low(Battery::Both)),
            (8, 8, Event::Reading),
        ] {
            let level = |percent| Some(Level { percent, charging: false });
            known.headphones = vec![Headset { left: level(left), right: level(right), ..Default::default() }];
            let mut events = Vec::new();
            history.hear(&known, true, |_, event, _| events.push(event));
            assert_eq!(events, [expected]);
        }
    }

    #[test]
    fn no_popup_for_an_existing_connection_and_one_for_each_threshold_until_charging() {
        let mut known = paired();
        known.bluetooth.devices[0].connected = true;
        known.headphones.push(Headset::default());
        let mut history = Events::default();
        let mut lows = Vec::new();
        for (percent, charging) in [
            (25, false),
            (20, false),
            (21, false),
            (19, false),
            (10, false),
            (8, true),
            (25, true),
            (22, false),
            (17, false),
        ] {
            known.headphones[0].left = Some(Level { percent, charging });
            history.hear(&known, true, |_, event, _| match event {
                Event::Reading => {}
                Event::Low(Battery::Left) => lows.push(percent),
                _ => panic!("unexpected {event:?}"),
            });
        }
        assert_eq!(lows, [20, 10, 17]);
    }
}
