//! Printers, which are all of CUPS: those that there are with their queues, those that can be added without a driver, and
//! what the user is told of what they print.
//!
//! CUPS lets whoever is in one of its `SystemGroup`s change printers, and hears from the kernel who asks. For anybody else
//! `cups-pk-helper` does it, where that is installed: polkit asks the user for a password then.

use std::path::PathBuf;

use ipp::{
    attribute::IppAttributeGroup,
    model::{DelimiterTag, Operation},
    request::IppRequestResponse,
    value::IppValue,
};
use zbus::Connection;

use crate::{bus, network::owner};

mod discover;
mod ipp_socket;
mod page;
mod tell;

pub use self::discover::Found;
use self::ipp_socket::{Request, number, numbers, path_of, text, texts};
pub use self::tell::tell;

const HELPER: &str = "org.opensuse.CupsPkHelper.Mechanism";

/// How long the name of a printer can be.
const LONGEST: usize = 127;

/// Why something was not done.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// CUPS is not there, or Avahi when printers are looked for.
    #[error("printing is not set up on this machine")]
    Missing,
    /// CUPS does not let the user do it, and there is no `cups-pk-helper` to ask for a password.
    #[error("only an administrator of printers can do that here")]
    NoHelper,
    /// The user may not, or has said no.
    #[error("that is not allowed")]
    Refused,
    /// The printer or the job is no longer there.
    #[error("it is no longer there")]
    Gone,
    /// A queue already uses the printer's address.
    #[error("This printer is already added.")]
    AlreadyAdded,
    /// The job was sent but CUPS returned no readable result.
    #[error("No reply from CUPS.")]
    NoReply,
    /// In the words of CUPS.
    #[error("{0}")]
    Failed(String),
}

impl From<zbus::Error> for Error {
    fn from(error: zbus::Error) -> Self {
        Self::Failed(bus::name_of(&error))
    }
}

/// What a printer does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Nothing.
    Idle,
    /// It prints.
    Printing,
    /// It is stopped, and keeps what it is given.
    Stopped,
}

/// Something that a printer needs a hand with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Trouble {
    /// It has no paper.
    NoPaper,
    /// It has little.
    LittlePaper,
    /// It has no ink or toner.
    NoInk,
    /// It has little.
    LittleInk,
    /// Paper is stuck in it.
    Jam,
    /// A cover or a door is open.
    Open,
    /// A tray is not in it.
    NoTray,
    /// What it spills has no more room.
    WasteFull,
    /// It does not answer.
    Offline,
}

impl Trouble {
    /// What CUPS says of the state, as `media-empty-error`. The rest is for whoever keeps the printer.
    fn read(reason: &str) -> Option<Self> {
        let reason =
            ["-error", "-warning", "-report"].iter().find_map(|end| reason.strip_suffix(end)).unwrap_or(reason);
        Some(match reason {
            "media-empty" | "media-needed" => Self::NoPaper,
            "media-low" => Self::LittlePaper,
            "toner-empty" | "marker-supply-empty" | "developer-empty" => Self::NoInk,
            "toner-low" | "marker-supply-low" | "developer-low" => Self::LittleInk,
            "media-jam" => Self::Jam,
            "cover-open" | "door-open" | "interlock-open" => Self::Open,
            "input-tray-missing" => Self::NoTray,
            "marker-waste-full" | "marker-waste-almost-full" => Self::WasteFull,
            "offline" | "shutdown" | "timed-out" => Self::Offline,
            _ => return None,
        })
    }

    fn all<'a>(reasons: impl IntoIterator<Item = &'a str>) -> Vec<Self> {
        let mut all: Vec<_> = reasons.into_iter().filter_map(|reason| Self::read(reason.trim())).collect();
        all.sort();
        all.dedup();
        all
    }
}

/// How much of an ink or a toner there is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Level {
    /// In the printer's words.
    pub name: String,
    /// In percent.
    pub left: u8,
}

/// A printer that has been added.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Printer {
    /// What CUPS and programs call it.
    pub name: String,
    /// What people do.
    pub label: String,
    /// Where it is, if somebody has said it.
    pub place: String,
    /// Its make and model.
    pub model: String,
    /// What it does.
    pub state: State,
    /// Whether it takes something to print.
    pub accepts: bool,
    /// Whether programs print on it when nobody says where.
    pub is_default: bool,
    /// How much waits for it, of everybody.
    pub waiting: u32,
    /// What it needs a hand with.
    pub troubles: Vec<Trouble>,
    /// Its inks, when it says them.
    pub levels: Vec<Level>,
    /// Where CUPS reaches it.
    pub uri: String,
}

impl Printer {
    fn read(group: &IppAttributeGroup, default: Option<&str>) -> Option<Self> {
        let name = text(group, "printer-name")?;
        let text = |name| text(group, name).unwrap_or_default();
        let levels = texts(group, "marker-names").into_iter().zip(numbers(group, "marker-levels"));
        Some(Self {
            label: Some(text("printer-info")).filter(|label| !label.is_empty()).unwrap_or_else(|| name.clone()),
            place: text("printer-location"),
            model: text("printer-make-and-model"),
            state: match number(group, "printer-state") {
                Some(4) => State::Printing,
                Some(5) => State::Stopped,
                _ => State::Idle,
            },
            accepts: text("printer-is-accepting-jobs") != "false",
            is_default: default == Some(&name),
            waiting: number(group, "queued-job-count").and_then(|count| count.try_into().ok()).unwrap_or(0),
            troubles: Trouble::all(texts(group, "printer-state-reasons").iter().map(String::as_str)),
            // One that is not known is below 0.
            levels: levels
                .filter_map(|(name, left)| Some(Level { name, left: u8::try_from(left).ok()?.min(100) }))
                .collect(),
            uri: text("device-uri"),
            name,
        })
    }
}

/// What becomes of something that is printed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum JobState {
    /// It waits for its turn.
    Waiting,
    /// Somebody has to let it go on.
    Held,
    /// It is printed now.
    Printing,
    /// The printer has stopped in it.
    Stopped,
    /// Somebody did not want it any more.
    Cancelled,
    /// It could not be printed.
    Failed,
    /// It is printed.
    Done,
}

impl JobState {
    fn read(number: i32) -> Self {
        match number {
            4 => Self::Held,
            5 => Self::Printing,
            6 => Self::Stopped,
            7 => Self::Cancelled,
            8 => Self::Failed,
            9 => Self::Done,
            _ => Self::Waiting,
        }
    }
}

/// Something in the queue of a printer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Job {
    /// Its number.
    pub id: i32,
    /// What the program called it. CUPS keeps to itself what others print.
    pub name: Option<String>,
    /// Who prints it, likewise.
    pub user: Option<String>,
    /// Whether the user of this session does, who can take it back.
    pub is_own: bool,
    /// The name of its printer.
    pub printer: String,
    /// What becomes of it.
    pub state: JobState,
    /// When it was given to the printer, in seconds since 1970.
    pub since: i64,
}

impl Job {
    fn read(group: &IppAttributeGroup, user: &str) -> Option<Self> {
        let owner = text(group, "job-originating-user-name");
        let printer = text(group, "job-printer-uri")?;
        Some(Self {
            id: number(group, "job-id")?,
            name: text(group, "job-name"),
            is_own: owner.as_deref() == Some(user),
            user: owner,
            printer: unescape(printer.rsplit('/').next().unwrap_or_default()),
            state: JobState::read(number(group, "job-state")?),
            since: number(group, "time-at-creation").unwrap_or(0).into(),
        })
    }
}

fn unescape(text: &str) -> String {
    url::form_urlencoded::parse(format!("a={}", text.replace('+', "%2B")).as_bytes())
        .next()
        .map(|(_, text)| text.into_owned())
        .unwrap_or_default()
}

const OF_A_PRINTER: [&str; 12] = [
    "printer-name",
    "printer-info",
    "printer-location",
    "printer-make-and-model",
    "printer-state",
    "printer-state-reasons",
    "printer-is-accepting-jobs",
    "queued-job-count",
    "marker-names",
    "marker-levels",
    "device-uri",
    "printer-uuid",
];

const OF_A_JOB: [&str; 6] =
    ["job-id", "job-name", "job-originating-user-name", "job-printer-uri", "job-state", "time-at-creation"];

/// The CUPS of a machine, and who asks it.
#[derive(Clone, Debug)]
pub struct Cups {
    socket: PathBuf,
    /// Where it keeps its list of printers.
    folder: PathBuf,
    user: String,
    buses: Option<Connection>,
}

impl Default for Cups {
    /// This one, for the user of this process.
    fn default() -> Self {
        Self {
            socket: "/run/cups/cups.sock".into(),
            folder: "/etc/cups".into(),
            user: owner().unwrap_or_default(),
            buses: None,
        }
    }
}

impl Cups {
    /// One that listens at `socket` and keeps its files in `folder`, with everybody else on this bus in place of the
    /// machine's and the user's.
    pub fn new(socket: PathBuf, folder: PathBuf, user: &str, buses: Connection) -> Self {
        Self { socket, folder, user: user.into(), buses: Some(buses) }
    }

    async fn ask(&self, request: Request) -> Result<IppRequestResponse, Error> {
        let (socket, user) = (self.socket.clone(), self.user.clone());
        blocking::unblock(move || request.send(&socket, &user)).await
    }

    /// Has `cups-pk-helper` do what CUPS does not let the user do. polkit may ask for a password, so it takes its time.
    async fn ask_helper(
        &self,
        method: &str,
        what: &(impl serde::Serialize + zbus::zvariant::DynamicType),
    ) -> Result<(), Error> {
        let system = match &self.buses {
            Some(bus) => bus.clone(),
            None => bus::patient_to_system().await?,
        };
        let said = system.call_method(Some(HELPER), "/", Some(HELPER), method, what).await;
        let said = said.map_err(|error| {
            let name = bus::name_of(&error);
            tracing::debug!("cups-pk-helper does not do it: {name}");
            match name.rsplit('.').next().unwrap_or_default() {
                "ServiceUnknown" | "NameHasNoOwner" => Error::NoHelper,
                "NotPrivileged" | "AccessDenied" => Error::Refused,
                _ => Error::Failed(name),
            }
        })?;
        // It answers with what went wrong, in the words of CUPS, and with no words when all went well.
        let wrong: String = said.body().deserialize()?;
        if wrong.is_empty() { Ok(()) } else { Err(Error::Failed(wrong)) }
    }

    async fn change(
        &self,
        request: Request,
        method: &str,
        what: &(impl serde::Serialize + zbus::zvariant::DynamicType),
    ) -> Result<(), Error> {
        match self.ask(request).await {
            Err(Error::Refused) => self.ask_helper(method, what).await,
            done => done.map(drop),
        }
    }

    /// The printers that have been added.
    pub async fn printers(&self) -> Result<Vec<Printer>, Error> {
        let default = Request::new(Operation::CupsGetDefault, "/").wanting(&["printer-name"]);
        let default = match self.ask(default).await {
            Ok(answer) => {
                answer.attributes().first_of(DelimiterTag::PrinterAttributes).and_then(|it| text(it, "printer-name"))
            }
            Err(Error::Gone) => None,
            Err(error) => return Err(error),
        };
        match self.ask(Request::new(Operation::CupsGetPrinters, "/").wanting(&OF_A_PRINTER)).await {
            Ok(answer) => {
                let groups = answer.attributes().groups_of(DelimiterTag::PrinterAttributes);
                Ok(groups.filter_map(|group| Printer::read(group, default.as_deref())).collect())
            }
            // It says so when there is none.
            Err(Error::Gone) => Ok(Vec::new()),
            Err(error) => Err(error),
        }
    }

    /// What waits for a printer and what it prints, the first one first. Without a name that of all of them.
    pub async fn queue(&self, printer: Option<&str>) -> Result<Vec<Job>, Error> {
        let request = Request::new(Operation::GetJobs, "/");
        let request = match printer {
            Some(name) => request.printer(name),
            None => request.with("printer-uri", IppValue::new_uri("ipp://localhost/")),
        };
        let request = request.with("which-jobs", IppValue::new_keyword("not-completed")).wanting(&OF_A_JOB);
        let answer = self.ask(request).await?;
        let groups = answer.attributes().groups_of(DelimiterTag::JobAttributes);
        Ok(groups.filter_map(|group| Job::read(group, &self.user)).collect())
    }

    async fn job(&self, id: i32) -> Result<Job, Error> {
        let request = Request::new(Operation::GetJobAttributes, "/");
        let request = request.with("job-uri", IppValue::new_uri(format!("ipp://localhost/jobs/{id}")));
        let answer = self.ask(request.wanting(&OF_A_JOB)).await?;
        let group = answer.attributes().first_of(DelimiterTag::JobAttributes);
        group.and_then(|group| Job::read(group, &self.user)).ok_or(Error::Gone)
    }

    /// Takes something out of the queue, also while it is printed.
    pub async fn cancel(&self, job: i32) -> Result<(), Error> {
        let request = Request::new(Operation::CancelJob, "/jobs/");
        let request = request.with("job-uri", IppValue::new_uri(format!("ipp://localhost/jobs/{job}")));
        self.change(request, "JobCancelPurge", &(job, false)).await
    }

    /// Has programs print on this one when nobody says where.
    pub async fn set_default(&self, name: &str) -> Result<(), Error> {
        let request = Request::new(Operation::CupsSetDefault, "/admin/").printer(name);
        self.change(request, "PrinterSetDefault", &name).await
    }

    /// Takes a printer away, with what waits for it.
    pub async fn remove(&self, name: &str) -> Result<(), Error> {
        let request = Request::new(Operation::CupsDeletePrinter, "/admin/").printer(name);
        match self.change(request, "PrinterDelete", &name).await {
            Err(Error::Gone) => Ok(()),
            Err(Error::Failed(reason)) if reason == "client-error-not-found" => Ok(()),
            result => result,
        }
    }

    /// Adds a printer that needs no driver, and returns the name that it gets. CUPS asks it what it can do, so it has to be
    /// on. The first one becomes the default.
    pub async fn add(&self, found: &Found) -> Result<String, Error> {
        let there = self.printers().await?;
        if there.iter().any(|printer| found.is_at(&printer.uri)) {
            return Err(Error::AlreadyAdded);
        }
        let name = name_for(&found.name, |name| there.iter().any(|other| other.name.eq_ignore_ascii_case(name)));
        let of_it = DelimiterTag::PrinterAttributes;
        let request = Request::new(Operation::CupsAddModifyPrinter, "/admin/")
            .printer(&name)
            .to(of_it, "device-uri", IppValue::new_uri(&found.uri))
            .to(of_it, "ppd-name", IppValue::new_name_without_language("everywhere"))
            .to(of_it, "printer-info", IppValue::new_text_without_language(short(&found.name)))
            .to(of_it, "printer-location", IppValue::new_text_without_language(short(&found.place)))
            .to(of_it, "printer-is-accepting-jobs", Ok(IppValue::new_boolean(true)))
            .to(of_it, "printer-state", Ok(IppValue::Enum(3)));
        let what = (&*name, &*found.uri, "everywhere", short(&found.name), short(&found.place));
        self.change(request, "PrinterAdd", &what).await?;
        if there.is_empty()
            && let Err(error) = self.set_default(&name).await
        {
            tracing::warn!("the only printer is not the default: {error}");
        }
        Ok(name)
    }

    /// Prints a page that shows whether the printer works, and returns the number of the job.
    pub async fn print_test_page(&self, name: &str) -> Result<i32, Error> {
        let label = self.printers().await?.into_iter().find(|printer| printer.name == name).ok_or(Error::Gone)?.label;
        let when = chrono::Local::now().format("%Y-%m-%d %H:%M").to_string();
        let request = Request::new(Operation::PrintJob, path_of(name))
            .printer(name)
            .with("job-name", IppValue::new_name_without_language("Test page"))
            .with("document-format", IppValue::new_mime_media_type("application/pdf"))
            .document(page::test(&label, &when));
        let answer = self.ask(request).await?;
        let job = answer.attributes().first_of(DelimiterTag::JobAttributes);
        job.and_then(|job| number(job, "job-id")).ok_or(Error::NoReply)
    }

    /// Tells of the printers in reach that are not added yet, now and each time that they are others, until it is dropped.
    pub async fn discover(&self, mut hear: impl FnMut(Vec<Found>)) -> Result<(), Error> {
        // Avahi keeps on telling a connection for as long as it is there.
        let system = match &self.buses {
            Some(bus) => bus.clone(),
            None => bus::another_to_system().await?,
        };
        let there = self.printers().await?;
        discover::follow(&system, |mut all| {
            all.retain(|found| !there.iter().any(|printer| found.is_at(&printer.uri)));
            hear(all);
        })
        .await
    }
}

/// As much of a text as fits.
fn short(text: &str) -> &str {
    let end = (0..=text.len().min(LONGEST)).rev().find(|end| text.is_char_boundary(*end));
    &text[..end.unwrap_or(0)]
}

/// The name for a printer with this label. Programs, addresses and scripts have it, so it is of plain letters.
fn name_for(label: &str, is_taken: impl Fn(&str) -> bool) -> String {
    let mut name = String::new();
    for letter in label.chars() {
        match letter {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '-' => name.push(letter),
            _ if name.ends_with('_') || name.is_empty() => {}
            _ => name.push('_'),
        }
    }
    let name = short(name.trim_end_matches('_'));
    // `-d` would be an option of `lp`.
    let name = Some(name.trim_start_matches('-')).filter(|name| !name.is_empty()).unwrap_or("Printer");
    let numbered = (2..).map(|number| format!("{}-{number}", &name[..name.len().min(LONGEST - 5)]));
    std::iter::once(name.to_owned()).chain(numbered).find(|name| !is_taken(name)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_plain_and_no_other_printers() {
        let of = |label: &str, there: &[&str]| name_for(label, |name| there.contains(&name));
        assert_eq!(of("Brother HL-L2350DW (Hall)", &[]), "Brother_HL-L2350DW_Hall");
        assert_eq!(of("Impresora ñandú", &[]), "Impresora_and");
        assert_eq!(of("打印机", &[]), "Printer");
        assert_eq!(of("-d", &[]), "d");
        assert_eq!(of("Hall", &["Hall", "Hall-2"]), "Hall-3");
        assert_eq!(of(&"a".repeat(300), &[&"a".repeat(127)]).len(), 124);
    }

    #[test]
    fn a_reason_is_read_with_and_without_how_bad_it_is() {
        let of = |reasons: &str| Trouble::all(reasons.split(','));
        assert_eq!(of("none"), []);
        assert_eq!(
            of("toner-low-warning, media-empty-error,media-needed,cups-ipp-conformance"),
            [Trouble::NoPaper, Trouble::LittleInk]
        );
        assert_eq!(of("offline-report"), [Trouble::Offline]);
        assert_eq!(unescape("Hall%20caf%C3%A9+1"), "Hall café+1");
    }
}
