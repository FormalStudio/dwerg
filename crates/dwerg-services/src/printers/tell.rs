//! What the user is told of what they print, and of a printer that needs a hand. CUPS says both on the machine's bus to
//! whoever has asked for it, and forgets after a while who has.

use std::{
    collections::{HashMap, HashSet},
    io,
    path::Path,
    time::Duration,
};

use async_io::{Async, Timer};
use futures_lite::{StreamExt, future::or};
use ipp::{model::DelimiterTag, value::IppValue};
use rustix::{
    fs::inotify::{CreateFlags, WatchFlags, add_watch, init},
    io::Errno,
};
use zbus::{Connection, MatchRule, MessageStream, message::Type};

use super::{
    Cups, Error, JobState, Trouble,
    ipp_socket::{
        CANCEL_SUBSCRIPTION, CREATE_SUBSCRIPTIONS, GET_SUBSCRIPTIONS, RENEW_SUBSCRIPTION, Request, keywords, number,
        text,
    },
};
use crate::{
    bus,
    notify::{self, Notification, Shown},
};

const PATH: &str = "/org/cups/cupsd/Notifier";
const NOTIFIER: &str = "org.cups.cupsd.Notifier";

/// How CUPS knows ours from those of others of the user.
const OURS: &str = "dwerg";

/// How long CUPS keeps telling, and when it is asked to go on. That is much sooner, since the clock for it stands still while
/// the machine sleeps.
const LEASE: i32 = 7 * 86_400;
const RENEWED: Duration = Duration::from_secs(12 * 3600);

/// How long after CUPS went away it is asked again.
const AGAIN: Duration = Duration::from_secs(60);

const EVENTS: [&str; 5] =
    ["job-completed", "job-stopped", "job-state-changed", "printer-state-changed", "printer-stopped"];

const ICON: &str = "printer-symbolic";

/// Where a click on one leads.
const APP: &str = "org.dwerg.Settings";

/// Tells the user, for as long as the session is there. Without CUPS there is nothing to tell.
pub async fn tell(cups: &Cups) -> Result<(), Error> {
    let (system, user) = match &cups.buses {
        Some(bus) => (bus.clone(), bus.clone()),
        None => (bus::system().await?, bus::session().await?),
    };
    let rule = MatchRule::builder().msg_type(Type::Signal).path(PATH)?.interface(NOTIFIER)?.build();
    let mut signals = MessageStream::for_match_rule(rule, &system, None).await?;
    let mut teller = Teller { cups, user, jobs: HashMap::new(), troubles: HashMap::new() };
    // A socket of systemd starts CUPS for the first question, so nobody asks before there is a printer.
    if !has_printers(&cups.folder).await.map_err(|error| Error::Failed(error.to_string()))? {
        return Err(Error::Missing);
    }
    let mut lease = None;
    loop {
        let renewed = match lease {
            Some(lease) => cups.renew(lease).await.map(|()| lease),
            None => Err(Error::Gone),
        };
        lease = match renewed {
            Ok(lease) => Some(lease),
            Err(_) => match cups.subscribe().await {
                Ok(new) => Some(new),
                Err(error) => {
                    tracing::debug!("CUPS does not tell what it prints: {error}");
                    None
                }
            },
        };
        let next = Timer::after(if lease.is_some() { RENEWED } else { AGAIN });
        let hears = async {
            while let Some(signal) = signals.next().await {
                let said = signal.ok().and_then(|signal| Said::read(&signal.body()));
                if let Some(said) = said {
                    teller.hear(said).await;
                }
            }
            false
        };
        let waits = async {
            next.await;
            true
        };
        if !or(hears, waits).await {
            return Ok(());
        }
    }
}

/// Waits until CUPS has had a printer. False when there is no CUPS.
async fn has_printers(folder: &Path) -> io::Result<bool> {
    if !folder.is_dir() {
        return Ok(false);
    }
    let watch = init(CreateFlags::NONBLOCK | CreateFlags::CLOEXEC)?;
    add_watch(&watch, folder, WatchFlags::CREATE | WatchFlags::MOVED_TO)?;
    let watch = Async::new(watch)?;
    while !folder.join("printers.conf").exists() {
        watch.readable().await?;
        match rustix::io::read(watch.get_ref(), &mut [0; 4096]) {
            Ok(_) | Err(Errno::AGAIN | Errno::INTR) => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(true)
}

impl Cups {
    /// Has CUPS tell, and returns the number of that. One that a session before this one has left ends.
    async fn subscribe(&self) -> Result<i32, Error> {
        let all = || IppValue::new_uri("ipp://localhost/");
        let left = Request::of(GET_SUBSCRIPTIONS, "/").with("printer-uri", all());
        let left = left.with("my-subscriptions", Ok(IppValue::new_boolean(true)));
        let group = DelimiterTag::SubscriptionAttributes;
        if let Ok(answer) = self.ask(left).await {
            let ours = answer.attributes().groups_of(group);
            let ours = ours.filter(|it| text(it, "notify-user-data").as_deref() == Some(OURS));
            for id in ours.filter_map(|it| number(it, "notify-subscription-id")) {
                self.ask(about(CANCEL_SUBSCRIPTION, id)).await.ok();
            }
        }
        let request = Request::of(CREATE_SUBSCRIPTIONS, "/")
            .with("printer-uri", all())
            .to(group, "notify-recipient-uri", IppValue::new_uri("dbus://"))
            .to(group, "notify-events", keywords(&EVENTS))
            .to(group, "notify-user-data", Ok(IppValue::OctetString(OURS.into())))
            .to(group, "notify-lease-duration", Ok(IppValue::Integer(LEASE)));
        let answer = self.ask(request).await?;
        let made = answer.attributes().first_of(group).and_then(|it| number(it, "notify-subscription-id"));
        made.ok_or(Error::Gone)
    }

    async fn renew(&self, id: i32) -> Result<(), Error> {
        let lease = Ok(IppValue::Integer(LEASE));
        let group = DelimiterTag::SubscriptionAttributes;
        self.ask(about(RENEW_SUBSCRIPTION, id).to(group, "notify-lease-duration", lease)).await.map(drop)
    }
}

fn about(what: i16, subscription: i32) -> Request {
    let request = Request::of(what, "/").with("printer-uri", IppValue::new_uri("ipp://localhost/"));
    request.with("notify-subscription-id", Ok(IppValue::Integer(subscription)))
}

/// What CUPS says of a printer, and of the job that it is about.
struct Said {
    printer: String,
    troubles: Vec<Trouble>,
    job: Option<(i32, JobState)>,
}

type OfPrinter = (String, String, String, u32, String, bool);
type OfJob = (String, String, String, u32, String, bool, u32, u32, String, String, u32);

impl Said {
    fn read(body: &zbus::message::Body) -> Option<Self> {
        let (printer, reasons, job) = match body.deserialize::<OfJob>() {
            Ok((_, _, printer, _, reasons, _, id, state, ..)) => {
                let job = i32::try_from(id).ok().zip(i32::try_from(state).ok());
                (printer, reasons, job.map(|(id, state)| (id, JobState::read(state))))
            }
            Err(_) => {
                let (_, _, printer, _, reasons, _) = body.deserialize::<OfPrinter>().ok()?;
                (printer, reasons, None)
            }
        };
        // One of the server itself is about no printer.
        (!printer.is_empty()).then(|| Self { troubles: Trouble::all(reasons.split(',')), printer, job })
    }
}

struct Teller<'a> {
    cups: &'a Cups,
    user: Connection,
    /// What was told last of each job that is not over, with its notification.
    jobs: HashMap<i32, (JobState, Shown)>,
    /// The notifications of the troubles that there are.
    troubles: HashMap<String, HashMap<Trouble, Shown>>,
}

impl Teller<'_> {
    async fn hear(&mut self, said: Said) {
        if let Some((id, state)) = said.job {
            self.hear_job(id, state).await;
        }
        self.hear_troubles(&said.printer, &said.troubles).await;
    }

    async fn label(&self, printer: &str) -> String {
        let there = self.cups.printers().await.unwrap_or_default();
        there.into_iter().find(|it| it.name == printer).map_or_else(|| printer.to_owned(), |it| it.label)
    }

    async fn hear_job(&mut self, id: i32, state: JobState) {
        let before = self.jobs.get(&id).cloned();
        if before.as_ref().is_some_and(|(before, _)| *before == state) {
            return;
        }
        let end = match state {
            JobState::Done => Some("is printed"),
            JobState::Failed => Some("could not be printed"),
            JobState::Stopped => Some("is not printed any further"),
            _ => None,
        };
        let Some(end) = end else {
            // It goes on, or the user has taken it back. What was said of it is no longer so.
            if let Some((_, notice)) = before {
                notify::close(&self.user, &notice).await;
                self.jobs.remove(&id);
            }
            return;
        };
        // Nobody wants to hear of what others print on the same printer.
        let Some(job) = self.cups.job(id).await.ok().filter(|job| job.is_own) else { return };
        let title = match job.name {
            Some(name) => format!("“{name}” {end}"),
            None => format!("Your document {end}"),
        };
        let body = self.label(&job.printer).await;
        let replaces = before.as_ref().map(|(_, notice)| notice);
        let what = Notification {
            replaces,
            icon: ICON,
            title: &title,
            body: &body,
            app: Some(APP),
            ..Notification::default()
        };
        let notice = notify::show(&self.user, what).await;
        // CUPS says it several times.
        self.jobs.insert(id, (state, notice));
    }

    async fn hear_troubles(&mut self, printer: &str, now: &[Trouble]) {
        let there = self.troubles.entry(printer.to_owned()).or_default();
        let now: HashSet<_> = now.iter().copied().collect();
        let over: Vec<_> = there.keys().copied().filter(|trouble| !now.contains(trouble)).collect();
        let over: Vec<_> = over.iter().filter_map(|trouble| there.remove(trouble)).collect();
        let new: Vec<_> = now.into_iter().filter(|trouble| !there.contains_key(trouble)).collect();
        for notice in over {
            notify::close(&self.user, &notice).await;
        }
        for trouble in new {
            // One that is off is only in the way of whoever wants something of it.
            if trouble == Trouble::Offline {
                let queue = self.cups.queue(Some(printer)).await.unwrap_or_default();
                if !queue.iter().any(|job| job.is_own) {
                    continue;
                }
            }
            let title = format!("{} {}", self.label(printer).await, words(trouble));
            let what = Notification { icon: ICON, title: &title, app: Some(APP), ..Notification::default() };
            let notice = notify::show(&self.user, what).await;
            self.troubles.entry(printer.to_owned()).or_default().insert(trouble, notice);
        }
    }
}

/// What a printer has, after its name.
fn words(trouble: Trouble) -> &'static str {
    match trouble {
        Trouble::NoPaper => "is out of paper",
        Trouble::LittlePaper => "is low on paper",
        Trouble::NoInk => "is out of ink or toner",
        Trouble::LittleInk => "is low on ink or toner",
        Trouble::Jam => "has a paper jam",
        Trouble::Open => "has an open cover",
        Trouble::NoTray => "is missing a paper tray",
        Trouble::WasteFull => "has a full waste container",
        Trouble::Offline => "does not answer",
    }
}
