//! Nothing and CMF battery frames from nothingctl's MIT protocol notes and captures.
use super::{Headset, Level};
use async_channel::Sender;
use async_io::{Async, Timer};
use futures_lite::{AsyncReadExt, AsyncWriteExt, future::or};
use std::{collections::HashMap, io, os::unix::net::UnixStream, sync::OnceLock, time::Duration};
use zbus::{
    Connection, Proxy,
    fdo::{self, DBusProxy},
    message::Header,
    zvariant::{ObjectPath, OwnedFd, OwnedObjectPath, Value},
};

pub(super) const CONTROL: &str = "aeac4a03-dff5-498f-843a-34487cf133eb";
const MODEL: &str = "df21fe2c-2515-4fdb-8886-f12c4d67927c";
const BATTERY: &[u8] = &[0x55, 0x60, 1, 7, 0xc0, 0, 0, 1, 0xac, 0xdf];

#[derive(serde::Deserialize)]
struct Product {
    set: String,
    #[serde(default)]
    fast_pair: Vec<String>,
    parts: HashMap<String, serde::de::IgnoredAny>,
}

fn catalog() -> &'static [Product] {
    static CATALOG: OnceLock<Vec<Product>> = OnceLock::new();
    CATALOG.get_or_init(|| {
        serde_json::from_str(include_str!("../../../../dev/earbuds-art/models.json")).unwrap_or_default()
    })
}

pub(super) fn model(id: &[u8]) -> Option<String> {
    let [a, b, c] = id else { return None };
    let id = format!("{a:02X}{b:02X}{c:02X}");
    catalog().iter().find(|it| it.fast_pair.contains(&id)).map(|it| it.set.clone())
}

pub(super) fn earbuds(model: &str) -> bool {
    catalog().iter().any(|product| {
        product.set == model
            && !product.fast_pair.is_empty()
            && product.parts.contains_key("left")
            && product.parts.contains_key("right")
    })
}

fn battery(set: &mut Headset, data: &[u8]) -> bool {
    let Some((&count, entries)) = data.split_first() else { return false };
    if entries.len() != 2 * usize::from(count) || count == 0 {
        return false;
    }
    let mut next = set.clone();
    for &[id, value] in entries.as_chunks::<2>().0 {
        let slot = match id {
            2 => &mut next.left,
            3 => &mut next.right,
            4 => &mut next.case,
            6 => &mut next.single,
            _ => return false,
        };
        let percent = value & 127;
        if percent > 100 {
            return false;
        }
        *slot = Some(Level { percent, charging: value & 128 != 0 });
    }
    *set = next;
    true
}

type Socket = Async<UnixStream>;

pub(super) async fn listen(stream: &mut Socket, mut set: Headset, report: &impl Fn(Headset)) -> io::Result<()> {
    stream.write_all(BATTERY).await?;
    loop {
        // Replies can omit their checksum. RFCOMM can split or join any two frames.
        let mut start = [0];
        while start[0] != 0x55 {
            stream.read_exact(&mut start).await?;
        }
        let mut header = [0; 7];
        stream.read_exact(&mut header).await?;
        if header[..2] != [0x60, 1] {
            continue;
        }
        let mut data = [0; 255];
        let payload = &mut data[..usize::from(header[4])];
        stream.read_exact(payload).await?;
        if matches!(&header[2..4], [7, 0x40] | [1, 0xe0]) && battery(&mut set, payload) {
            report(set.clone());
        }
    }
}

struct Profile {
    owner: String,
    path: String,
    socket: Sender<OwnedFd>,
}

#[zbus::interface(name = "org.bluez.Profile1")]
impl Profile {
    fn release(&self) {}
    fn request_disconnection(&self, _device: OwnedObjectPath) {}
    fn new_connection(
        &self,
        device: OwnedObjectPath,
        fd: OwnedFd,
        _properties: HashMap<String, zbus::zvariant::OwnedValue>,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<()> {
        if device.as_str() != self.path || !header.sender().is_some_and(|sender| sender.as_str() == self.owner) {
            return Err(fdo::Error::AccessDenied("Unexpected headset".into()));
        }
        self.socket.try_send(fd).map_err(|_| fdo::Error::Failed("Channel already open".into()))
    }
}

async fn channel(bus: &Connection, path: &str, uuid: &str) -> zbus::Result<Socket> {
    let owner = DBusProxy::new(bus).await?.get_name_owner("org.bluez".try_into()?).await?.to_string();
    let (socket, receive) = async_channel::bounded(1);
    let name = if uuid == MODEL { "/org/dwerg/Model" } else { "/org/dwerg/Charge" };
    bus.object_server().at(name, Profile { owner, path: path.into(), socket }).await?;
    let manager = Proxy::new(bus, "org.bluez", "/org/bluez", "org.bluez.ProfileManager1").await?;
    let opts = HashMap::from([("Role", Value::from("client")), ("AutoConnect", Value::from(false))]);
    manager.call::<_, _, ()>("RegisterProfile", &(ObjectPath::try_from(name)?, uuid, opts)).await?;
    let device = Proxy::new(bus, "org.bluez", path, "org.bluez.Device1").await?;
    device.call::<_, _, ()>("ConnectProfile", &(uuid,)).await?;
    let fd = receive.recv().await.map_err(|_| zbus::Error::Failure("No channel".into()))?;
    let file: std::os::fd::OwnedFd = fd.into();
    Ok(Async::new(UnixStream::from(file))?)
}

async fn identify(path: &str) -> Option<String> {
    let bus = Connection::system().await.ok()?;
    let mut socket = channel(&bus, path, MODEL).await.ok()?;
    loop {
        let mut header = [0; 4];
        socket.read_exact(&mut header).await.ok()?;
        let n = usize::from(u16::from_be_bytes([header[2], header[3]]));
        if n > 256 {
            return None;
        }
        let mut bytes = vec![0; n];
        socket.read_exact(&mut bytes).await.ok()?;
        if header[..2] == [3, 1] {
            return model(&bytes);
        }
    }
}

pub(super) async fn serve(path: &str, services: &[String], report: impl Fn(Headset)) {
    let ready = Timer::after(Duration::from_secs(2));
    let mut set = Headset { path: path.into(), ..Default::default() };
    report(set.clone());
    if services.iter().any(|id| id.eq_ignore_ascii_case(MODEL)) {
        let timeout = async {
            Timer::after(Duration::from_secs(2)).await;
            None
        };
        if let Some(model) = or(identify(path), timeout).await {
            set.model = model;
            report(set.clone());
        }
    }
    // A Headphone Pro can refuse its control channel for 40 s after A2DP connects.
    ready.await;
    let deadline = std::time::Instant::now() + Duration::from_secs(90);
    loop {
        let Ok(bus) = Connection::system().await else { return };
        match channel(&bus, path, CONTROL).await {
            Ok(mut socket) => {
                let _ = listen(&mut socket, set, &report).await;
                return;
            }
            Err(zbus::Error::MethodError(_, Some(reason), _))
                if reason.contains("br-connection-busy") && std::time::Instant::now() < deadline =>
            {
                Timer::after(Duration::from_secs(2)).await;
            }
            Err(_) => return,
        }
    }
}
