//! The reader of fingerprints, as fprintd has it. One thread talks to fprintd. While an administrator is asked, it hears
//! orders still, but some versions of fprintd answer nothing until then.

use std::thread;

use async_channel::{Receiver, Sender};
use zbus::{
    Connection,
    export::ordered_stream::{OrderedStreamExt, join},
    fdo,
    names::UniqueName,
    proxy,
    zvariant::{OwnedObjectPath, Value},
};

use crate::News;

const FPRINTD: &str = "net.reactivated.Fprint";

#[proxy(
    interface = "net.reactivated.Fprint.Manager",
    default_service = "net.reactivated.Fprint",
    default_path = "/net/reactivated/Fprint/Manager",
    gen_blocking = false
)]
trait Manager {
    fn get_default_device(&self) -> zbus::Result<OwnedObjectPath>;
}

/// An empty name of an account is that of whoever asks.
#[proxy(interface = "net.reactivated.Fprint.Device", default_service = "net.reactivated.Fprint", gen_blocking = false)]
trait Device {
    fn list_enrolled_fingers(&self, account: &str) -> zbus::Result<Vec<String>>;

    /// Nothing below works before this.
    fn claim(&self, account: &str) -> zbus::Result<()>;

    fn release(&self) -> zbus::Result<()>;

    #[zbus(allow_interactive_auth)]
    fn enroll_start(&self, finger: &str) -> zbus::Result<()>;

    /// Also after the last word of [`Self::enroll_status`].
    fn enroll_stop(&self) -> zbus::Result<()>;

    #[zbus(allow_interactive_auth)]
    fn delete_enrolled_finger(&self, finger: &str) -> zbus::Result<()>;

    #[zbus(signal)]
    fn enroll_status(&self, result: &str, done: bool) -> zbus::Result<()>;

    #[zbus(property, name = "name")]
    fn name(&self) -> zbus::Result<String>;

    #[zbus(property, name = "scan-type")]
    fn scan_type(&self) -> zbus::Result<String>;

    /// Known while the reader is claimed.
    #[zbus(property, name = "num-enroll-stages")]
    fn stages(&self) -> zbus::Result<i32>;
}

/// The reader, and the fingers of this account in it by fprintd's names.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reader {
    /// Whether it is Apple's.
    pub is_touch_id: bool,
    /// Whether a finger is drawn over it.
    pub is_swiped: bool,
    /// The fingers that are saved.
    pub fingers: Vec<String>,
}

/// What a reader says while a finger is added.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// It waits for the finger, so many times if it knows that.
    Begins(Option<u32>),
    /// A finger is on it, or no longer.
    Touched(bool),
    /// It has seen a part of the finger.
    Seen,
    /// It has seen nothing it can use, and what helps.
    Missed(Hint),
    /// Nothing more comes.
    Ended(End),
}

/// What helps when a touch was no good.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(missing_docs, reason = "each is what it says")]
pub enum Hint {
    Again,
    Center,
    Slower,
    Lift,
}

/// How adding a finger ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// It is saved.
    Added,
    /// It was before.
    Duplicate,
    /// There is no room for it.
    Full,
    /// Nobody gave the password for it.
    Refused,
    /// Something else has the reader.
    InUse,
    /// The reader is gone.
    Gone,
    /// It did not work for no reason that is known.
    Failed,
}

/// Something for the thread.
#[derive(Debug)]
pub(crate) enum Order {
    /// Look for the reader and its fingers.
    Look,
    /// Add a finger. What is said of it has this number.
    Add(u64, String),
    /// Add it no longer.
    Stop,
    /// Remove a finger.
    Remove(String),
}

enum Heard {
    Order(Order),
    Said { number: u64, step: Step },
}

/// Gives orders to the thread, which ends with the last of these.
#[derive(Debug)]
pub(crate) struct Orders(Sender<Order>);

impl Orders {
    pub(crate) fn send(&self, order: Order) {
        self.0.send_blocking(order).ok();
    }
}

/// Tells of the reader from now on, first whether there is one.
pub(crate) fn follow(news: Sender<News>) -> Orders {
    let (orders, asked) = async_channel::unbounded();
    let run = move || {
        if let Err(error) = async_io::block_on(work(&asked, &news)) {
            tracing::warn!("no reader of fingerprints can be used: {error}");
            news.send_blocking(News::Reader(None)).ok();
        }
    };
    if let Err(error) = thread::Builder::new().name("fingerprints".into()).spawn(run) {
        tracing::error!("no reader of fingerprints can be used: {error}");
    }
    orders.send_blocking(Order::Look).ok();
    Orders(orders)
}

/// A finger that is being added. Without it nothing is heard of the reader.
struct Adding {
    number: u64,
    device: DeviceProxy<'static>,
    _tasks: [zbus::Task<()>; 2],
}

impl Adding {
    async fn end(self) {
        // One of these fails where the reader has ended it by itself.
        self.device.enroll_stop().await.ok();
        self.device.release().await.ok();
    }
}

async fn work(orders: &Receiver<Order>, news: &Sender<News>) -> zbus::Result<()> {
    let bus = Connection::system().await?;
    let (to, heard) = async_channel::unbounded();
    let (from, all) = (orders.clone(), to.clone());
    let passes = async move {
        while let Ok(order) = from.recv().await {
            all.send(Some(Heard::Order(order))).await.ok();
        }
        all.send(None).await.ok();
    };
    let _passes = bus.executor().spawn(passes, "orders");
    let mut adding: Option<Adding> = None;
    while let Ok(Some(next)) = heard.recv().await {
        match next {
            Heard::Order(Order::Look) => look(&bus, news).await,
            Heard::Order(Order::Add(number, finger)) => {
                if let Some(before) = adding.take() {
                    before.end().await;
                }
                match add(&bus, number, finger, &to).await {
                    Ok(new) => adding = Some(new),
                    Err(error) => {
                        look(&bus, news).await;
                        news.send(News::Adding(number, Step::Ended(why(&error)))).await.ok();
                    }
                }
            }
            Heard::Order(Order::Stop) => {
                if let Some(adding) = adding.take() {
                    adding.end().await;
                    // The last touch can have come just before.
                    look(&bus, news).await;
                }
            }
            Heard::Order(Order::Remove(finger)) => {
                let error = remove(&bus, &finger).await.err().map(|error| why(&error));
                look(&bus, news).await;
                news.send(News::Removed(finger, error)).await.ok();
            }
            Heard::Said { number, step } => {
                let Some(now) = adding.take_if(|adding| adding.number == number) else { continue };
                if matches!(step, Step::Ended(_)) {
                    now.end().await;
                    look(&bus, news).await;
                } else {
                    adding = Some(now);
                }
                news.send(News::Adding(number, step)).await.ok();
            }
        }
    }
    if let Some(adding) = adding {
        adding.end().await;
    }
    Ok(())
}

async fn device(bus: &Connection) -> zbus::Result<DeviceProxy<'static>> {
    let path = ManagerProxy::new(bus).await?.get_default_device().await?;
    DeviceProxy::builder(bus).path(path)?.cache_properties(zbus::proxy::CacheProperties::No).build().await
}

async fn look(bus: &Connection, news: &Sender<News>) {
    let reader = async {
        let device = device(bus).await?;
        let fingers = match device.list_enrolled_fingers("").await {
            Err(error) if is(&error, "NoEnrolledPrints") => Vec::new(),
            fingers => fingers?,
        };
        let is_touch_id = dwerg_settings::is_touch_id(&device.name().await?);
        zbus::Result::Ok(Reader { is_touch_id, is_swiped: device.scan_type().await? == "swipe", fingers })
    };
    let reader = reader.await.inspect_err(|error| tracing::debug!("there is no reader of fingerprints: {error}"));
    news.send(News::Reader(reader.ok())).await.ok();
}

/// What becomes of adding a finger when fprintd leaves the bus. Another one in its place knows nothing of the claim.
fn replaced(new: Option<UniqueName<'_>>) -> Option<Step> {
    Some(Step::Ended(if new.is_none() { End::Gone } else { End::Failed }))
}

/// Claims the reader and has it add a finger. What becomes of that is heard, for the user can be asked for a password first.
async fn add(bus: &Connection, number: u64, finger: String, to: &Sender<Option<Heard>>) -> zbus::Result<Adding> {
    let device = device(bus).await?;
    device.claim("").await?;
    let begun = async {
        let touches =
            device.stages().await.ok().and_then(|touches| touches.try_into().ok()).filter(|touches| *touches > 0);
        let said = device.receive_enroll_status().await?.map(|result| {
            let result = result.args().ok()?;
            Some(step(result.result, result.done))
        });
        let at = device.inner().path().to_owned();
        let of = fdo::PropertiesProxy::builder(bus).destination(FPRINTD)?.path(at)?.build().await?;
        let touch = of.receive_properties_changed().await?.map(|change| {
            match change.args().ok()?.changed_properties.get("finger-present") {
                Some(Value::Bool(is_there)) => Some(Step::Touched(*is_there)),
                _ => None,
            }
        });
        let left = device.inner().receive_owner_changed().await?.map(replaced);
        // In the order in which the bus has them, or a touch would come after what was seen in it.
        let mut all = join(join(said, touch), left);
        let (hears, starts) = (to.clone(), to.clone());
        let say = move |step: Step| Some(Heard::Said { number, step });
        let hears = async move {
            while let Some(step) = all.next().await {
                if let Some(step) = step {
                    hears.send(say(step)).await.ok();
                }
            }
        };
        let of = device.clone();
        let starts = async move {
            let started = of.enroll_start(&finger).await;
            let step = started.map_or_else(|error| Step::Ended(why(&error)), |()| Step::Begins(touches));
            starts.send(say(step)).await.ok();
        };
        zbus::Result::Ok([bus.executor().spawn(hears, "results"), bus.executor().spawn(starts, "start")])
    };
    match begun.await {
        Ok(tasks) => Ok(Adding { number, device, _tasks: tasks }),
        Err(error) => {
            device.release().await.ok();
            Err(error)
        }
    }
}

async fn remove(bus: &Connection, finger: &str) -> zbus::Result<()> {
    let device = device(bus).await?;
    device.claim("").await?;
    let removed = device.delete_enrolled_finger(finger).await;
    device.release().await.ok();
    removed
}

/// What a result of fprintd is. There are more that are not the last than it had when this was written.
fn step(result: &str, is_last: bool) -> Step {
    match result {
        "enroll-completed" => Step::Ended(End::Added),
        "enroll-duplicate" => Step::Ended(End::Duplicate),
        "enroll-data-full" => Step::Ended(End::Full),
        "enroll-disconnected" => Step::Ended(End::Gone),
        _ if is_last => Step::Ended(End::Failed),
        "enroll-stage-passed" => Step::Seen,
        "enroll-swipe-too-short" | "enroll-too-fast" => Step::Missed(Hint::Slower),
        "enroll-finger-not-centered" => Step::Missed(Hint::Center),
        "enroll-remove-and-retry" => Step::Missed(Hint::Lift),
        _ => Step::Missed(Hint::Again),
    }
}

fn is(error: &zbus::Error, name: &str) -> bool {
    let of = "net.reactivated.Fprint.Error.";
    matches!(error, zbus::Error::MethodError(error, ..) if error.strip_prefix(of) == Some(name))
}

fn why(error: &zbus::Error) -> End {
    tracing::debug!("the reader of fingerprints refuses: {error}");
    let is_gone = |error: &zbus::Error| {
        matches!(error, zbus::Error::FDO(error) if matches!(**error, fdo::Error::ServiceUnknown(_) | fdo::Error::NoReply(_)))
            || matches!(error, zbus::Error::MethodError(name, ..) if name.ends_with(".ServiceUnknown") || name.ends_with(".NoReply"))
    };
    match error {
        error if is(error, "PermissionDenied") => End::Refused,
        error if is(error, "AlreadyInUse") => End::InUse,
        error if is(error, "NoSuchDevice") || is_gone(error) => End::Gone,
        _ => End::Failed,
    }
}
