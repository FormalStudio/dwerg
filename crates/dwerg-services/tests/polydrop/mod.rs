//! PolyDrop as the clients of it see it, on a bus of a test's own. It writes down what it is asked to do.
#![allow(
    dead_code,
    reason = "the tests of the services, of the Settings app and of the desktop each need a part of it"
)]
#![allow(clippy::unwrap_used, clippy::panic, reason = "a test ends at the first thing that is wrong")]

use std::{
    collections::{HashMap, VecDeque},
    fs,
    os::fd::OwnedFd,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use async_io::Timer;
use rustix::fs::{CWD, FileType, Mode, OFlags};
use zbus::{
    Connection, fdo, interface,
    object_server::SignalEmitter,
    zvariant::{OwnedValue, Value},
};

pub const NAME: &str = "io.github.v4sj4n.PolyDrop";
pub const PATH: &str = "/io/github/v4sj4n/PolyDrop";
const INTERFACE: &str = "io.github.v4sj4n.PolyDrop1";

pub type Props = HashMap<String, OwnedValue>;

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()
}

fn value<'a>(value: impl Into<Value<'a>>) -> OwnedValue {
    value.into().try_into().unwrap()
}

/// A file or more that PolyDrop has.
#[derive(Clone, Debug)]
pub struct File {
    pub id: &'static str,
    pub comes: bool,
    pub device: String,
    pub protocol: &'static str,
    pub files: Vec<String>,
    pub size: u64,
    pub done: u64,
    pub state: &'static str,
    pub code: Option<&'static str>,
    /// How long it is asked about.
    pub patience: u64,
    pub paths: Vec<String>,
}

impl File {
    /// A picture that waits for the user.
    pub fn new(id: &'static str) -> Self {
        Self {
            id,
            comes: true,
            device: "Phone".into(),
            protocol: "quickshare",
            files: vec!["Photo.jpg".into()],
            size: 1000,
            done: 0,
            state: "waiting",
            code: Some("4831"),
            patience: 30,
            paths: Vec::new(),
        }
    }

    fn props(&self) -> Props {
        let mut props = Props::from([
            ("id".into(), value(self.id)),
            ("direction".into(), value(if self.comes { "incoming" } else { "outgoing" })),
            ("device".into(), value(&*self.device)),
            ("protocol".into(), value(self.protocol)),
            ("files".into(), value(self.files.clone())),
            ("size".into(), value(self.size)),
            ("done".into(), value(self.done)),
            ("state".into(), value(self.state)),
        ]);
        if let Some(code) = self.code {
            props.insert("code".into(), value(code));
        }
        if self.state == "waiting" {
            props.insert("expires".into(), value(now() + self.patience));
        }
        if !self.paths.is_empty() {
            props.insert("paths".into(), value(self.paths.clone()));
        }
        props
    }
}

/// What it was asked, the first before the others.
type Asked = Arc<Mutex<VecDeque<String>>>;

/// What it has.
pub struct Mock {
    pub transfers: Vec<File>,
    pub visibility: HashMap<String, u64>,
    pub radio: String,
    pub is_on: [bool; 2],
    pub name: String,
    pub folder: String,
    /// What it says to whoever wants it visible.
    pub refuses: Option<&'static str>,
    /// The same of who hides it.
    pub stays: Option<&'static str>,
    /// The same of who cancels a file.
    pub runs_on: Option<&'static str>,
    /// It says that it cancels a file, and only tells the other device.
    pub is_slow: bool,
    /// A release that says it in another form.
    pub is_new: bool,
}

/// Where it is held.
#[derive(Default)]
struct Places {
    /// How many wait at each.
    held: HashMap<String, usize>,
    /// How many of those who have waited there are refused.
    refused: HashMap<String, usize>,
}

type Held = Arc<Mutex<Places>>;

/// It stops at a place until this is dropped.
pub struct Hold {
    held: Held,
    place: &'static str,
}

impl Hold {
    /// How many have come there.
    pub fn many(&self) -> usize {
        self.held.lock().unwrap().held[self.place]
    }

    /// Ends it with an error for each that waits there.
    pub fn refuses(self) {
        let many = self.many();
        self.held.lock().unwrap().refused.insert(self.place.into(), many);
    }

    /// Until so many have come there, one after the other.
    pub async fn has(&self, many: usize) {
        let begin = Instant::now();
        while self.many() < many {
            assert!(begin.elapsed() < Duration::from_secs(20), "nobody comes to {}", self.place);
            Timer::after(Duration::from_millis(2)).await;
        }
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        self.held.lock().unwrap().held.remove(self.place);
    }
}

/// Nothing in it needs it alone, so that a call is answered while another one is held.
struct Service {
    mock: Arc<Mutex<Mock>>,
    asked: Asked,
    held: Held,
}

impl Service {
    fn has<T>(&self, of: impl FnOnce(&mut Mock) -> T) -> T {
        of(&mut self.mock.lock().unwrap())
    }

    /// Writes down what it is asked, and waits where the test wants that.
    async fn is_asked(&self, what: String) -> fdo::Result<()> {
        self.asked.lock().unwrap().push_back(what.clone());
        self.passes(&what).await
    }

    async fn passes(&self, place: &str) -> fdo::Result<()> {
        let waits = self.held.lock().unwrap().held.get_mut(place).map(|many| *many += 1).is_some();
        while self.held.lock().unwrap().held.contains_key(place) {
            Timer::after(Duration::from_millis(2)).await;
        }
        let mut places = self.held.lock().unwrap();
        match places.refused.get_mut(place).filter(|many| waits && **many > 0) {
            Some(many) => {
                *many -= 1;
                Err(fdo::Error::Failed("It took too long.".into()))
            }
            None => Ok(()),
        }
    }

    async fn ends(&self, id: &str, state: &'static str, to: &SignalEmitter<'_>) -> fdo::Result<()> {
        let is_there = self.has(|mock| {
            let file = mock.transfers.iter_mut().find(|file| file.id == id);
            file.map(|file| file.state = state).is_some()
        });
        if !is_there {
            return Err(fdo::Error::Failed("There is no such transfer.".into()));
        }
        self.transfers_changed(to).await?;
        Ok(Self::transfer_finished(to, id, state, "", &[]).await?)
    }
}

fn refused(why: Option<&str>) -> fdo::Result<()> {
    why.map_or(Ok(()), |why| Err(fdo::Error::Failed(why.into())))
}

#[interface(name = "io.github.v4sj4n.PolyDrop1")]
impl Service {
    async fn set_visibility(
        &self,
        protocol: String,
        seconds: u32,
        #[zbus(signal_emitter)] to: SignalEmitter<'_>,
    ) -> fdo::Result<()> {
        self.is_asked(format!("visible {protocol} {seconds}")).await?;
        refused(self.has(|mock| if seconds > 0 { mock.refuses } else { mock.stays }))?;
        // It takes the radio away from a file of AirDrop that is on its way.
        let is_running = |file: &&File| file.protocol == "airdrop" && file.state == "transferring";
        let running: Vec<_> = self.has(|mock| mock.transfers.iter().filter(is_running).map(|file| file.id).collect());
        for id in running.into_iter().filter(|_| protocol == "airdrop" && seconds == 0) {
            self.ends(id, "cancelled", &to).await?;
        }
        let until = if seconds == 0 { 0 } else { now() + u64::from(seconds) };
        self.has(|mock| mock.visibility.insert(protocol, until));
        Ok(self.visibility_changed(&to).await?)
    }

    async fn accept_transfer(&self, id: &str, #[zbus(signal_emitter)] to: SignalEmitter<'_>) -> fdo::Result<()> {
        self.is_asked(format!("accept {id}")).await?;
        self.has(|mock| mock.transfers.iter_mut().find(|file| file.id == id).unwrap().state = "transferring");
        Ok(self.transfers_changed(&to).await?)
    }

    async fn reject_transfer(&self, id: &str, #[zbus(signal_emitter)] to: SignalEmitter<'_>) -> fdo::Result<()> {
        self.is_asked(format!("reject {id}")).await?;
        self.ends(id, "declined", &to).await
    }

    async fn cancel_transfer(&self, id: &str, #[zbus(signal_emitter)] to: SignalEmitter<'_>) -> fdo::Result<()> {
        self.is_asked(format!("cancel {id}")).await?;
        refused(self.has(|mock| mock.runs_on))?;
        if self.has(|mock| mock.is_slow) {
            return Ok(());
        }
        self.ends(id, "cancelled", &to).await
    }

    /// Whoever reads all of it waits here where "read" is held.
    #[zbus(property)]
    async fn capabilities(&self) -> HashMap<String, Props> {
        self.passes("read").await.unwrap();
        let (is_new, can) = self.has(|mock| (mock.is_new, mock.is_on[0]));
        if is_new {
            return HashMap::new();
        }
        let airdrop = [("available", value(false)), ("reason", value("There is no awdl0."))];
        let quick_share = [("available", value(true)), ("keeps_wifi", value(true))];
        let of = |all: [(&str, OwnedValue); 2]| all.map(|(key, value)| (key.to_owned(), value)).into();
        let airdrop = if can { [("available", value(true)), ("keeps_wifi", value(false))] } else { airdrop };
        [("airdrop".to_owned(), of(airdrop)), ("quickshare".to_owned(), of(quick_share))].into()
    }

    #[zbus(property)]
    fn transfers(&self) -> Vec<Props> {
        self.has(|mock| mock.transfers.iter().map(File::props).collect())
    }

    #[zbus(property)]
    fn visibility(&self) -> HashMap<String, u64> {
        self.has(|mock| mock.visibility.clone())
    }

    #[zbus(property)]
    fn airdrop_status(&self) -> String {
        self.has(|mock| mock.radio.clone())
    }

    #[zbus(property)]
    fn airdrop_enabled(&self) -> bool {
        self.has(|mock| mock.is_on[0])
    }

    #[zbus(property)]
    fn set_airdrop_enabled(&self, is_on: bool) {
        self.has(|mock| mock.is_on[0] = is_on);
    }

    #[zbus(property)]
    fn quick_share_enabled(&self) -> bool {
        self.has(|mock| mock.is_on[1])
    }

    #[zbus(property)]
    fn set_quick_share_enabled(&self, is_on: bool) {
        self.has(|mock| mock.is_on[1] = is_on);
    }

    #[zbus(property)]
    fn device_name(&self) -> String {
        self.has(|mock| mock.name.clone())
    }

    #[zbus(property)]
    fn set_device_name(&self, name: String) -> fdo::Result<()> {
        refused(name.is_empty().then_some("The name is empty."))?;
        self.has(|mock| mock.name = name);
        Ok(())
    }

    #[zbus(property)]
    fn download_dir(&self) -> String {
        self.has(|mock| mock.folder.clone())
    }

    #[zbus(property)]
    fn set_download_dir(&self, folder: String) -> fdo::Result<()> {
        refused((!folder.starts_with('/')).then_some("The folder is not there."))?;
        self.has(|mock| mock.folder = folder);
        Ok(())
    }

    #[zbus(signal)]
    pub async fn transfer_progress(
        to: &SignalEmitter<'_>,
        id: &str,
        done: u64,
        all: u64,
        speed: u64,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    pub async fn transfer_finished(
        to: &SignalEmitter<'_>,
        id: &str,
        state: &str,
        message: &str,
        paths: &[String],
    ) -> zbus::Result<()>;
}

pub struct PolyDrop {
    pub bus: Connection,
    mock: Arc<Mutex<Mock>>,
    asked: Asked,
    held: Held,
}

impl PolyDrop {
    /// It is there, and has no name yet.
    pub async fn new(bus: Connection) -> Self {
        let mock = Mock {
            transfers: Vec::new(),
            visibility: HashMap::new(),
            radio: String::new(),
            is_on: [true; 2],
            name: "Desk".into(),
            folder: "/home/user/Downloads".into(),
            refuses: None,
            stays: None,
            runs_on: None,
            is_slow: false,
            is_new: false,
        };
        let (mock, asked, held) = (Arc::new(Mutex::new(mock)), Asked::default(), Held::default());
        let service = Service { mock: mock.clone(), asked: asked.clone(), held: held.clone() };
        bus.object_server().at(PATH, service).await.unwrap();
        Self { bus, mock, asked, held }
    }

    pub async fn runs(&self) {
        self.bus.request_name(NAME).await.unwrap();
    }

    /// Stops whoever reads all of it ("read"), or a call by what [`Self::asked`] says of it.
    pub fn holds(&self, place: &'static str) -> Hold {
        assert!(self.held.lock().unwrap().held.insert(place.into(), 0).is_none());
        Hold { held: self.held.clone(), place }
    }

    /// Changes something without a word of it.
    pub fn changes<T>(&self, change: impl FnOnce(&mut Mock) -> T) -> T {
        change(&mut self.mock.lock().unwrap())
    }

    /// Changes something, and says all of it.
    pub async fn is(&self, change: impl FnOnce(&mut Mock)) {
        self.changes(change);
        let service = self.bus.object_server().interface::<_, Service>(PATH).await.unwrap();
        let (now, to) = (service.get().await, service.signal_emitter());
        now.transfers_changed(to).await.unwrap();
        now.visibility_changed(to).await.unwrap();
        now.airdrop_status_changed(to).await.unwrap();
    }

    pub async fn comes(&self, file: File) {
        self.is(|mock| mock.transfers.push(file)).await;
    }

    /// A file that is answered elsewhere before anybody has read what was said of it.
    pub async fn comes_and_is_taken(&self, file: File) {
        let said = HashMap::from([("Transfers", Value::from(vec![file.props()]))]);
        self.changes(|mock| mock.transfers.push(File { state: "transferring", ..file }));
        let none: [&str; 0] = [];
        let (interface, body) = ("org.freedesktop.DBus.Properties", (INTERFACE, said, &none[..]));
        self.bus.emit_signal(None::<&str>, PATH, interface, "PropertiesChanged", &body).await.unwrap();
    }

    /// So many of the 1000 bytes of a file are there.
    pub async fn progress(&self, id: &str, done: u64) {
        let to = SignalEmitter::new(&self.bus, PATH).unwrap();
        Service::transfer_progress(&to, id, done, 1000, 1).await.unwrap();
    }

    pub async fn ends(&self, id: &str, state: &'static str, message: &str, paths: &[String]) {
        self.is(|mock| {
            let file = mock.transfers.iter_mut().find(|file| file.id == id).unwrap();
            (file.state, file.paths) = (state, paths.to_vec());
        })
        .await;
        let to = SignalEmitter::new(&self.bus, PATH).unwrap();
        Service::transfer_finished(&to, id, state, message, paths).await.unwrap();
    }

    /// What it was asked to do.
    pub async fn asked(&self) -> String {
        let begin = Instant::now();
        loop {
            if let Some(what) = self.asked.lock().unwrap().pop_front() {
                return what;
            }
            assert!(begin.elapsed() < Duration::from_secs(20), "nobody asks for anything");
            Timer::after(Duration::from_millis(2)).await;
        }
    }

    /// Whether all was told of that it was asked to do.
    pub fn is_quiet(&self) -> bool {
        self.asked.lock().unwrap().is_empty()
    }

    /// The same of so many that come in any order.
    pub async fn all<const MANY: usize>(&self) -> [String; MANY] {
        let mut all = std::array::from_fn(|_| String::new());
        for what in &mut all {
            *what = self.asked().await;
        }
        all.sort();
        all
    }

    pub async fn is_hidden(&self) {
        assert_eq!(self.all().await, ["visible airdrop 0", "visible quickshare 0"]);
    }
}

/// A PolyDrop that a bus can start. Its process writes down that it was started, and ends with this.
pub struct Installed {
    started: PathBuf,
    _lives: OwnedFd,
}

impl Installed {
    pub fn is_started(&self) -> bool {
        self.started.exists()
    }
}

/// Lets the bus that is started after this find one.
pub fn installs(folder: &Path) -> Installed {
    let [services, started, lives] = ["dbus-1/services", "started", "lives"].map(|name| folder.join(name));
    fs::create_dir_all(&services).unwrap();
    rustix::fs::mknodat(CWD, &lives, FileType::Fifo, Mode::RUSR | Mode::WUSR, 0).unwrap();
    // The process reads from it until nobody can write there any more.
    let held = rustix::fs::open(&lives, OFlags::RDWR | OFlags::CLOEXEC, Mode::empty()).unwrap();
    let script = format!("exec <{} >{} 2>&1; exec cat", lives.display(), started.display());
    let service = format!("[D-BUS Service]\nName={NAME}\nExec=/bin/sh -c '{script}'\n");
    fs::write(services.join("polydrop.service"), service).unwrap();
    // SAFETY: nextest gives each test a process, and nothing in this one reads the environment yet.
    unsafe { std::env::set_var("XDG_DATA_HOME", folder) };
    Installed { started, _lives: held }
}
