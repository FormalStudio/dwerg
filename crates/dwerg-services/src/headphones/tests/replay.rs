use super::*;
use crate::machine::{Known, bluetooth};
use async_io::Async;
use rustix::net::{self, AddressFamily, SendFlags, SocketFlags, SocketType};
use std::{
    collections::HashMap,
    io::{Read, Write},
    os::unix::net::UnixStream,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use zbus::{
    fdo::ObjectManager,
    zvariant::{ObjectPath, Value},
};

const ADAPTER: &str = "/org/bluez/hci0";
const DEVICE: &str = "/org/bluez/hci0/dev_01_02_03_04_05_06";

const PRIVATE: &str = "/org/bluez/hci0/dev_70_81_94_0D_FB_AA";

struct Advert;
#[zbus::interface(name = "org.bluez.Device1")]
impl Advert {
    #[zbus(property)]
    fn address(&self) -> &str {
        "70:81:94:0D:FB:AA"
    }
    #[zbus(property)]
    fn address_type(&self) -> &str {
        "random"
    }
    #[zbus(property)]
    fn paired(&self) -> bool {
        false
    }
    #[zbus(property)]
    fn manufacturer_data(&self) -> HashMap<u16, Value<'static>> {
        let mut bytes = vec![7u8, 25, 1, 0x14, 0x20, 0x64, 0xaa, 0x32, 0, 0, 4];
        bytes.resize(27, 0);
        HashMap::from([(76, Value::from(bytes))])
    }
}

struct Adapter;
#[zbus::interface(name = "org.bluez.Adapter1")]
impl Adapter {
    #[zbus(property)]
    fn powered(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn address(&self) -> &str {
        "00:02:03:04:05:06"
    }
}

struct Manager(Sender<OwnedObjectPath>);
#[zbus::interface(name = "org.bluez.AdvertisementMonitorManager1")]
impl Manager {
    fn register_monitor(&self, root: OwnedObjectPath) {
        self.0.try_send(root).unwrap();
    }
}

struct Refuses;
#[zbus::interface(name = "org.bluez.AdvertisementMonitorManager1")]
impl Refuses {
    fn register_monitor(&self, _root: OwnedObjectPath) -> zbus::fdo::Result<()> {
        Err(zbus::fdo::Error::Failed("monitor unavailable".into()))
    }
}

#[test]
fn a_missing_or_refused_monitor_is_unavailable() {
    private_bus(async |address| {
        let server = Builder::address(address)
            .unwrap()
            .name("org.bluez")
            .unwrap()
            .serve_at("/", ObjectManager)
            .unwrap()
            .serve_at(ADAPTER, Adapter)
            .unwrap()
            .build()
            .await
            .unwrap();
        for refused in [false, true] {
            if refused {
                server.object_server().at(ADAPTER, Refuses).await.unwrap();
            }
            let bus = Builder::address(address).unwrap().build().await.unwrap();
            let control = Control::default();
            let (tx, rx) = async_channel::unbounded();
            or(
                async {
                    nearby::run(&bus, &bus, &control, &|_| {}, &|active| tx.try_send(active).unwrap()).await.unwrap();
                    panic!("monitor stopped")
                },
                async {
                    assert!(!rx.recv().await.unwrap());
                },
            )
            .await;
        }
    });
}

struct Device {
    cmf: bool,
    calls: Sender<()>,
}
#[zbus::interface(name = "org.bluez.Device1")]
impl Device {
    #[zbus(property)]
    fn address(&self) -> &str {
        "01:02:03:04:05:06"
    }
    #[zbus(property)]
    fn adapter(&self) -> ObjectPath<'static> {
        ObjectPath::try_from(ADAPTER).unwrap()
    }
    #[zbus(property)]
    fn paired(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn trusted(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn icon(&self) -> &str {
        "audio-headphones"
    }
    #[zbus(property, name = "UUIDs")]
    fn uuids(&self) -> Vec<String> {
        vec![nothing::CONTROL.into()]
    }
    #[zbus(property)]
    fn modalias(&self) -> &str {
        if self.cmf { "" } else { "bluetooth:v004Cp2014" }
    }
    #[zbus(property)]
    fn service_data(&self) -> HashMap<String, Value<'static>> {
        HashMap::from([("0000fe2c-0000-1000-8000-00805f9b34fb".into(), Value::from(vec![0u8, 0x33, 0xd2, 0xcf, 60]))])
    }
    fn connect(&self) {
        self.calls.try_send(()).unwrap();
    }
}

async fn airpods_reading(keys: &identity::Keys) -> Headset {
    let (host, pods) = net::socketpair(AddressFamily::UNIX, SocketType::SEQPACKET, SocketFlags::CLOEXEC, None).unwrap();
    let mut response = vec![4, 0, 4, 0, 0x31, 0, 2, 1, 0, 16, 0];
    response.extend(0xec0234a357c8ad05341010a60a397d9bu128.to_le_bytes());
    response.extend([4, 0, 16, 0]);
    response.extend([0; 16]);
    for frame in [
        &[1, 0, 4, 0][..],
        &[4, 0, 4, 0, 43, 0],
        &response,
        &[4, 0, 4, 0, 4, 0, 3, 2, 1, 100, 2, 1, 4, 1, 99, 1, 1, 8, 1, 17, 2, 1],
    ] {
        net::send(&pods, frame, SendFlags::NOSIGNAL).unwrap();
    }
    let mut stream = airpods::Channel::start(Async::new(host).unwrap()).await.unwrap();
    stream.request_identity("01:02:03:04:05:06", keys).await.unwrap();
    let mut packet = [0; 32];
    for _ in 0..4 {
        net::recv(&pods, &mut packet[..], net::RecvFlags::DONTWAIT).unwrap();
    }
    assert_eq!(&packet[..8], &[4, 0, 4, 0, 0x30, 0, 5, 0]);
    let mut state = airpods::State::default();
    let pro = airpods::model("v004cp2014").unwrap();
    stream.receive(pro, &mut state).await.unwrap();
    Headset {
        path: DEVICE.into(),
        model: pro.art.into(),
        left: state.left,
        right: state.right,
        case: state.case,
        ..Default::default()
    }
}

type Secret = (OwnedObjectPath, Vec<u8>, Vec<u8>, String);

#[derive(Default)]
struct Store(Arc<AtomicBool>);
#[zbus::interface(name = "org.freedesktop.Secret.Service")]
impl Store {
    fn open_session(&self, _algorithm: &str, _input: Value<'_>) -> (Value<'static>, ObjectPath<'static>) {
        (Value::from(""), ObjectPath::try_from("/session").unwrap())
    }

    fn search_items(
        &self,
        attributes: HashMap<String, String>,
    ) -> (Vec<ObjectPath<'static>>, Vec<ObjectPath<'static>>) {
        let found = attributes["address"] == "01:02:03:04:05:06";
        let items = if found { vec![ObjectPath::try_from("/identity").unwrap()] } else { Vec::new() };
        if self.0.load(Ordering::SeqCst) { (Vec::new(), items) } else { (items, Vec::new()) }
    }
}

struct WriteKey {
    saved: Sender<Vec<u8>>,
    locked: Arc<AtomicBool>,
    address: &'static str,
}
#[zbus::interface(name = "org.freedesktop.Secret.Collection")]
impl WriteKey {
    fn create_item(
        &self,
        properties: HashMap<String, zbus::zvariant::OwnedValue>,
        secret: Secret,
        replace: bool,
    ) -> zbus::fdo::Result<(ObjectPath<'static>, ObjectPath<'static>)> {
        let attributes: HashMap<String, String> =
            properties["org.freedesktop.Secret.Item.Attributes"].try_clone().unwrap().try_into().unwrap();
        assert_eq!(attributes["address"], self.address);
        assert!(replace);
        if self.locked.load(Ordering::SeqCst) {
            self.saved.try_send(Vec::new()).unwrap();
            return Err(zbus::fdo::Error::Failed("locked".into()));
        }
        self.saved.try_send(secret.2).unwrap();
        Ok((ObjectPath::try_from("/identity").unwrap(), ObjectPath::try_from("/").unwrap()))
    }
}

struct ReadKey(Vec<u8>);
#[zbus::interface(name = "org.freedesktop.Secret.Item")]
impl ReadKey {
    fn get_secret(&self, session: OwnedObjectPath) -> (Secret,) {
        ((session, vec![], self.0.clone(), "text/plain".into()),)
    }
}

struct Session;
#[zbus::interface(name = "org.freedesktop.Secret.Session")]
impl Session {
    fn close(&self) {}
}

#[test]
fn the_next_session_resolves_only_the_paired_headset_from_the_keyring() {
    private_bus(async |address| {
        let (write, saved) = async_channel::bounded(1);
        let service = Builder::address(address)
            .unwrap()
            .name("org.freedesktop.secrets")
            .unwrap()
            .serve_at("/org/freedesktop/secrets", Store::default())
            .unwrap()
            .serve_at(
                "/org/freedesktop/secrets/aliases/default",
                WriteKey { saved: write, locked: Arc::default(), address: "01:02:03:04:05:06" },
            )
            .unwrap()
            .serve_at("/session", Session)
            .unwrap()
            .build()
            .await
            .unwrap();
        let bus = Builder::address(address).unwrap().build().await.unwrap();
        let first = identity::Keys::default();
        let _ = airpods_reading(&first).await;
        or(first.persist(&bus), async {
            let encoded = saved.recv().await.unwrap();
            service.object_server().at("/identity", ReadKey(encoded)).await.unwrap();
            let next = identity::Keys::default();
            let devices = HashMap::from([(DEVICE.into(), "01:02:03:04:05:06".into())]);
            let private = "70:81:94:0D:FB:AA";
            next.load(&bus, "01:02:03:04:05:07").await;
            assert!(next.resolve(private, &devices).is_none());
            next.load(&bus, "01:02:03:04:05:06").await;
            assert_eq!(next.resolve(private, &devices), Some(DEVICE));
            assert!(next.resolve(private, &HashMap::new()).is_none());
        })
        .await;
    });
}

#[test]
fn unlock_retries_a_locked_lookup_and_a_failed_save_without_another_connection() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    private_bus(async |address| {
        let (write, saved) = async_channel::unbounded();
        let locked = Arc::new(AtomicBool::new(true));
        let previous = STANDARD.encode(0xec0234a357c8ad05341010a60a397d9bu128.to_be_bytes());
        let service = Builder::address(address)
            .unwrap()
            .name("org.freedesktop.secrets")
            .unwrap()
            .serve_at("/org/freedesktop/secrets", Store(locked.clone()))
            .unwrap()
            .serve_at(
                "/org/freedesktop/secrets/aliases/default",
                WriteKey { saved: write, locked: locked.clone(), address: "01:02:03:04:05:07" },
            )
            .unwrap()
            .serve_at("/identity", ReadKey(previous.into_bytes()))
            .unwrap()
            .serve_at("/session", Session)
            .unwrap()
            .build()
            .await
            .unwrap();
        let bus = Builder::address(address).unwrap().build().await.unwrap();
        let mut response = vec![4, 0, 4, 0, 0x31, 0, 1, 1, 0, 16, 0];
        response.extend([7; 16]);
        for signal in [true, false] {
            locked.store(true, Ordering::SeqCst);
            let keys = identity::Keys::default();
            keys.load(&bus, "01:02:03:04:05:06").await;
            let devices = HashMap::from([(DEVICE.into(), "01:02:03:04:05:06".into())]);
            let private = "70:81:94:0D:FB:AA";
            assert!(keys.resolve(private, &devices).is_none());
            keys.receive("01:02:03:04:05:07", &response);
            keys.changed().await;
            or(keys.persist(&bus), async {
                assert!(saved.recv().await.unwrap().is_empty());
                locked.store(false, Ordering::SeqCst);
                if signal {
                    service
                        .emit_signal(
                            None::<&str>,
                            "/org/freedesktop/secrets/collection/login",
                            "org.freedesktop.DBus.Properties",
                            "PropertiesChanged",
                            &(
                                "org.freedesktop.Secret.Collection",
                                HashMap::from([("Locked", Value::from(false))]),
                                Vec::<String>::new(),
                            ),
                        )
                        .await
                        .unwrap();
                } else {
                    keys.receive("01:02:03:04:05:07", &response);
                }
                keys.changed().await;
                assert_eq!(keys.resolve(private, &devices), Some(DEVICE));
                assert_eq!(saved.recv().await.unwrap(), STANDARD.encode([7; 16]).into_bytes());
            })
            .await;
        }
    });
}

async fn cmf_reading() -> Headset {
    let (host, mut buds) = UnixStream::pair().unwrap();
    buds.write_all(&[0x55, 0x60, 1, 7, 0x40, 3, 0, 1, 1, 6, 0x8d]).unwrap();
    buds.shutdown(std::net::Shutdown::Write).unwrap();
    let set =
        Headset { path: DEVICE.into(), model: nothing::model(&[0x1e, 0xfb, 0x39]).unwrap(), ..Default::default() };
    let seen = RefCell::new(None);
    let mut host = Async::new(host).unwrap();
    let result = nothing::listen(&mut host, set, &|set| {
        seen.replace(Some(set));
    })
    .await;
    assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::UnexpectedEof);
    let mut request = [0; 10];
    buds.read_exact(&mut request).unwrap();
    assert_eq!(request, [0x55, 0x60, 1, 7, 0xc0, 0, 0, 1, 0xac, 0xdf]);
    seen.into_inner().unwrap()
}

fn replay(cmf: bool) {
    private_bus(async |address| {
        let (calls, connected) = async_channel::bounded(1);
        let (registered, monitor) = async_channel::bounded(1);
        let server = Builder::address(address)
            .unwrap()
            .name("org.bluez")
            .unwrap()
            .serve_at("/", ObjectManager)
            .unwrap()
            .serve_at(ADAPTER, Adapter)
            .unwrap()
            .serve_at(ADAPTER, Manager(registered))
            .unwrap()
            .serve_at(DEVICE, Device { cmf, calls })
            .unwrap()
            .build()
            .await
            .unwrap();
        let bus = Builder::address(address).unwrap().build().await.unwrap();
        let (tx, rx) = async_channel::unbounded();
        let control = Control::default();
        if cmf {
            let model = cmf_reading().await.model;
            control.models.borrow_mut().insert(DEVICE.into(), model);
        } else {
            let _ = airpods_reading(&control.keys).await;
            server.object_server().at(PRIVATE, Advert).await.unwrap();
        }
        let (status, available) = async_channel::unbounded();
        let report = |items| tx.try_send(items).unwrap();
        let (send, radio) = async_channel::bounded(1);
        let (tell, states) = async_channel::unbounded();
        let watch = async {
            or(
                async {
                    nearby::run(&bus, &bus, &control, &report, &|active| status.try_send(active).unwrap())
                        .await
                        .unwrap()
                },
                async {
                    bluetooth::follow(&bus, |c| send.try_send(c).unwrap(), |b| tell.try_send(b).unwrap())
                        .await
                        .unwrap();
                },
            )
            .await;
            panic!("lost BlueZ")
        };
        let check = async {
            let client = radio.recv().await.unwrap();
            let root = monitor.recv().await.unwrap();
            let proxy = Proxy::new(
                &server,
                bus.unique_name().unwrap().as_str(),
                format!("{root}/Cases"),
                "org.bluez.AdvertisementMonitor1",
            )
            .await
            .unwrap();
            assert!(available.recv().await.unwrap());
            assert_eq!(proxy.get_property::<u16>("RSSILowTimeout").await.unwrap(), 8);
            assert_eq!(proxy.get_property::<i16>("RSSIHighThreshold").await.unwrap(), -77);
            let advert = ObjectPath::try_from(if cmf { DEVICE } else { PRIVATE }).unwrap();
            proxy.call::<_, _, ()>("DeviceFound", &(&advert,)).await.unwrap();
            let mut known = Known {
                bluetooth: states.recv().await.unwrap(),
                nearby: rx.recv().await.unwrap(),
                ..Default::default()
            };
            let mut events = Events::default();
            let mut hear = |known: &Known| {
                let mut changes = vec![];
                events.hear(known, true, |_, event, set| {
                    if event != Event::Reading {
                        changes.push((event, set))
                    }
                });
                changes
            };
            let first = hear(&known);
            assert_eq!(first.len(), 1);
            assert_eq!(first[0].0, if cmf { Event::Offer } else { Event::Connect });
            if cmf {
                assert_eq!(first[0].1.model, "b175_black");
                assert!(connected.is_empty());
            }
            assert_eq!(first[0].1.left.unwrap().percent, if cmf { 82 } else { 100 });
            client.connect(&known.bluetooth.devices[0], true).await.unwrap();
            connected.recv().await.unwrap();
            assert!(hear(&known).is_empty());
            proxy.call::<_, _, ()>("DeviceLost", &(&advert,)).await.unwrap();
            assert!(rx.recv().await.unwrap().is_empty());
            proxy.call::<_, _, ()>("DeviceFound", &(&advert,)).await.unwrap();
            known.nearby = rx.recv().await.unwrap();
            assert!(hear(&known).is_empty());
            assert!(!known.nearby[0].take());
            known.headphones = vec![if cmf { cmf_reading().await } else { airpods_reading(&control.keys).await }];
            known.bluetooth.devices[0].connected = true;
            let up = hear(&known);
            assert_eq!(up.len(), 1);
            assert_eq!(up[0].0, Event::Connected);
            let set = &up[0].1;
            if cmf {
                assert_eq!(set.model, "b175_black");
                assert_eq!(set.single, Some(Level { percent: 13, charging: true }));
            } else {
                assert_eq!(set.left.unwrap().percent, 99);
                assert_eq!(set.right.unwrap().percent, 100);
                assert_eq!(set.case.unwrap().percent, 17);
            }
            assert!(hear(&known).is_empty());
            assert!(connected.is_empty());
            if !cmf {
                known.bluetooth.devices[0].connected = false;
                assert_eq!(hear(&known)[0].0, Event::Disconnected);
                let mut bytes = vec![7u8, 25, 1, 0x14, 0x20, 0x60, 0xaa, 0x12, 1, 0, 4];
                bytes.resize(27, 0);
                let data = HashMap::from([(76u16, Value::from(bytes))]);
                let changed = HashMap::from([("ManufacturerData", Value::from(data))]);
                server
                    .emit_signal(
                        None::<&str>,
                        PRIVATE,
                        "org.freedesktop.DBus.Properties",
                        "PropertiesChanged",
                        &("org.bluez.Device1", changed, Vec::<String>::new()),
                    )
                    .await
                    .unwrap();
                known.nearby = rx.recv().await.unwrap();
                assert_eq!(hear(&known)[0].0, Event::Offer);
                assert!(connected.is_empty());
                server.object_server().remove::<Advert, _>(PRIVATE).await.unwrap();
                assert!(rx.recv().await.unwrap().is_empty());
                server.object_server().at(PRIVATE, Advert).await.unwrap();
                proxy.call::<_, _, ()>("DeviceFound", &(&advert,)).await.unwrap();
                assert_eq!(rx.recv().await.unwrap().len(), 1);
            }
            if !cmf {
                control.leave_alone(DEVICE);
                proxy.call::<_, _, ()>("DeviceLost", &(&advert,)).await.unwrap();
                assert!(rx.recv().await.unwrap().is_empty());
                proxy.call::<_, _, ()>("DeviceFound", &(&advert,)).await.unwrap();
                known.nearby = rx.recv().await.unwrap();
                assert_eq!(hear(&known)[0].0, Event::Connect);
            }
            server.object_server().remove::<Manager, _>(ADAPTER).await.unwrap();
            assert!(!available.recv().await.unwrap());
            assert!(rx.recv().await.unwrap().is_empty());
        };
        or(check, watch).await;
    });
}

#[test]
fn airpods_pro_2() {
    replay(false);
}

#[test]
fn cmf_headphone_pro() {
    replay(true);
}
