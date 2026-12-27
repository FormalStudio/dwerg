//! Settings follows the desktop that holds the accessory channels. A signal carries no
//! device data: a late one during session handover always reads from the current owner.
use super::{Command, Control, Headset, Noise, Setting, claim};
use async_channel::{Receiver, Sender, bounded};
use futures_lite::{StreamExt, future::or};
use zbus::{Connection, Proxy, fdo, proxy::CacheProperties};

pub(super) const NAME: &str = "org.dwerg.Headphones";
const PATH: &str = "/org/dwerg/Headphones";

enum Request {
    Snapshot(Sender<String>),
    Write(String, Command, Sender<bool>),
    Retry,
}

struct Interface(Sender<Request>);

impl Interface {
    async fn write(&self, path: &str, command: Command) -> fdo::Result<bool> {
        let (tx, rx) = bounded(1);
        self.0.try_send(Request::Write(path.to_owned(), command, tx)).map_err(|_| unavailable())?;
        rx.recv().await.map_err(|_| unavailable())
    }
}

#[zbus::interface(name = "org.dwerg.Headphones")]
impl Interface {
    async fn snapshot(&self) -> fdo::Result<String> {
        let (tx, rx) = bounded(1);
        self.0.try_send(Request::Snapshot(tx)).map_err(|_| unavailable())?;
        rx.recv().await.map_err(|_| unavailable())
    }

    async fn set_noise(&self, path: &str, mode: u8) -> fdo::Result<bool> {
        let Some(mode) = Noise::from_code(mode) else { return Ok(false) };
        self.write(path, Command::Noise(mode)).await
    }

    async fn configure(&self, path: &str, data: &str) -> fdo::Result<bool> {
        let Ok(value) = serde_json::from_str(data) else { return Ok(false) };
        self.write(path, Command::Setting(value)).await
    }

    fn retry(&self) -> fdo::Result<()> {
        self.0.try_send(Request::Retry).map_err(|_| unavailable())
    }

    #[zbus(signal)]
    async fn changed(emitter: &zbus::object_server::SignalEmitter<'_>) -> zbus::Result<()>;
}

fn unavailable() -> fdo::Error {
    fdo::Error::Failed("The headphone controls are unavailable".into())
}

pub(super) struct Server(Receiver<Request>);

impl Drop for Server {
    fn drop(&mut self) {
        // Waiting methods keep the connection alive. Release their reply senders on
        // deactivation, even when the requests never reached the control loop.
        self.0.close();
        while self.0.try_recv().is_ok() {}
    }
}

impl Server {
    pub(super) async fn start(owner: &Connection) -> zbus::Result<Self> {
        let (tx, rx) = bounded(16);
        let server = Self(rx);
        owner.object_server().at(PATH, Interface(tx)).await?;
        claim(owner).await?;
        Ok(server)
    }

    pub(super) async fn serve(&self, owner: &Connection, control: &Control, changes: Receiver<Vec<Headset>>) {
        let Ok(emitter) = zbus::object_server::SignalEmitter::new(owner, PATH) else { return };
        let mut current = Vec::new();
        loop {
            let update = async { changes.recv().await.ok().map(Ok) };
            let request = async { self.0.recv().await.ok().map(Err) };
            match or(update, request).await {
                Some(Ok(items)) => {
                    if items != current {
                        current = items;
                        let _ = Interface::changed(&emitter).await;
                    }
                }
                Some(Err(Request::Snapshot(reply))) => {
                    if let Ok(data) = serde_json::to_string(&current) {
                        let _ = reply.try_send(data);
                    }
                }
                Some(Err(Request::Write(path, command, reply))) => {
                    let available = current.iter().any(|device| {
                        device.path == path
                            && match command {
                                Command::Noise(mode) => {
                                    device.mode.is_some() && device.worn != Some(false) && device.modes.contains(&mode)
                                }
                                Command::Setting(setting) => device.advanced.accepts(setting),
                            }
                    });
                    let _ = reply.try_send(available && control.set(&path, command));
                }
                Some(Err(Request::Retry)) => control.retry(),
                None => return,
            }
        }
    }
}

async fn proxy(bus: &Connection) -> zbus::Result<Proxy<'_>> {
    zbus::proxy::Builder::new(bus)
        .destination(NAME)?
        .path(PATH)?
        .interface(NAME)?
        .cache_properties(CacheProperties::No)
        .build()
        .await
}

pub(crate) async fn follow(bus: &Connection, tell: impl Fn(Vec<Headset>)) -> zbus::Result<()> {
    let source = proxy(bus).await?;
    let mut owners = source.receive_owner_changed().await?;
    let mut changes = source.receive_signal("Changed").await?;
    loop {
        let snapshot: zbus::Result<String> = source.call("Snapshot", &()).await;
        tell(snapshot.ok().and_then(|json| serde_json::from_str(&json).ok()).unwrap_or_default());
        let owner = async { owners.next().await.map(|_| ()) };
        let changed = async { changes.next().await.map(|_| ()) };
        if or(owner, changed).await.is_none() {
            return Ok(());
        }
    }
}

pub(crate) async fn set(bus: &Connection, path: &str, mode: Noise) -> zbus::Result<bool> {
    proxy(bus).await?.call("SetNoise", &(path, mode as u8)).await
}

pub(crate) async fn configure(bus: &Connection, path: &str, setting: Setting) -> zbus::Result<bool> {
    let data = serde_json::to_string(&setting).map_err(|_| zbus::Error::Failure("Invalid setting".into()))?;
    proxy(bus).await?.call("Configure", &(path, data)).await
}

pub(crate) async fn retry(bus: &Connection) -> zbus::Result<()> {
    proxy(bus).await?.call("Retry", &()).await
}

#[test]
fn a_session_switch_releases_an_unanswered_snapshot() {
    let (tx, rx) = bounded(1);
    let server = Server(rx);
    let (reply, answer) = bounded(1);
    assert!(tx.try_send(Request::Snapshot(reply)).is_ok());
    drop(server);
    assert!(answer.is_closed());
}
