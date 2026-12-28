//! The system battery. UPower's display device combines packs and estimates runtime. Only the physical
//! devices are guaranteed to have their own wear readings and history.

use std::{
    collections::HashMap,
    future::poll_fn,
    pin::pin,
    time::{Duration, UNIX_EPOCH},
};

use async_channel::{Receiver, Sender};
use dwerg_services::{bus, clock};
use zbus::{
    Connection,
    zvariant::{OwnedObjectPath, OwnedValue},
};

use crate::News;

const SERVICE: &str = "org.freedesktop.UPower";
const DEVICE: &str = "org.freedesktop.UPower.Device";
const ROOT: &str = "/org/freedesktop/UPower";
const DISPLAY: &str = "/org/freedesktop/UPower/devices/DisplayDevice";
const DAY: u32 = 86_400;
type Properties = HashMap<String, OwnedValue>;
type History = Vec<(u32, f64, u32)>;

/// What the battery is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Running on external power and charging.
    Charging,
    /// Supplying the computer.
    Discharging,
    /// Fully charged.
    Full,
    /// Connected to a power supply but waiting to charge.
    PluggedIn,
    /// No usable charge left.
    Empty,
    /// UPower has not reported its state yet.
    Unknown,
}

/// One reading in a graph.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    /// Seconds since the Unix epoch.
    pub at: i64,
    /// Percent for the charge graph, watts for the power graph.
    pub value: f64,
    /// Whether this was recorded during charging.
    pub charging: bool,
}

/// A snapshot of the battery and the readings available on this machine.
#[derive(Clone, Debug, PartialEq)]
pub struct Battery {
    /// Percent charged.
    pub charge: f64,
    /// Whether it charges or powers the machine.
    pub state: State,
    /// Estimated time to full or empty according to the state.
    pub seconds: Option<u64>,
    /// Full capacity as a percentage of design capacity.
    pub health: Option<f64>,
    /// A single battery's charge cycles.
    pub cycles: Option<u32>,
    /// Magnitude of the current energy rate, in watts.
    pub watts: Option<f64>,
    /// Seconds since the Unix epoch.
    pub now: i64,
    /// UPower history boundaries, in seconds since the Unix epoch.
    pub restarts: Vec<i64>,
    /// Charge over the last ten days, oldest first.
    pub charge_history: Vec<Sample>,
    /// Power over the last ten days, oldest first.
    pub rate_history: Vec<Sample>,
}

/// Formats a UPower timestamp in the local time zone.
pub fn local(at: i64, format: &str) -> String {
    let Ok(seconds) = u32::try_from(at) else { return String::new() };
    let time = clock::Moment::from(UNIX_EPOCH + Duration::from_secs(seconds.into()));
    time.format(format).to_string()
}

/// The machine already follows the display battery. Also refresh once a minute while there is one,
/// since its rate and history can change without a change of state or rounded percentage.
pub(crate) async fn follow(changed: Receiver<bool>, news: Sender<News>) {
    let mut present = false;
    loop {
        let notified = if present {
            let mut minute = pin!(async_io::Timer::after(Duration::from_secs(60)));
            let mut wake = pin!(changed.recv());
            poll_fn(|cx| {
                if minute.as_mut().poll(cx).is_ready() {
                    return std::task::Poll::Ready(Ok(true));
                }
                wake.as_mut().poll(cx)
            })
            .await
        } else {
            changed.recv().await
        };
        let Ok(available) = notified else { break };
        present = available;
        let battery = if present && let Ok(bus) = bus::system().await { read(&bus).await } else { None };
        if news.try_send(News::Battery(battery)).is_err() {
            break;
        }
    }
}

async fn properties(bus: &Connection, path: &str) -> zbus::Result<Properties> {
    let reply =
        bus.call_method(Some(SERVICE), path, Some("org.freedesktop.DBus.Properties"), "GetAll", &DEVICE).await?;
    reply.body().deserialize()
}

fn is_battery(props: &Properties) -> bool {
    let flag = |name| props.get(name).and_then(|v| bool::try_from(v).ok()) == Some(true);
    props.get("Type").and_then(|v| u32::try_from(v).ok()) == Some(2) && flag("IsPresent")
}

async fn read(bus: &Connection) -> Option<Battery> {
    let display = properties(bus, DISPLAY).await.ok()?;
    if !is_battery(&display) {
        return None;
    }
    let devices = bus.call_method(Some(SERVICE), ROOT, Some(SERVICE), "EnumerateDevices", &()).await;
    let devices: Vec<OwnedObjectPath> =
        devices.ok().and_then(|reply| reply.body().deserialize().ok()).unwrap_or_default();
    let mut packs = Vec::new();
    for path in devices {
        if path.as_str() != DISPLAY
            && let Ok(props) = properties(bus, path.as_str()).await
            && is_battery(&props)
            && props.get("PowerSupply").and_then(|v| bool::try_from(v).ok()) == Some(true)
        {
            packs.push((path, props));
        }
    }
    // A single pack's history belongs to that pack. Never label one of several packs as the whole system.
    let (path, device) = match &packs[..] {
        [(path, props)] => (path.as_str(), props),
        _ => (DISPLAY, &display),
    };
    let mut battery = snapshot(&display, device, packs.len() > 1, clock::now().timestamp())?;
    if packs.len() > 1 {
        battery.health = combined_health(packs.iter().map(|(_, pack)| pack)).or(battery.health);
    }
    if device.get("HasHistory").and_then(|v| bool::try_from(v).ok()) != Some(false) {
        (battery.charge_history, battery.restarts) = history(bus, path, "charge", battery.now).await;
        battery.rate_history = history(bus, path, "rate", battery.now).await.0;
    }
    Some(battery)
}

fn number(props: &Properties, name: &str) -> Option<f64> {
    f64::try_from(props.get(name)?).ok().filter(|v| v.is_finite())
}

fn combined_health<'a>(mut packs: impl Iterator<Item = &'a Properties>) -> Option<f64> {
    let (full, design) = packs.try_fold((0., 0.), |(full, design), pack| {
        let capacity = number(pack, "EnergyFull").filter(|&v| v > 0.)?;
        let original = number(pack, "EnergyFullDesign").filter(|&v| v > 0.)?;
        Some((full + capacity, design + original))
    })?;
    (design > 0.).then(|| (full / design * 100.).min(100.))
}

fn snapshot(display: &Properties, device: &Properties, several: bool, now: i64) -> Option<Battery> {
    let charge = number(display, "Percentage").filter(|v| (0.0..=100.0).contains(v))?;
    let state = match display.get("State").and_then(|v| u32::try_from(v).ok()) {
        Some(1) => State::Charging,
        Some(2) => State::Discharging,
        Some(3) => State::Empty,
        Some(4) => State::Full,
        Some(5 | 6) => State::PluggedIn,
        _ => State::Unknown,
    };
    let estimate = |name| {
        let seconds = i64::try_from(display.get(name)?).ok()?;
        u64::try_from(seconds).ok().filter(|&s| s > 0)
    };
    let seconds = match state {
        State::Charging => estimate("TimeToFull"),
        State::Discharging => estimate("TimeToEmpty"),
        _ => None,
    };
    let health = number(device, "Capacity")
        .filter(|&v| v > 0.)
        .map(|v| v.min(100.))
        .or_else(|| combined_health(std::iter::once(device)));
    let cycles = device
        .get("ChargeCycles")
        .and_then(|v| i32::try_from(v).ok())
        .and_then(|v| u32::try_from(v).ok())
        .filter(|_| !several);
    let watts = number(display, "EnergyRate").or_else(|| number(device, "EnergyRate")).map(f64::abs);
    Some(Battery {
        charge,
        state,
        seconds,
        health,
        cycles,
        watts,
        now,
        restarts: Vec::new(),
        charge_history: Vec::new(),
        rate_history: Vec::new(),
    })
}

async fn history(bus: &Connection, path: &str, kind: &str, now: i64) -> (Vec<Sample>, Vec<i64>) {
    let fetch = async |span: u32, points: u32| -> zbus::Result<History> {
        // UPower returns the most recent 95% of the requested span. Trim the result by timestamp below.
        let span = (span * 100).div_ceil(95);
        let reply = bus.call_method(Some(SERVICE), path, Some(DEVICE), "GetHistory", &(kind, span, points)).await?;
        reply.body().deserialize()
    };
    let long = fetch(10 * DAY, 240).await.unwrap_or_default();
    let recent = fetch(DAY, 288).await.unwrap_or_default();
    samples(long, recent, now, kind == "charge")
}

fn samples(long: History, recent: History, now: i64, percent: bool) -> (Vec<Sample>, Vec<i64>) {
    let mut restarts = Vec::new();
    let mut sample = |(at, value, state): (u32, f64, u32)| {
        let at = i64::from(at);
        if !(now - 10 * i64::from(DAY)..=now).contains(&at)
            || !value.is_finite()
            || percent && !(0.0..=100.0).contains(&value)
        {
            return None;
        }
        // Preserve the boundary even when the first real reading has the same timestamp.
        if state == 0 && value == 0. {
            restarts.push(at);
            return None;
        }
        Some(Sample { at, value: value.abs(), charging: state == 1 })
    };
    let mut history: Vec<_> =
        recent.into_iter().filter_map(&mut sample).filter(|s| s.at >= now - i64::from(DAY)).collect();
    let oldest = history.iter().map(|s| s.at).min().unwrap_or(now + 1);
    history.extend(long.into_iter().filter_map(sample).filter(|s| s.at < oldest));
    history.sort_by_key(|sample| sample.at);
    history.dedup_by_key(|sample| sample.at);
    restarts.sort_unstable();
    restarts.dedup();
    (history, restarts)
}

/// A fixed trace for headless views, supplied through `News::Battery` instead of the service.
#[doc(hidden)]
pub fn example() -> Battery {
    let now = 1_798_394_400;
    let mut charge_history = Vec::new();
    let mut rate_history = Vec::new();
    for step in (0..=960).rev() {
        let at = now - step * 900;
        let hour = (at % 86400) as f64 / 3600.;
        let charging = (5.0..8.0).contains(&hour);
        let full = 98. - (step / 96 % 4) as f64 * 2.;
        let value = match hour {
            h if h < 5. => 43. - h,
            h if h < 8. => 38. + (full - 38.) * (h - 5.) / 3.,
            h if h < 16. => full - (h - 8.) * 1.5,
            h => full - 12. - (h - 16.) * 3.75,
        };
        charge_history.push(Sample { at, value, charging });
        let value = if charging { 16. } else { 5. + 2. * (step as f64 * 0.37).sin() };
        rate_history.push(Sample { at, value, charging });
    }
    Battery {
        charge: 78.5,
        state: State::Discharging,
        seconds: Some(34_200),
        health: Some(92.38),
        cycles: Some(163),
        watts: Some(5.),
        now,
        restarts: Vec::new(),
        charge_history,
        rate_history,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn display(state: u32) -> Properties {
        Properties::from([
            ("Type".into(), 2u32.into()),
            ("State".into(), state.into()),
            ("IsPresent".into(), true.into()),
            ("Percentage".into(), 76.5.into()),
            ("TimeToEmpty".into(), 3500i64.into()),
            ("TimeToFull".into(), 1400i64.into()),
            ("EnergyRate".into(), (-5.3f64).into()),
        ])
    }

    #[test]
    fn charge_and_time_come_from_the_display_and_health_from_the_pack() -> Result<(), &'static str> {
        let pack = Properties::from([("Capacity".into(), 92.4.into()), ("ChargeCycles".into(), 163i32.into())]);
        let out = snapshot(&display(2), &pack, false, 5).ok_or("no battery")?;
        assert_eq!((out.charge, out.seconds, out.watts), (76.5, Some(3500), Some(5.3)));
        assert_eq!((out.health, out.cycles), (Some(92.4), Some(163)));
        assert_eq!(snapshot(&display(1), &pack, false, 5).ok_or("no battery")?.seconds, Some(1400));
        assert_eq!(snapshot(&display(4), &pack, false, 5).ok_or("no battery")?.seconds, None);
        Ok(())
    }

    #[test]
    fn unknown_readings_are_not_zeroes() {
        let mut props = display(1);
        assert!(is_battery(&props));
        props.insert("Type".into(), 3u32.into());
        assert!(!is_battery(&props));
        props.insert("ChargeCycles".into(), (-1i32).into());
        props.insert("TimeToFull".into(), 0i64.into());
        props.insert("Capacity".into(), 0f64.into());
        assert!(matches!(
            snapshot(&props, &props, false, 5),
            Some(Battery { seconds: None, cycles: None, health: None, .. })
        ));
        props.insert("Percentage".into(), f64::NAN.into());
        assert!(snapshot(&props, &props, false, 5).is_none());
    }

    #[test]
    fn wear_is_weighted_by_design_capacity() {
        let pack = |full: f64, design: f64| {
            Properties::from([("EnergyFull".into(), full.into()), ("EnergyFullDesign".into(), design.into())])
        };
        assert_eq!(combined_health([&pack(40., 40.), &pack(12., 20.)].into_iter()), Some(52. / 60. * 100.));
        assert_eq!(combined_health([&pack(40., 40.), &pack(12., 0.)].into_iter()), None);
    }

    #[test]
    fn a_restart_marker_neither_drops_the_level_nor_hides_a_real_zero() {
        let readings = vec![(3, 0., 0), (3, 74., 2), (4, 0., 0), (5, 0., 3)];
        for charge in [true, false] {
            let (history, restarts) = samples(vec![(3, 0., 0)], readings.clone(), 5, charge);
            assert_eq!(restarts, [3, 4]);
            assert_eq!(history.iter().map(|s| (s.at, s.value)).collect::<Vec<_>>(), [(3, 74.), (5, 0.)]);
        }
    }

    #[test]
    fn the_day_has_finer_detail_and_can_be_missing() {
        let now = 12 * DAY;
        let long = vec![(now - 3, 10., 2), (now - 2 * DAY, 22., 2), (1, 21., 2)];
        let day = vec![(now + 1, 42., 1), (now - 3, 25., 1), (now - 5, 23., 1), (now - 8, 120., 1), (1, 20., 2)];
        let (result, _) = samples(long.clone(), day, now.into(), true);
        assert_eq!(
            result.iter().map(|s| (s.value, s.charging)).collect::<Vec<_>>(),
            [(22., false), (23., true), (25., true)]
        );
        assert_eq!(samples(long, vec![(now - 20, f64::NAN, 1)], now.into(), true).0.len(), 2);
        assert_eq!(samples(vec![], vec![(now, -3., 2)], now.into(), false).0[0].value, 3.);
    }
}
