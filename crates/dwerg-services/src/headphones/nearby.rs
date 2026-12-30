//! A monitor is owned by one active session. Discovery beside A2DP makes the sound crackle.
use super::{Control, Headset, Level, airpods, nothing};
use crate::bus::{Inbox, hear, hear_from, owner, owners};
use async_channel::{Receiver, Sender};
use futures_lite::future::or;
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    sync::{Arc, Mutex, Once, OnceLock, PoisonError},
    time::{Duration, Instant},
};
use zbus::{
    Connection, MatchRule, Message, Proxy,
    fdo::{DBusProxy, ObjectManager, ObjectManagerProxy},
    message::{Header, Type},
    zvariant::{ObjectPath, OwnedObjectPath, OwnedValue},
};

const BLUEZ: &str = "org.bluez";
const ROOT: &str = "/org/dwerg/Earbuds";
const MANAGER: &str = "org.bluez.AdvertisementMonitorManager1";

/// A case seen on a paired BlueZ device. A serial is consumed at most once.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Nearby {
    /// Readings from this advertisement, never a previous connection.
    pub set: Headset,
    /// New on opening the case, or on first sight of buds already out after login or wake.
    pub serial: u64,
    /// Only a case with both buds charging can report that it is free.
    pub busy: Option<bool>,
    pub(super) consumed: Arc<OnceLock<()>>,
}

impl Nearby {
    /// A new case opening.
    pub fn opened(set: Headset, serial: u64, busy: Option<bool>) -> Self {
        Self { set, serial, busy, consumed: Arc::default() }
    }

    pub(super) fn take(&self) -> bool {
        self.serial != 0 && self.consumed.set(()).is_ok()
    }
}

struct Report {
    set: Headset,
    open: Option<bool>,
    out: bool,
    counter: Option<u8>,
    busy: Option<bool>,
}

fn apple(data: &[u8]) -> Option<Report> {
    let &[7, 25, 1, lo, hi, flags, buds, power, lid, _, connection, ..] = data else { return None };
    if data.len() != 27 {
        return None;
    }
    let model = airpods::model(&format!("v004cp{hi:02x}{lo:02x}"))?;
    if model.single {
        return None;
    }
    let level = |n: u8, mask| (n <= 10).then(|| Level { percent: n * 10, charging: power & mask != 0 });
    let primary = level(buds & 15, 0x10);
    let secondary = level(buds >> 4, 0x20);
    let (left, right) = if flags & 0x20 != 0 { (primary, secondary) } else { (secondary, primary) };
    let in_case = flags & 0x40 != 0;
    let open = in_case.then_some(lid & 8 == 0);
    Some(Report {
        set: Headset { model: model.art.into(), left, right, case: level(power & 15, 0x40), ..Default::default() },
        open,
        counter: in_case.then_some(lid & 7),
        out: flags & 4 == 0,
        busy: match connection {
            0 | 4 if open == Some(true) && flags & 4 != 0 && power & 0x30 == 0x30 => Some(false),
            5..=7 | 9 => Some(true),
            _ => None,
        },
    })
}

fn fast_pair(data: &[u8], model: &str) -> Option<Report> {
    // The Fast Pair hide indication alone means either a closed case or removal.
    let mut rest = data.strip_prefix(&[0])?;
    while let Some((&header, bytes)) = rest.split_first() {
        let (values, tail) = bytes.split_at_checked(usize::from(header >> 4))?;
        rest = tail;
        if !matches!(header, 0x33 | 0x34) {
            continue;
        }
        let level = |value: u8| {
            let percent = value & 127;
            (percent <= 100).then_some(Level { percent, charging: value & 128 != 0 })
        };
        let (left, right, case) = (level(values[0]), level(values[1]), level(values[2]));
        let buds = nothing::earbuds(model);
        let docked = buds && left.zip(right).is_some_and(|(l, r)| l.charging && r.charging);
        let out = [left, right].into_iter().flatten().any(|b| !b.charging && b.percent < 100);
        let open = if header == 0x33 {
            Some(true)
        } else if docked {
            Some(false)
        } else {
            None
        };
        return Some(Report {
            set: Headset { model: model.into(), left, right, case, ..Default::default() },
            open,
            out,
            counter: None,
            busy: (open == Some(true) && docked).then_some(false),
        });
    }
    None
}

#[derive(Default)]
struct Lid {
    open: Option<bool>,
    counter: Option<u8>,
    out: bool,
    held: bool,
    closed: bool,
    serial: u64,
    consumed: Arc<OnceLock<()>>,
    seen: bool,
}

pub(super) struct Lids {
    devices: BTreeMap<String, Lid>,
    next: u64,
    started: Instant,
}

impl Default for Lids {
    fn default() -> Self {
        Self { devices: BTreeMap::new(), next: 0, started: Instant::now() }
    }
}

impl Lids {
    pub(super) fn leave_alone(&mut self, path: &str) {
        let lid = self.devices.entry(path.into()).or_default();
        lid.held = true;
        lid.closed = false;
        lid.counter = None;
        let _ = lid.consumed.set(());
    }

    fn lost(&mut self, path: &str) {
        if let Some(lid) = self.devices.get_mut(path)
            && lid.held
        {
            lid.closed = true;
            lid.open = Some(false);
            lid.out = false;
        }
    }

    fn prepare_for_sleep(&mut self, sleeping: bool, now: Instant) -> bool {
        if sleeping {
            return false;
        }
        self.started = now;
        for lid in self.devices.values_mut() {
            lid.seen = false;
        }
        true
    }

    fn hear(&mut self, path: &str, mut report: Report, now: Instant) -> Option<Nearby> {
        let lid = self.devices.entry(path.into()).or_default();
        let turned = report.counter.zip(lid.counter).is_some_and(|(new, old)| old != new);
        let opened = report.open == Some(true) && (lid.open != Some(true) || turned);
        let first = !std::mem::replace(&mut lid.seen, true);
        let at_start = first && now.saturating_duration_since(self.started) < Duration::from_secs(10);
        let removed = report.out && !lid.out && lid.open == Some(false);
        if report.open == Some(false) {
            lid.closed = true;
        }
        if opened && (lid.closed || turned) {
            lid.held = false;
            lid.closed = false;
        }
        lid.open = report.open.or(lid.open);
        lid.counter = report.counter.or(lid.counter);
        lid.out = report.out;
        if lid.held || !(report.open == Some(true) || report.out) {
            return None;
        }
        if opened || removed || at_start && report.out {
            self.next += 1;
            lid.serial = self.next;
            lid.consumed = Arc::default();
        }
        report.set.path = path.into();
        Some(Nearby { set: report.set, serial: lid.serial, busy: report.busy, consumed: lid.consumed.clone() })
    }
}

/// Devices with a case that wait. BlueZ forgets one that it has not heard for half a minute.
const MAX_FOUND: usize = 1024;

/// What BlueZ tells the monitor. Of one device its last loss and what was found after that matter.
struct Told {
    changes: Mutex<VecDeque<Change>>,
    wakes: (Sender<()>, Receiver<()>),
}

impl Told {
    fn new() -> Self {
        Self { changes: Mutex::default(), wakes: async_channel::bounded(1) }
    }

    fn put(&self, change: Change) {
        let mut changes = self.changes.lock().unwrap_or_else(PoisonError::into_inner);
        match &change {
            Change::Found(path) => changes.retain(|other| !matches!(other, Change::Found(of) if of == path)),
            Change::Lost(path) => {
                changes.retain(|other| !matches!(other, Change::Found(of) | Change::Lost(of) if of == path));
            }
            // It ends all of them.
            _ => changes.clear(),
        }
        let is_same = |other: &Change| std::mem::discriminant(other) == std::mem::discriminant(&change);
        if changes.iter().filter(|other| is_same(other)).count() >= MAX_FOUND {
            CROWDED.call_once(|| tracing::warn!("there are more headphone cases around than can be looked at"));
            if matches!(change, Change::Found(_)) {
                return;
            }
            // The loss that has waited the longest is given up for the last one.
            if let Some(first) = changes.iter().position(is_same) {
                changes.remove(first);
            }
        }
        changes.push_back(change);
        drop(changes);
        // A full one wakes as well.
        let _ = self.wakes.0.try_send(());
    }

    fn take(&self) -> Option<Change> {
        self.changes.lock().unwrap_or_else(PoisonError::into_inner).pop_front()
    }

    async fn next(&self) -> Change {
        loop {
            if let Some(change) = self.take() {
                return change;
            }
            let _ = self.wakes.1.recv().await;
        }
    }
}

struct Monitor {
    owner: String,
    told: Arc<Told>,
}

impl Monitor {
    fn hears(&self, header: &Header<'_>, change: Change) {
        if header.sender().is_some_and(|name| name.as_str() == self.owner) {
            self.told.put(change);
        }
    }
}

#[zbus::interface(name = "org.bluez.AdvertisementMonitor1")]
impl Monitor {
    fn activate(&self) {}
    fn release(&self, #[zbus(header)] header: Header<'_>) {
        self.hears(&header, Change::Released);
    }
    fn device_found(&self, device: OwnedObjectPath, #[zbus(header)] header: Header<'_>) {
        self.hears(&header, Change::Found(device.to_string()));
    }
    fn device_lost(&self, device: OwnedObjectPath, #[zbus(header)] header: Header<'_>) {
        self.hears(&header, Change::Lost(device.to_string()));
    }
    #[zbus(property, name = "RSSIHighThreshold")]
    fn high(&self) -> i16 {
        -77
    }
    #[zbus(property, name = "RSSIHighTimeout")]
    fn high_timeout(&self) -> u16 {
        1
    }
    #[zbus(property, name = "RSSILowThreshold")]
    fn low(&self) -> i16 {
        -85
    }
    #[zbus(property, name = "RSSILowTimeout")]
    fn low_timeout(&self) -> u16 {
        8
    }
    #[zbus(property, name = "RSSISamplingPeriod")]
    fn period(&self) -> u16 {
        0
    }
    #[zbus(property, name = "Type")]
    fn kind(&self) -> &str {
        "or_patterns"
    }
    #[zbus(property)]
    fn patterns(&self) -> Vec<(u8, u8, Vec<u8>)> {
        vec![(0, 0xff, vec![0x4c, 0, 7, 25]), (0, 0x16, vec![0x2c, 0xfe])]
    }
}

const DEVICE: &str = "org.bluez.Device1";
type Properties = HashMap<String, OwnedValue>;

enum Change {
    Found(String),
    Lost(String),
    Released,
    Identity,
    Register(String),
    RemoveAdapter(String),
    Removed(String),
    Update(String, Properties, Vec<String>),
    /// BlueZ said more than there was room for.
    Missed,
}

/// The properties of a device that matter. Most others change with every advertisement.
const KEPT: [&str; 7] = ["Paired", "Address", "AddressType", "Modalias", "UUIDs", "ManufacturerData", "ServiceData"];

/// Devices and adapters that wait.
const MAX_WAITING: usize = 256;
/// Bytes of a message about a device.
const LONGEST: usize = 16 * 1024;

/// What BlueZ says, in its order. What a device says after another is one change, unless it went between them.
#[derive(Default)]
struct Waiting {
    changes: VecDeque<Change>,
    is_missed: bool,
}

impl Inbox for Waiting {
    fn put(&mut self, message: &Message) {
        let is_long = message.data().len() > LONGEST;
        let change = if is_long { None } else { signal(message) };
        // An adapter that comes back at the same path has to get its monitor again, which reading cannot tell.
        if let Some(Change::RemoveAdapter(path)) = &change
            && self.is_missed
            && self.changes.len() < MAX_WAITING
            && !self.changes.iter().any(|other| matches!(other, Change::RemoveAdapter(of) if of == path))
        {
            return self.changes.extend(change);
        }
        // All of it is read again, and what comes until then is in that.
        if self.is_missed {
            return;
        }
        if is_long {
            return self.miss();
        }
        let Some(mut change) = change else { return };
        if let Change::Update(path, values, invalid) = &mut change {
            values.retain(|name, _| KEPT.contains(&&**name));
            invalid.retain(|name| KEPT.contains(&&**name));
            if values.is_empty() && invalid.is_empty() {
                return;
            }
            let last = self.changes.iter_mut().rev().find(|other| match other {
                Change::Update(of, ..) | Change::Removed(of) => of == path,
                Change::RemoveAdapter(of) => path.strip_prefix(&**of).is_some_and(|rest| rest.starts_with('/')),
                _ => false,
            });
            if let Some(Change::Update(_, before, gone)) = last {
                before.retain(|name, _| !invalid.contains(name));
                before.extend(values.drain());
                gone.extend(invalid.drain(..).filter(|name| !gone.contains(name)).collect::<Vec<_>>());
                return;
            }
        }
        if self.changes.len() == MAX_WAITING {
            self.miss();
            return self.put(message);
        }
        self.changes.push_back(change);
    }
}

impl Waiting {
    fn miss(&mut self) {
        self.is_missed = true;
        self.changes.retain(|change| matches!(change, Change::RemoveAdapter(_)));
    }

    fn take(&mut self) -> Option<Change> {
        let change = self.changes.pop_front();
        change.or_else(|| std::mem::take(&mut self.is_missed).then_some(Change::Missed))
    }
}

fn signal(message: &Message) -> Option<Change> {
    let header = message.header();
    let body = message.body();
    match header.member()?.as_str() {
        "InterfacesAdded" => {
            let (path, mut added) = body.deserialize::<(OwnedObjectPath, HashMap<String, Properties>)>().ok()?;
            if added.contains_key(MANAGER) {
                Some(Change::Register(path.to_string()))
            } else {
                Some(Change::Update(path.to_string(), added.remove(DEVICE)?, Vec::new()))
            }
        }
        "InterfacesRemoved" => {
            let (path, removed) = body.deserialize::<(OwnedObjectPath, Vec<String>)>().ok()?;
            if removed.iter().any(|name| name == MANAGER || name == "org.bluez.Adapter1") {
                Some(Change::RemoveAdapter(path.to_string()))
            } else {
                removed.iter().any(|name| name == DEVICE).then(|| Change::Removed(path.to_string()))
            }
        }
        "PropertiesChanged" => {
            let (interface, values, invalid) = body.deserialize::<(String, Properties, Vec<String>)>().ok()?;
            if interface != DEVICE {
                return None;
            }
            Some(Change::Update(header.path()?.to_string(), values, invalid))
        }
        _ => None,
    }
}

#[derive(Default)]
struct Devices {
    properties: HashMap<String, Properties>,
    paired: HashMap<String, String>,
    watching: HashMap<String, Option<String>>,
    visible: BTreeMap<String, (String, Nearby)>,
}

impl Devices {
    fn remove(&mut self, path: &str) {
        self.properties.remove(path);
        self.paired.remove(path);
        self.watching.remove(path);
        self.visible.retain(|device, (source, _)| device != path && source != path);
    }

    fn remove_adapter(&mut self, adapter: &str) {
        let prefix = format!("{adapter}/");
        self.properties.retain(|path, _| !path.starts_with(&prefix));
        self.paired.retain(|path, _| !path.starts_with(&prefix));
        self.watching.retain(|path, _| !path.starts_with(&prefix));
        self.visible.retain(|path, _| !path.starts_with(&prefix));
    }

    async fn update(
        &mut self,
        session: &Connection,
        keys: &super::identity::Keys,
        path: &str,
        values: Properties,
        invalid: Vec<String>,
    ) -> bool {
        let props = self.properties.entry(path.into()).or_default();
        let identity_changed = ["Paired", "Address", "Modalias"].iter().any(|name| values.contains_key(*name));
        let mut changed = false;
        for name in invalid {
            changed |= props.remove(&name).is_some();
        }
        for (name, value) in values {
            if KEPT.contains(&&*name) {
                props.insert(name, value);
                changed = true;
            }
        }
        if !changed {
            return false;
        }
        let paired = props.get("Paired").and_then(|v| bool::try_from(v).ok()) == Some(true);
        if paired && let Some(address) = props.get("Address").and_then(|v| <&str>::try_from(v).ok()) {
            self.paired.insert(path.into(), address.into());
            if identity_changed
                && props.get("Modalias").and_then(|v| <&str>::try_from(v).ok()).and_then(airpods::model).is_some()
            {
                keys.load(session, address).await;
            }
        } else if self.paired.remove(path).is_some() {
            self.visible.remove(path);
        }
        true
    }

    fn report(&self, control: &Control, source: &str) -> Option<(String, Report)> {
        let props = self.properties.get(source)?;
        let paired = self.paired.contains_key(source);
        if let Some(mut data) =
            props.get("ManufacturerData").and_then(|v| HashMap::<u16, OwnedValue>::try_from(v.try_clone().ok()?).ok())
            && let Some(bytes) = data.remove(&76).and_then(|v| Vec::<u8>::try_from(v).ok())
            && let Some(report) = apple(&bytes)
        {
            if paired {
                return Some((source.into(), report));
            }
            if <&str>::try_from(props.get("AddressType")?).ok()? != "random" {
                return None;
            }
            let address = <&str>::try_from(props.get("Address")?).ok()?;
            let path = control.keys.resolve(address, &self.paired)?;
            if path.rsplit_once('/')?.0 != source.rsplit_once('/')?.0 {
                return None;
            }
            let alias = <&str>::try_from(self.properties.get(path)?.get("Modalias")?).ok()?;
            return (airpods::model(alias)?.art == report.set.model).then(|| (path.into(), report));
        }
        if !paired {
            return None;
        }
        let uuids = Vec::<String>::try_from(props.get("UUIDs")?.try_clone().ok()?).ok()?;
        if !uuids.iter().any(|id| id.eq_ignore_ascii_case(nothing::CONTROL)) {
            return None;
        }
        let mut data = HashMap::<String, OwnedValue>::try_from(props.get("ServiceData")?.try_clone().ok()?).ok()?;
        let value = data.remove("0000fe2c-0000-1000-8000-00805f9b34fb")?;
        let models = control.models.borrow();
        let model = models.get(source).map(String::as_str).unwrap_or_default();
        Some((source.into(), fast_pair(&Vec::<u8>::try_from(value).ok()?, model)?))
    }

    fn refresh(&mut self, control: &Control, source: &str) {
        if !self.watching.contains_key(source) {
            return;
        }
        self.visible.retain(|_, (old, _)| old != source);
        if let Some((path, report)) = self.report(control, source) {
            self.watching.insert(source.into(), Some(path.clone()));
            self.visible.remove(&path);
            if let Some(item) = control.lids.borrow_mut().hear(&path, report, Instant::now()) {
                self.visible.insert(path, (source.into(), item));
            }
        }
    }
}

static UNAVAILABLE: Once = Once::new();
static MISSING: Once = Once::new();
static FAILED: Once = Once::new();
static CROWDED: Once = Once::new();

fn unavailable(error: &zbus::Error) {
    UNAVAILABLE.call_once(|| tracing::warn!("Headphone advertising unavailable: {error}"));
}

async fn register(bus: &Connection, path: &str) -> bool {
    let register = async {
        let proxy = Proxy::new(bus, BLUEZ, path, MANAGER).await?;
        proxy.call::<_, _, ()>("RegisterMonitor", &(ObjectPath::from_static_str_unchecked(ROOT),)).await
    };
    if let Err(error) = register.await {
        FAILED.call_once(|| tracing::warn!("BlueZ could not register the headphone monitor: {error}"));
        return false;
    }
    true
}

pub(super) async fn run(
    bus: &Connection,
    session: &Connection,
    control: &Control,
    near: &impl Fn(Vec<Nearby>),
    available: &impl Fn(bool),
) -> zbus::Result<()> {
    let owner = DBusProxy::new(bus).await?.get_name_owner(BLUEZ.try_into()?).await?.to_string();
    let told = Arc::new(Told::new());
    bus.object_server().at(ROOT, ObjectManager).await?;
    bus.object_server().at(format!("{ROOT}/Cases"), Monitor { owner, told: told.clone() }).await?;
    let rule = MatchRule::builder().msg_type(Type::Signal).sender(BLUEZ)?.build();
    let mut signals = hear_from(bus, BLUEZ, [rule], Waiting::default()).await?;
    let objects = ObjectManagerProxy::new(bus, BLUEZ, "/").await?;
    let mut devices = Devices::default();
    let mut adapters = HashSet::new();
    let mut manager = false;
    for (path, mut interfaces) in objects.get_managed_objects().await? {
        if interfaces.contains_key(MANAGER) {
            manager = true;
            if register(bus, path.as_str()).await {
                adapters.insert(path.to_string());
            }
        }
        if let Some(props) = interfaces.remove(DEVICE) {
            devices.update(session, &control.keys, path.as_str(), props, Vec::new()).await;
        }
    }
    if !manager {
        MISSING.call_once(|| tracing::warn!("BlueZ has no advertisement monitor manager for headphones"));
    }
    available(!adapters.is_empty());
    let mut last = Vec::new();
    loop {
        let signal = signals.next_of(Waiting::take);
        let identity = async {
            control.keys.changed().await;
            Some(Change::Identity)
        };
        let Some(change) = or(async { Some(told.next().await) }, or(signal, identity)).await else { break };
        match change {
            Change::Identity => {
                let unresolved: Vec<_> =
                    devices.watching.iter().filter(|(_, id)| id.is_none()).map(|(path, _)| path.clone()).collect();
                for path in unresolved {
                    devices.refresh(control, &path);
                }
            }
            Change::Missed => {
                let all = objects.get_managed_objects().await?;
                let has = |path: &str, interface: &str| {
                    let of = all.iter().find(|(of, _)| of.as_str() == path);
                    of.is_some_and(|(_, interfaces)| interfaces.contains_key(interface))
                };
                for path in adapters.clone().into_iter().filter(|path| !has(path, MANAGER)) {
                    devices.remove_adapter(&path);
                    adapters.remove(&path);
                }
                let gone: Vec<_> = devices.properties.keys().filter(|path| !has(path, DEVICE)).cloned().collect();
                for path in gone {
                    control.models.borrow_mut().remove(&path);
                    devices.remove(&path);
                }
                for (path, mut interfaces) in all {
                    let path = path.to_string();
                    if interfaces.contains_key(MANAGER) && !adapters.contains(&path) && register(bus, &path).await {
                        adapters.insert(path.clone());
                    }
                    let Some(props) = interfaces.remove(DEVICE) else { continue };
                    let missing = KEPT.iter().filter(|name| !props.contains_key(**name));
                    let missing = missing.map(|name| (*name).to_owned()).collect();
                    devices.update(session, &control.keys, &path, props, missing).await;
                    if !devices.paired.contains_key(&path) {
                        control.models.borrow_mut().remove(&path);
                    }
                    devices.refresh(control, &path);
                }
                available(!adapters.is_empty());
            }
            Change::Register(path) => {
                if !adapters.contains(&path) && register(bus, &path).await {
                    adapters.insert(path);
                    available(true);
                }
            }
            Change::RemoveAdapter(path) => {
                devices.remove_adapter(&path);
                adapters.remove(&path);
                available(!adapters.is_empty());
            }
            Change::Released => {
                devices.watching.clear();
                devices.visible.clear();
                adapters.clear();
                available(false);
                FAILED.call_once(|| tracing::warn!("BlueZ released the headphone monitor"));
            }
            Change::Removed(path) => {
                control.models.borrow_mut().remove(&path);
                devices.remove(&path);
            }
            Change::Update(path, values, invalid) => {
                if !devices.update(session, &control.keys, &path, values, invalid).await {
                    continue;
                }
                if !devices.paired.contains_key(&path) {
                    control.models.borrow_mut().remove(&path);
                }
                devices.refresh(control, &path);
            }
            Change::Found(path) => {
                if !path.rsplit_once('/').is_some_and(|(adapter, _)| adapters.contains(adapter)) {
                    continue;
                }
                devices.watching.entry(path.clone()).or_insert_with(|| {
                    control.keys.retry();
                    None
                });
                devices.refresh(control, &path);
            }
            Change::Lost(path) => {
                if let Some(Some(device)) = devices.watching.remove(&path)
                    && !devices.watching.values().flatten().any(|other| other == &device)
                {
                    control.lids.borrow_mut().lost(&device);
                }
                devices.visible.retain(|_, (source, _)| source != &path);
            }
        }
        let current: Vec<_> = devices.visible.values().map(|(_, item)| item.clone()).collect();
        if last != current {
            near(current.clone());
            last = current;
        }
    }
    Ok(())
}

/// Whether the machine has woken up, and whether somebody else is BlueZ now or nobody.
#[derive(Default)]
struct Restarts {
    is_awake: bool,
    is_other: bool,
}

impl Inbox for Restarts {
    fn put(&mut self, message: &Message) {
        if owner(message).is_some() {
            self.is_other = true;
        } else if message.header().member().is_some_and(|member| member.as_str() == "PrepareForSleep") {
            self.is_awake |= message.body().deserialize::<bool>().is_ok_and(|sleeps| !sleeps);
        }
    }
}

pub(super) async fn follow(
    bus: &Connection,
    session: &Connection,
    control: &Control,
    near: &impl Fn(Vec<Nearby>),
    available: &impl Fn(bool),
) {
    let watch = async {
        let manager = "org.freedesktop.login1.Manager";
        let sleep = MatchRule::builder().msg_type(Type::Signal).sender("org.freedesktop.login1")?;
        let sleep = sleep.interface(manager)?.member("PrepareForSleep")?.build();
        let mut restarts = hear(bus, [sleep, owners(BLUEZ)?], Restarts::default()).await?;
        loop {
            let restart = restarts.next_of(|all| {
                let Restarts { is_awake, is_other } = std::mem::take(all);
                (is_awake || is_other).then_some(is_awake)
            });
            let restart = async {
                let is_awake = restart.await?;
                if is_awake {
                    control.lids.borrow_mut().prepare_for_sleep(false, Instant::now());
                }
                Some(())
            };
            let listen = async {
                // Dropping this connection unregisters the monitor on wake or session handover.
                if let Ok(connection) = Connection::system().await {
                    if let Err(error) = run(&connection, session, control, near, available).await {
                        unavailable(&error);
                    }
                    near(Vec::new());
                    available(false);
                }
                std::future::pending().await
            };
            if or(restart, listen).await.is_none() {
                break;
            }
            near(Vec::new());
            available(false);
        }
        zbus::Result::Ok(())
    };
    let _ = watch.await;
    std::future::pending().await
}

#[cfg(test)]
#[allow(clippy::expect_used, reason = "a missing report fails the replay")]
mod tests {
    use super::*;
    use futures_lite::StreamExt;

    fn pods(flags: u8, power: u8, lid: u8, activity: u8) -> Report {
        let mut bytes = [0; 27];
        bytes[..11].copy_from_slice(&[7, 25, 1, 0x27, 0x20, flags, 0x78, power, lid, 0, activity]);
        apple(&bytes).expect("a Pro 3 case")
    }

    #[test]
    fn missing_manager_can_warn_after_bluez_starts_late() {
        super::super::tests::private_bus(async |address| {
            let bus = zbus::connection::Builder::address(address).expect("test bus").build().await.expect("connected");
            let control = Control::default();
            let error = run(&bus, &bus, &control, &|_| {}, &|_| {}).await.expect_err("BlueZ has not started");
            unavailable(&error);
            assert!(UNAVAILABLE.is_completed());
            assert!(!std::ptr::eq(&UNAVAILABLE, &MISSING));
            let _server = zbus::connection::Builder::address(address)
                .expect("test bus")
                .name(BLUEZ)
                .expect("BlueZ")
                .serve_at("/", ObjectManager)
                .expect("objects")
                .build()
                .await
                .expect("server");
            let (send, receive) = async_channel::bounded(1);
            or(
                async {
                    let _ = run(&bus, &bus, &control, &|_| {}, &|active| {
                        let _ = send.try_send(active);
                    })
                    .await;
                    panic!("monitor stopped")
                },
                async {
                    assert!(!receive.recv().await.expect("status"));
                },
            )
            .await;
            assert!(MISSING.is_completed());
        });
    }

    #[test]
    fn what_the_monitor_is_told_is_little_and_no_loss_is_missing() {
        let told = Told::new();
        for n in 0..5000 {
            told.put(Change::Found(device(1)));
            told.put(Change::Lost(device(1)));
            told.put(Change::Found(device(1)));
            told.put(Change::Found(device(n + 2)));
        }
        told.put(Change::Lost(device(1)));
        let all: Vec<_> = std::iter::from_fn(|| told.take()).collect();
        assert_eq!(all.len(), MAX_FOUND);
        assert!(!all.iter().any(|change| matches!(change, Change::Found(path) if *path == device(1))));
        assert!(matches!(all.last(), Some(Change::Lost(path)) if *path == device(1)));
        for n in 0..5000 {
            told.put(Change::Lost(device(n)));
        }
        assert_eq!(told.changes.lock().unwrap().len(), MAX_FOUND);
        told.put(Change::Released);
        assert!(matches!(told.take(), Some(Change::Released)));
        assert!(told.take().is_none());
    }

    fn device(n: usize) -> String {
        format!("/org/bluez/hci0/dev_{n}")
    }

    fn changed(n: usize, name: &'static str, invalid: &[&str]) -> Message {
        let values = HashMap::from([(name, zbus::zvariant::Value::from(true))]);
        let of = [&*device(n), "org.freedesktop.DBus.Properties", "PropertiesChanged"];
        crate::bus::tests::signal(":1.1", of, &(DEVICE, values, invalid))
    }

    #[test]
    fn what_a_device_says_is_one_change_until_it_goes() {
        let mut all = Waiting::default();
        for _ in 0..5000 {
            all.put(&changed(1, "RSSI", &[]));
            all.put(&changed(1, "Paired", &["Modalias"]));
            all.put(&changed(1, "Address", &["Paired"]));
        }
        let of = ["/", "org.freedesktop.DBus.ObjectManager", "InterfacesRemoved"];
        all.put(&crate::bus::tests::signal(
            ":1.1",
            of,
            &(ObjectPath::try_from(device(1)).expect("path"), vec![DEVICE]),
        ));
        all.put(&changed(1, "Paired", &[]));
        let Some(Change::Update(_, values, invalid)) = all.take() else { panic!("nothing is said") };
        assert_eq!(values.keys().collect::<Vec<_>>(), ["Address"]);
        assert_eq!(invalid, ["Modalias", "Paired"]);
        assert!(matches!(all.take(), Some(Change::Removed(_))));
        assert!(matches!(all.take(), Some(Change::Update(..))));
        assert!(all.take().is_none());
        for n in 0..5000 {
            all.put(&changed(n, "Paired", &[]));
            assert!(all.changes.len() <= MAX_WAITING);
        }
        for _ in 0..5000 {
            let adapter = ObjectPath::from_static_str_unchecked("/org/bluez/hci0");
            all.put(&crate::bus::tests::signal(":1.1", of, &(adapter, vec![MANAGER])));
        }
        assert!(matches!(all.take(), Some(Change::RemoveAdapter(_))));
        assert!(matches!(all.take(), Some(Change::Missed)));
        all.put(&changed(1, "Paired", &[&"x".repeat(LONGEST)]));
        assert!(matches!(all.take(), Some(Change::Missed)));
        assert!(all.take().is_none());
    }

    #[test]
    fn too_much_at_once_has_all_of_it_read_again() {
        crate::bus::tests::private(async |address| {
            let connect = async || {
                let builder = zbus::connection::Builder::address(address).expect("test bus");
                builder.build().await.expect("connected")
            };
            let (bus, service) = (connect().await, connect().await);
            let mut calls = zbus::MessageStream::from(&service);
            service.request_name(BLUEZ).await.expect("BlueZ");
            let is_there = std::cell::Cell::new(true);
            let serves = async {
                while let Some(Ok(call)) = calls.next().await {
                    if call.message_type() != Type::MethodCall {
                        continue;
                    }
                    let is_list = call.header().member().is_some_and(|name| name.as_str() == "GetManagedObjects");
                    let answer = if is_list {
                        let adapter = ObjectPath::from_static_str_unchecked("/org/bluez/hci0");
                        let none = HashMap::<&str, zbus::zvariant::Value<'_>>::new();
                        let all = is_there.get().then(|| (adapter, HashMap::from([(MANAGER, none)])));
                        crate::bus::tests::answer(&call, &all.into_iter().collect::<HashMap<_, _>>())
                    } else {
                        crate::bus::tests::nothing(&call)
                    };
                    service.send(&answer).await.expect("answered");
                }
                panic!("the bus is gone");
            };
            let control = Control::default();
            let (tells, told) = async_channel::unbounded();
            let (near, available) = (|_| {}, |is| _ = tells.try_send(is));
            let test = async {
                let mut runs = Box::pin(run(&bus, &bus, &control, &near, &available));
                let mut next = async || {
                    or(async { told.recv().await.ok() }, async {
                        runs.as_mut().await.expect("monitor");
                        None
                    })
                    .await
                };
                assert_eq!(next().await, Some(true));
                // Nobody reads while this comes, and the end of the adapter is not said.
                is_there.set(false);
                for n in 0..MAX_WAITING + 50 {
                    service.send(&changed(n, "Paired", &[])).await.expect("sent");
                }
                DBusProxy::new(&service).await.expect("bus").get_id().await.expect("answered");
                DBusProxy::new(&bus).await.expect("bus").get_id().await.expect("answered");
                assert_eq!(next().await, Some(false));
            };
            or(test, serves).await;
        });
    }

    #[test]
    fn many_devices_hold_up_no_answer() {
        let values = HashMap::from([("Paired", zbus::zvariant::Value::from(true))]);
        let body = (DEVICE, values, Vec::<&str>::new());
        let signal = ["/org/bluez/hci0/dev_1", "org.freedesktop.DBus.Properties", "PropertiesChanged"];
        let answers = |call: &Message| {
            let adapter = ObjectPath::from_static_str_unchecked("/org/bluez/hci0");
            let none = HashMap::<&str, zbus::zvariant::Value<'_>>::new();
            let all = HashMap::from([(adapter, HashMap::from([(MANAGER, none)]))]);
            match call.header().member().is_some_and(|name| name.as_str() == "GetManagedObjects") {
                true => crate::bus::tests::answer(call, &all),
                false => crate::bus::tests::nothing(call),
            }
        };
        crate::bus::tests::flooded(BLUEZ, signal, &body, answers, async |bus| {
            let control = Control::default();
            let (tells, told) = async_channel::unbounded();
            let runs = async {
                let _ = run(bus, bus, &control, &|_| {}, &|is| _ = tells.try_send(is)).await;
                None
            };
            assert_eq!(or(runs, async { told.recv().await.ok() }).await, Some(true));
        });
    }

    #[test]
    fn paused_phone_or_a_bud_out_never_grants_connect() {
        for activity in [0, 4] {
            for (flags, power) in [(0x20, 6), (0x60, 0x36), (0x64, 0x16), (0x64, 0x26), (0x24, 0x36)] {
                assert_eq!(pods(flags, power, 0, activity).busy, None);
            }
            assert_eq!(pods(0x64, 0x36, 0, activity).busy, Some(false));
        }
        for active in [5, 6, 7, 9] {
            assert_eq!(pods(0x64, 0x36, 0, active).busy, Some(true));
        }
    }

    #[test]
    fn disconnect_holds_through_a_changed_counter_and_wake_until_closed_and_reopened() {
        let mut cases = Lids::default();
        let now = Instant::now();
        let show = |lid| pods(0x64, 0x36, lid, 0);
        let first = cases.hear("pods", show(0), now).expect("open");
        cases.leave_alone("pods");
        assert!(!first.take());
        assert!(cases.hear("pods", show(1), now).is_none());
        assert!(cases.prepare_for_sleep(false, now));
        assert!(cases.hear("pods", pods(0x20, 6, 0, 0), now).is_none());
        assert!(cases.hear("pods", show(1), now).is_none());
        assert!(cases.hear("pods", show(9), now).is_none());
        let next = cases.hear("pods", show(2), now).expect("reopened");
        assert_ne!(first.serial, next.serial);
        assert!(next.take());
        assert!(!cases.hear("pods", show(2), now).expect("same opening").take());
    }

    #[test]
    fn a_timed_out_sighting_ends_the_hold_only_on_the_next_opening() {
        let now = Instant::now();
        let mut cases = Lids::default();
        let open = || pods(0x64, 0x36, 1, 0);
        let first = cases.hear("pods", open(), now).expect("open");
        cases.leave_alone("pods");
        assert!(cases.hear("pods", open(), now).is_none());
        let later = now + Duration::from_secs(9);
        cases.lost("pods");
        assert!(cases.hear("pods", pods(0x20, 6, 0, 4), later).is_none());
        let next = cases.hear("pods", open(), later).expect("opening after time out");
        assert_ne!(next.serial, first.serial);
        assert!(next.take());
        assert!(!cases.hear("pods", open(), later).expect("same opening").take());
    }

    #[test]
    fn fast_pair_requires_a_confirmed_pair_of_earbuds() {
        let charging = [0, 0x33, 0xd2, 0xcf, 60];
        for model in ["", "unknown", "b175_black", "b164_black", "b170_white"] {
            assert_eq!(fast_pair(&charging, model).expect("offer").busy, None);
        }
        let model = nothing::model(&[0xa7, 0xb2, 0x20]).expect("Buds Pro 2");
        assert_eq!(fast_pair(&charging, &model).expect("open").busy, Some(false));
        assert_eq!(fast_pair(&[0, 0x33, 0xd2, 79, 60], &model).expect("one out").busy, None);
    }

    #[test]
    fn fast_pair_cannot_clear_a_manual_disconnect_on_ambiguous_hide() {
        let mut cases = Lids::default();
        let now = Instant::now();
        let open = || fast_pair(&[0, 0x33, 0xd2, 0xcf, 60], "b172_orange").expect("open case");
        let out = fast_pair(&[0, 0x34, 82, 79, 60], "b172_orange").expect("undocked");
        assert_eq!(out.busy, None);
        assert_eq!(open().busy, Some(false));
        cases.hear("buds", open(), now);
        cases.leave_alone("buds");
        assert!(cases.hear("buds", out, now).is_none());
        assert!(cases.hear("buds", open(), now).is_none());
        let closed = fast_pair(&[0, 0x34, 0xd2, 0xcf, 60], "b172_orange").expect("closed case");
        assert!(cases.hear("buds", closed, now).is_none());
        assert!(cases.hear("buds", open(), now).is_some());
        assert!(fast_pair(&[0, 0x33, 100], "b172_orange").is_none());
    }

    #[test]
    fn already_out_offers_only_in_the_login_or_wake_window() {
        let mut cases = Lids::default();
        let login = Instant::now();
        let later = login + Duration::from_secs(600);
        let out = || pods(0x20, 6, 0, 4);
        let first = cases.hear("pods", out(), login).expect("offer");
        assert_eq!(first.busy, None);
        assert!(first.take());
        assert!(!cases.hear("pods", out(), later).expect("same").take());
        assert!(!cases.hear("other", out(), later).expect("late arrival").take());
        assert!(!cases.prepare_for_sleep(true, later));
        assert!(!cases.hear("pods", out(), later).expect("going to sleep").take());
        assert!(cases.prepare_for_sleep(false, later));
        assert!(cases.hear("pods", out(), later).expect("wake").take());
        assert!(!cases.hear("pods", out(), later).expect("same wake").take());
        assert!(!cases.hear("third", out(), later + Duration::from_secs(11)).expect("late").take());
    }
}
