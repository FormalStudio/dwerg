//! Both generations of the KDE job server. Object paths belong to the requesting connection.
use super::{Activity, Change, Progress, Source, State, hints::Fields};
use crate::notices::{get, text};
use async_channel::Sender;
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};
use zbus::{Connection, fdo, interface, message::Header, zvariant::OwnedObjectPath};

const SERVER: &str = "org.kde.JobViewServer";
const PATH: &str = "/JobViewServer";
const OLD: &str = "org.kde.JobViewV2";
const NEW: &str = "org.kde.JobViewV3";

type Paths = Arc<Mutex<HashMap<String, (String, bool)>>>;
#[derive(Clone)]
pub(crate) struct Jobs {
    paths: Paths,
    out: Sender<Change>,
}

impl Jobs {
    pub fn new(out: Sender<Change>) -> Self {
        Self { paths: Paths::default(), out }
    }

    pub async fn install(&self, bus: &Connection) -> zbus::Result<()> {
        bus.object_server().at(PATH, self.clone()).await?;
        bus.object_server().at(PATH, Legacy(self.clone())).await?;
        crate::bus::wait_for(bus, SERVER).await
    }

    async fn start(
        &self,
        bus: &Connection,
        owner: String,
        app: &str,
        caps: i32,
        fields: Option<&Fields>,
    ) -> fdo::Result<OwnedObjectPath> {
        static NUMBER: AtomicU64 = AtomicU64::new(1);
        let path = format!("/JobViewServer/JobView_{}", NUMBER.fetch_add(1, Ordering::Relaxed));
        let modern = fields.is_some();
        let known = super::identity(bus, &owner).await;
        let id = known.as_deref().unwrap_or(app).trim_end_matches(".desktop");
        let name = fields
            .and_then(|f| get::<&str>(f, "application-display-name"))
            .filter(|_| known.is_none())
            .unwrap_or_else(|| id.rsplit('.').next().unwrap_or(id));
        let mut live =
            Activity::new(Source::Job(path.clone(), modern), owner.clone(), text::line(id, 255), text::line(name, 100));
        live.transient = fields.and_then(|f| get(f, "transient")).unwrap_or(false);
        {
            let mut paths = self.paths.lock().unwrap_or_else(|e| e.into_inner());
            // The store decides what goes in the bar. Overflow jobs still need a path until terminate.
            if paths.len() >= 256 || paths.values().filter(|(who, _)| who == &owner).count() >= 64 {
                return Err(fdo::Error::LimitsExceeded("Too many jobs".into()));
            }
            paths.insert(path.clone(), (owner, modern));
        }
        let (owner, source) = (live.owner.clone(), live.source.clone());
        let mut job = Job { live, caps, jobs: self.clone(), done: 0, total: 0, percent: None, error: 0 };
        job.send().await;
        if modern {
            bus.object_server().at(path.as_str(), job).await?;
        } else {
            bus.object_server().at(path.as_str(), OldJob(job)).await?;
        }
        // The departure can have been handled before the path was there to be retired.
        if !super::connected(bus, &owner).await.unwrap_or(false) {
            self.remove(bus, path.clone(), modern);
            let _ = self.out.send(Change::Close(source)).await;
        }
        OwnedObjectPath::try_from(path).map_err(|e| fdo::Error::Failed(e.to_string()))
    }

    pub async fn left(&self, bus: &Connection, owner: &str) {
        let paths: Vec<_> = self
            .paths
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter(|(_, (who, _))| who == owner)
            .map(|(path, (_, new))| (path.clone(), *new))
            .collect();
        for (path, new) in paths {
            self.remove(bus, path, new);
        }
    }

    pub fn has(&self, path: &str) -> bool {
        self.paths.lock().unwrap_or_else(|e| e.into_inner()).contains_key(path)
    }

    /// Whether there is one of this connection.
    pub fn has_of(&self, owner: &str) -> bool {
        self.paths.lock().unwrap_or_else(|e| e.into_inner()).values().any(|(who, _)| who == owner)
    }

    fn remove(&self, bus: &Connection, path: String, modern: bool) {
        self.paths.lock().unwrap_or_else(|e| e.into_inner()).remove(&path);
        let conn = bus.clone();
        bus.executor()
            .spawn(
                async move {
                    if modern {
                        let _ = conn.object_server().remove::<Job, _>(path.as_str()).await;
                    } else {
                        let _ = conn.object_server().remove::<OldJob, _>(path.as_str()).await;
                    }
                },
                "retire job",
            )
            .detach();
    }

    pub async fn press(&self, bus: &Connection, path: &str, modern: bool, key: &str) {
        let signal = match key {
            "pause" => "suspendRequested",
            "resume" => "resumeRequested",
            "cancel" => "cancelRequested",
            _ => return,
        };
        let owner = self.paths.lock().unwrap_or_else(|e| e.into_inner()).get(path).cloned();
        if let Some((owner, _)) = owner {
            let _ = bus.emit_signal(Some(owner.as_str()), path, if modern { NEW } else { OLD }, signal, &()).await;
        }
    }
}

fn sender(header: &Header<'_>) -> String {
    header.sender().map(ToString::to_string).unwrap_or_default()
}

#[interface(name = "org.kde.JobViewServerV2")]
impl Jobs {
    #[zbus(name = "requestView")]
    async fn request_view(
        &self,
        app: &str,
        capabilities: i32,
        hints: Fields,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] bus: &Connection,
    ) -> fdo::Result<OwnedObjectPath> {
        self.start(bus, sender(&header), app, capabilities, Some(&hints)).await
    }
}

struct Legacy(Jobs);
#[interface(name = "org.kde.JobViewServer")]
impl Legacy {
    #[zbus(name = "requestView")]
    async fn request_view(
        &self,
        app: &str,
        _icon: &str,
        capabilities: i32,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] bus: &Connection,
    ) -> fdo::Result<OwnedObjectPath> {
        self.0.start(bus, sender(&header), app, capabilities, None).await
    }
}

struct Job {
    live: Activity,
    caps: i32,
    jobs: Jobs,
    done: u64,
    total: u64,
    percent: Option<u32>,
    error: u32,
}

impl Job {
    fn check(&self, h: &Header<'_>) -> fdo::Result<()> {
        if sender(h) != self.live.owner || self.live.state.ended() {
            return Err(fdo::Error::AccessDenied("Not this job's owner".into()));
        }
        Ok(())
    }
    async fn send(&mut self) {
        self.live.progress = if self.total != 0 {
            Progress::Amount(self.done, self.total)
        } else {
            self.percent.map_or(Progress::Unknown, |p| Progress::Fraction(p.min(100) as f64 / 100.))
        };
        self.live.actions.clear();
        if self.caps & 2 != 0 {
            self.live.actions.push(if self.live.state == State::Paused {
                ("resume".into(), "Resume".into())
            } else {
                ("pause".into(), "Pause".into())
            });
        }
        if self.caps & 1 != 0 {
            self.live.actions.push(("cancel".into(), "Cancel".into()));
        }
        let _ = self.jobs.out.send(Change::Set(Box::new(self.live.clone()))).await;
    }
    async fn finish(&mut self, bus: &Connection, error: u32, message: &str) {
        self.live.state = match error {
            0 => State::Done,
            1 => State::Cancelled,
            _ => State::Failed,
        };
        if !message.is_empty() {
            self.live.detail = text::line(message, 400);
        }
        self.send().await;
        if let Source::Job(path, modern) = &self.live.source {
            self.jobs.remove(bus, path.clone(), *modern);
        }
    }
    fn suspend(&mut self, paused: bool) {
        self.live.state = if paused { State::Paused } else { State::Running };
    }
}

#[interface(name = "org.kde.JobViewV3")]
impl Job {
    #[zbus(name = "update")]
    async fn update(&mut self, fields: Fields, #[zbus(header)] header: Header<'_>) -> fdo::Result<()> {
        self.check(&header)?;
        if let Some(title) = get::<&str>(&fields, "title") {
            self.live.title = text::line(title, 200);
        }
        if let Some(detail) = get::<&str>(&fields, "infoMessage") {
            self.live.detail = text::marked(detail, 400);
        }
        if let Some(paused) = get(&fields, "suspended") {
            self.suspend(paused);
        }
        self.percent = get(&fields, "percent").or(self.percent);
        self.total = get(&fields, "totalBytes").unwrap_or(self.total);
        self.done = get(&fields, "processedBytes").unwrap_or(self.done);
        self.send().await;
        Ok(())
    }
    #[zbus(name = "terminate")]
    async fn terminate(
        &mut self,
        error: u32,
        message: &str,
        _hints: Fields,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] bus: &Connection,
    ) -> fdo::Result<()> {
        self.check(&header)?;
        self.finish(bus, error, message).await;
        Ok(())
    }
}

struct OldJob(Job);
#[interface(name = "org.kde.JobViewV2")]
impl OldJob {
    #[zbus(name = "setPercent")]
    async fn percent(&mut self, n: u32, #[zbus(header)] h: Header<'_>) -> fdo::Result<()> {
        self.0.check(&h)?;
        self.0.percent = Some(n);
        self.0.send().await;
        Ok(())
    }
    #[zbus(name = "setSuspended")]
    async fn suspended(&mut self, paused: bool, #[zbus(header)] h: Header<'_>) -> fdo::Result<()> {
        self.0.check(&h)?;
        self.0.suspend(paused);
        self.0.send().await;
        Ok(())
    }
    #[zbus(name = "setInfoMessage")]
    async fn info(&mut self, title: &str, #[zbus(header)] h: Header<'_>) -> fdo::Result<()> {
        self.0.check(&h)?;
        self.0.live.title = text::line(title, 200);
        self.0.send().await;
        Ok(())
    }
    #[zbus(name = "setTotalAmount")]
    async fn total(&mut self, n: u64, unit: &str, #[zbus(header)] h: Header<'_>) -> fdo::Result<()> {
        self.0.check(&h)?;
        if unit == "bytes" {
            self.0.total = n;
            self.0.send().await;
        }
        Ok(())
    }
    #[zbus(name = "setProcessedAmount")]
    async fn processed(&mut self, n: u64, unit: &str, #[zbus(header)] h: Header<'_>) -> fdo::Result<()> {
        self.0.check(&h)?;
        if unit == "bytes" {
            self.0.done = n;
            self.0.send().await;
        }
        Ok(())
    }
    #[zbus(name = "setDescriptionField")]
    async fn description(
        &mut self,
        _index: u32,
        _name: &str,
        value: &str,
        #[zbus(header)] h: Header<'_>,
    ) -> fdo::Result<bool> {
        self.0.check(&h)?;
        self.0.live.detail = text::line(value, 400);
        self.0.send().await;
        Ok(true)
    }
    #[zbus(name = "setError")]
    fn error(&mut self, n: u32, #[zbus(header)] h: Header<'_>) -> fdo::Result<()> {
        self.0.check(&h)?;
        self.0.error = n;
        Ok(())
    }
    #[zbus(name = "terminate")]
    async fn terminate(
        &mut self,
        message: &str,
        #[zbus(header)] h: Header<'_>,
        #[zbus(connection)] bus: &Connection,
    ) -> fdo::Result<()> {
        self.0.check(&h)?;
        self.0.finish(bus, self.0.error, message).await;
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a missing bus fails the test")]
mod tests {
    use super::*;
    use std::time::Duration;
    use zbus::{connection::Builder, fdo::DBusProxy};

    #[test]
    fn a_late_request_after_departure_leaves_no_job() {
        crate::bus::tests::private(async |address| {
            let connect = async || Builder::address(address).unwrap().build().await.unwrap();
            // As the shell has it: one that serves nothing when it connects can miss the first call.
            let bus = Builder::address(address).unwrap().serve_at("/other", zbus::fdo::ObjectManager).unwrap();
            let bus = bus.build().await.unwrap();
            let (out, changes) = async_channel::unbounded();
            let jobs = Jobs::new(out);
            jobs.install(&bus).await.unwrap();
            let names = DBusProxy::new(&bus).await.unwrap();
            for modern in [true, false] {
                let client = connect().await;
                let owner = client.unique_name().unwrap().clone();
                let request = zbus::Message::method_call(PATH, "requestView").unwrap().destination(SERVER).unwrap();
                let request = if modern {
                    request.interface("org.kde.JobViewServerV2").unwrap().build(&("files", 0_i32, Fields::new()))
                } else {
                    request.interface(SERVER).unwrap().build(&("files", "", 0_i32))
                };
                let leaves = async {
                    client.send(&request.unwrap()).await.unwrap();
                    client.close().await.unwrap();
                    while names.name_has_owner(owner.clone().into()).await.unwrap() {
                        async_io::Timer::after(Duration::from_millis(5)).await;
                    }
                    jobs.left(&bus, &owner).await;
                };
                // The request waits at its interface until the departure has been handled.
                let server = bus.object_server();
                if modern {
                    let endpoint = server.interface::<_, Jobs>(PATH).await.unwrap();
                    let _stalled = endpoint.get_mut().await;
                    leaves.await;
                } else {
                    let endpoint = server.interface::<_, Legacy>(PATH).await.unwrap();
                    let _stalled = endpoint.get_mut().await;
                    leaves.await;
                }
                let Change::Set(job) = changes.recv().await.unwrap() else { panic!("no job was made") };
                assert_eq!(job.owner, owner.as_str());
                let closed = changes.recv().await.unwrap();
                assert!(matches!(&closed, Change::Close(source) if *source == job.source), "the row stays");
                assert!(jobs.paths.lock().unwrap().is_empty(), "the job keeps its place");
                let Source::Job(path, is_modern) = &job.source else { panic!("{:?}", job.source) };
                assert_eq!(*is_modern, modern);
                let is_there = async || match modern {
                    true => server.interface::<_, Job>(path.as_str()).await.is_ok(),
                    false => server.interface::<_, OldJob>(path.as_str()).await.is_ok(),
                };
                while is_there().await {
                    async_io::Timer::after(Duration::from_millis(5)).await;
                }
            }
        });
    }
}
