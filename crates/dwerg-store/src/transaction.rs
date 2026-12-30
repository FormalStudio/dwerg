//! Something that changes what is installed, while it happens. It goes on when nobody listens.

use std::{
    fmt,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::Duration,
};

use async_channel::{Receiver, Sender};
use fspec_gate::Unseen;

use crate::{Change, EngineKind, Error, OfferId, Reach, SourceId};

/// What a transaction tells. The last one is [`Event::Ended`].
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// How far it is. It holds until the next one.
    Progress(Progress),
    /// It waits for [`Transaction::answer`] to exactly this question.
    Question(QuestionId, Question),
    /// It is over.
    Ended(Result<(), Error>),
}

/// How far a transaction is.
#[derive(Clone, Debug, PartialEq)]
pub struct Progress {
    /// What it works on, where that is one app.
    pub offer: Option<OfferId>,
    /// What it does.
    pub phase: Phase,
    /// How much of this phase is done, from 0 to 1, where that is known.
    pub done: Option<f64>,
    /// What it does it to: a package, a file.
    pub item: Option<String>,
    /// Whether [`Transaction::cancel`] works now. It does not while files of the system are being replaced.
    pub can_cancel: bool,
}

/// What a transaction does, in the order in which these can come.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Another one has to end first.
    Waiting,
    /// Finding out what is needed.
    Preparing,
    /// The user is asked for a password, by the polkit agent of the session.
    Authorizing,
    /// Fetching.
    Downloading,
    /// Building a package of the AUR.
    Building,
    /// Putting files into place.
    Installing,
    /// Taking files away.
    Removing,
    /// Writing it into the spec and publishing that.
    Recording,
}

/// Which question an answer is to. No two questions have the same, whichever transactions they are of. The default one is that
/// of no question.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct QuestionId(u64);

impl QuestionId {
    fn new() -> Self {
        static LAST: AtomicU64 = AtomicU64::new(0);
        Self(LAST.fetch_add(1, Ordering::Relaxed) + 1)
    }
}

/// What the user has to decide before it goes on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Question {
    /// Packages of the AUR are about to be built. Their scripts were written by a stranger and run as the user.
    Build(Vec<BuildScript>),
    /// What was built has something that acts once it is installed, before anybody starts it, and most of that as root. It can
    /// have been among the files of [`Question::Build`]: where it goes to was not. A yes is one to exactly these packages. They
    /// are built and not installed. It can come more than once.
    Built(Vec<BuiltPackage>),
}

/// A package that was built, with what of it gets the rights of root. A stranger wrote all of it. Characters that would hide
/// or reorder what is read are spelled out in every text, as in `\u{202e}`.
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
pub struct BuiltPackage {
    /// Its name.
    pub package: String,
    /// Its version.
    pub version: String,
    /// The name of its file.
    pub file: String,
    /// The hash of that file.
    pub hash: String,
    /// What gets the rights of root.
    pub items: Vec<BuiltItem>,
}

/// Something in a [`BuiltPackage`]. It has a text, or leads somewhere, or both: a link that starts a unit has the text of that
/// unit. With neither its size and its hash are what there is to show.
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
pub struct BuiltItem {
    /// Where it goes, from the root on.
    pub path: String,
    /// How it comes to those rights, in English.
    pub why: String,
    /// Its mode, as in `4755`.
    pub mode: String,
    /// Its owner, as in `root:root (0:0)`.
    pub owner: String,
    /// How many bytes it has, all of its files together.
    pub size: u64,
    /// Its hash in hex.
    pub sha256: String,
    /// Where it leads, if it is a link.
    pub link: Option<String>,
    /// What is in it, or in the unit that it starts, if that can be shown. Of a directory it is a list of its files, which can
    /// leave some out.
    pub text: Option<String>,
    /// For how many files of the directory `path` it stands, if it is not a single one.
    #[serde(default)]
    pub files: Option<u64>,
    /// Whether what is in it was among the files of [`Question::Build`]. Where it goes to was not.
    #[serde(default)]
    pub shown: bool,
}

/// What builds a package of the AUR.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuildScript {
    /// The package.
    pub package: String,
    /// Its files that can be shown, `PKGBUILD` first: a name, and what is in it. What hides or reorders text is spelled out as
    /// in [`BuiltPackage`].
    pub files: Vec<(String, String)>,
    /// Those that can not be read here and do not keep it from being built: whatever runs one of them is a line of what is
    /// shown, and it is built only from files with these hashes.
    pub not_text: Vec<NotText>,
    /// The names of those that are not text, are too long to be read, or are links.
    pub unreadable: Vec<String>,
}

/// A file of a [`BuildScript`] that nobody has read. It says so in English.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotText {
    /// Its name.
    pub name: String,
    /// How many bytes it has.
    pub size: u64,
    /// Its hash in hex.
    pub sha256: String,
}

impl fmt::Display for NotText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { name, size, sha256 } = self;
        write!(f, "{name} is not text and can not be read here ({size} bytes, SHA-256 {sha256})")
    }
}

impl BuiltPackage {
    /// What the gate says of a package, as the user can be shown it. A yes names all that the gate says, so whatever it comes to
    /// say more is an error here until it is shown as well.
    pub(crate) fn of(unseen: &Unseen) -> Self {
        let Unseen { package, version, file, hash, items } = unseen;
        let item = |it: &fspec_gate::Item| {
            let fspec_gate::Item { path, why, mode, owner, size, sha256, link, text, files, shown } = it.clone();
            BuiltItem { path, why, mode, owner, size, sha256, link, text, files, shown }
        };
        let (package, version) = (package.clone(), version.clone());
        Self { package, version, file: file.clone(), hash: hash.clone(), items: items.iter().map(item).collect() }
            .spelled()
    }

    /// The same, with every character spelled out that would have the user read something else than what is there.
    pub(crate) fn spelled(&self) -> Self {
        let line = |text: &String| spelled(text, &[]);
        let item = |it: &BuiltItem| BuiltItem {
            path: line(&it.path),
            why: line(&it.why),
            mode: line(&it.mode),
            owner: line(&it.owner),
            size: it.size,
            sha256: line(&it.sha256),
            link: it.link.as_ref().map(line),
            text: it.text.as_ref().map(|text| spelled(text, &['\n', '\t'])),
            files: it.files,
            shown: it.shown,
        };
        Self {
            package: line(&self.package),
            version: line(&self.version),
            file: line(&self.file),
            hash: line(&self.hash),
            items: self.items.iter().map(item).collect(),
        }
    }
}

impl BuildScript {
    /// Whether all of it can be shown, but for [`BuildScript::not_text`]. One where that is not so is never built. Which of its files run is known only to its
    /// `PKGBUILD`, a program: what `.SRCINFO` says of that is the word of the stranger who wrote both.
    pub fn is_shown(&self) -> bool {
        self.unreadable.is_empty() && self.files.iter().any(|(name, _)| name == "PKGBUILD")
    }

    /// The same, with every character spelled out that would have the user read something else than what is run.
    pub(crate) fn spelled(&self) -> Self {
        let line = |text: &String| spelled(text, &[]);
        let not_text = |it: &NotText| NotText { name: line(&it.name), size: it.size, sha256: line(&it.sha256) };
        Self {
            package: line(&self.package),
            files: self.files.iter().map(|(name, text)| (line(name), spelled(text, &['\n', '\t']))).collect(),
            not_text: self.not_text.iter().map(not_text).collect(),
            unreadable: self.unreadable.iter().map(line).collect(),
        }
    }

    /// Why it is not built, if it is not.
    pub(crate) fn refusal(&self) -> Option<Error> {
        let why = match &*self.unreadable {
            _ if self.is_shown() => return None,
            [] => "it has no PKGBUILD".to_owned(),
            [file] => format!("its file {file} can not be shown, and the build could run it"),
            [file, more @ ..] => {
                format!("its file {file} and {} more can not be shown, and the build could run them", more.len())
            }
        };
        Some(Error::Unsupported(format!("{} is not built: {why}", self.package)))
    }
}

/// A stranger's text with every character spelled out that hides or reorders what is read, or passes for a space, but for
/// these. No two texts become the same: a backslash that would begin one of these spellings is spelled out as well.
pub(crate) fn spelled(text: &str, keeps: &[char]) -> String {
    let mut said = String::with_capacity(text.len());
    for (at, c) in text.char_indices() {
        let is_spelling = c == '\\' && text[at..].starts_with("\\u{");
        if is_spelling || hides(c) && !keeps.contains(&c) {
            said.extend(c.escape_unicode());
        } else {
            said.push(c);
        }
    }
    said
}

/// Whether a character is not seen for what it is. These are the controls, the spaces but for the usual one, what Unicode calls
/// default ignorable or a format, and what has no picture of its own.
fn hides(c: char) -> bool {
    c.is_control()
        || c.is_whitespace() && c != ' '
        // The last two code points of every plane are noncharacters.
        || u32::from(c) & 0xfffe == 0xfffe
        || matches!(c, '\u{ad}' | '\u{34f}' | '\u{600}'..='\u{605}' | '\u{61c}' | '\u{6dd}' | '\u{70f}'
            | '\u{890}'..='\u{891}' | '\u{8e2}' | '\u{115f}'..='\u{1160}' | '\u{17b4}'..='\u{17b5}'
            | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}'
            | '\u{2800}' | '\u{3164}' | '\u{e000}'..='\u{f8ff}' | '\u{fdd0}'..='\u{fdef}' | '\u{fe00}'..='\u{fe0f}'
            | '\u{feff}' | '\u{ffa0}' | '\u{fff0}'..='\u{fffb}' | '\u{110bd}' | '\u{110cd}'
            | '\u{13430}'..='\u{1343f}' | '\u{1bca0}'..='\u{1bca3}' | '\u{1d159}' | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0000}'..='\u{e0fff}' | '\u{f0000}'..='\u{10ffff}')
}

/// How far a change of FormalSpec has come when it went well. The package managers know only the first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Outcome {
    /// It is on the machine, and in the spec with the others' if there is one.
    #[default]
    Applied,
    /// It is on the machine, and the commit in the spec waits here to be published.
    NotPushed,
    /// It is in the spec, and comes to the machine when an administrator applies that.
    Recorded,
}

/// The question that waits for its answer, if one does.
#[derive(Clone, Debug, Default)]
struct Asked(Arc<Mutex<Waiting>>);

#[derive(Debug, Default)]
struct Waiting {
    open: Option<(QuestionId, Sender<bool>)>,
    /// Nobody is there any more who could answer.
    is_alone: bool,
}

impl Asked {
    fn lock(&self) -> MutexGuard<'_, Waiting> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Begins a question. Its answer comes once, or never if nobody is there to give it.
    fn begin(&self) -> (QuestionId, Receiver<bool>) {
        let (id, (answer, answered)) = (QuestionId::new(), async_channel::bounded(1));
        let mut waiting = self.lock();
        waiting.open = (!waiting.is_alone).then_some((id, answer));
        (id, answered)
    }

    /// Answers the question that is open if it is this one, or whichever it is.
    fn answer(&self, id: Option<QuestionId>, yes: bool) -> bool {
        let is_it = |open: &mut (QuestionId, Sender<bool>)| id.is_none_or(|id| id == open.0);
        self.lock().open.take_if(is_it).is_some_and(|(_, answer)| answer.try_send(yes).is_ok())
    }
}

/// A transaction that is running. It goes on when this is dropped, and a question that nobody can answer any more is a no.
#[derive(Debug)]
pub struct Transaction {
    events: Receiver<Event>,
    asked: Asked,
    stop: Stop,
    engine: EngineKind,
    outcome: Arc<Mutex<Option<Outcome>>>,
    unpushed: Arc<AtomicBool>,
}

impl Transaction {
    /// What it tells, until it has ended.
    pub fn events(&self) -> &Receiver<Event> {
        &self.events
    }

    /// Answers a question that it asked, and says whether that counts. It does once, and only while this very question waits:
    /// one that comes late is never the answer to the next.
    pub fn answer(&self, question: QuestionId, yes: bool) -> bool {
        self.asked.answer(Some(question), yes)
    }

    /// Ends it if it still can, and says whether it does. Its last event tells what came of it: a program that was at its
    /// end already has still done its work.
    pub fn cancel(&self) -> bool {
        let accepted = self.stop.ask();
        if accepted {
            // One that waits for an answer waits no longer.
            self.asked.answer(None, false);
        }
        accepted
    }

    /// Which engine does it.
    pub fn engine(&self) -> EngineKind {
        self.engine
    }

    /// How far it came, once it has ended well.
    pub fn outcome(&self) -> Option<Outcome> {
        *self.outcome.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether a commit that it made in the spec waits here to be published, once it has ended. It can also after a failure,
    /// and beside [`Outcome::Recorded`].
    pub fn is_unpushed(&self) -> bool {
        self.unpushed.load(Ordering::Acquire)
    }

    /// Waits for its end and says yes to nothing.
    pub async fn finish(self) -> Result<(), Error> {
        while let Ok(event) = self.events.recv().await {
            match event {
                Event::Ended(result) => return result,
                Event::Question(id, _) => {
                    self.answer(id, false);
                }
                Event::Progress(_) => {}
            }
        }
        Err(Error::failed("dwerg-store", "the transaction ended without a word"))
    }

    /// Runs `work` on a thread of its own.
    pub(crate) fn start(engine: EngineKind, work: impl FnOnce(&Job) -> Result<(), Error> + Send + 'static) -> Self {
        let (tell, events) = async_channel::unbounded();
        let (asked, stop) = (Asked::default(), Stop::default());
        let unpushed = Arc::<AtomicBool>::default();
        let job = Job {
            tell: tell.clone(),
            asked: asked.clone(),
            stop: stop.clone(),
            changed: Mutex::default(),
            reached: Mutex::default(),
            commit: Mutex::default(),
            unpushed: unpushed.clone(),
            lists_moved: AtomicBool::default(),
            has_begun: AtomicBool::default(),
            touched: Mutex::default(),
        };
        let outcome = Arc::new(Mutex::new(None));
        let reached = outcome.clone();
        let spawned = thread::Builder::new().name("store-transaction".into()).spawn(move || {
            let result = work(&job);
            if result.is_ok() {
                *reached.lock().unwrap_or_else(PoisonError::into_inner) = Some(job.has_reached());
            }
            // A program that was told to end fails in its own words. That nobody knows what it did stays said.
            let is_unknown = |error: &Error| matches!(error, Error::Unknown(_));
            let result = result.map_err(|error| match error {
                error if is_unknown(&error) => error,
                Error::Partly { done, error } if is_unknown(&error) => Error::Partly { done, error },
                Error::Partly { done, .. } if job.stop.is_asked() => {
                    Error::Partly { done, error: Box::new(Error::Cancelled) }
                }
                _ if job.stop.is_asked() => Error::Cancelled,
                error => error,
            });
            let _ = job.tell.try_send(Event::Ended(result));
        });
        if let Err(error) = spawned {
            let _ = tell.try_send(Event::Ended(Err(Error::failed("dwerg-store", error))));
        }
        Self { events, asked, stop, engine, outcome, unpushed }
    }
}

impl Drop for Transaction {
    fn drop(&mut self) {
        *self.asked.lock() = Waiting { open: None, is_alone: true };
    }
}

/// The side of a transaction that does the work.
pub struct Job {
    tell: Sender<Event>,
    asked: Asked,
    stop: Stop,
    changed: Mutex<Option<OnChange>>,
    reached: Mutex<Outcome>,
    commit: Mutex<Option<String>>,
    unpushed: Arc<AtomicBool>,
    lists_moved: AtomicBool,
    has_begun: AtomicBool,
    touched: Mutex<Vec<Touched>>,
}

/// What a package manager does to something.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Comes,
    Goes,
    /// It is there in another version.
    Moves,
}

/// Exactly one thing that a package manager can change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Thing {
    Package(String),
    /// By its whole reference. An installation has one of these, whichever remote it is from.
    Flatpak {
        reach: Reach,
        remote: Option<String>,
        reference: String,
    },
}

impl Thing {
    fn is(&self, id: &OfferId) -> bool {
        match (self, &id.source) {
            (Self::Package(name), SourceId::Distro | SourceId::Aur) => *name == id.reference,
            (Self::Flatpak { reach, remote, reference }, SourceId::Flatpak(of)) => {
                *reach == of.reach && *reference == id.reference && remote.as_ref().is_none_or(|name| *name == of.name)
            }
            _ => false,
        }
    }
}

struct Touched {
    thing: Thing,
    step: Step,
    is_certain: bool,
}

type OnChange = Box<dyn FnMut() + Send>;

impl Job {
    /// Says how far it is.
    pub fn tell(&self, progress: Progress) {
        self.stop.lock().allowed = progress.can_cancel;
        let _ = self.tell.try_send(Event::Progress(progress));
    }

    /// Asks the user, and waits. No answer is a no.
    pub fn ask(&self, question: Question) -> Result<(), Error> {
        self.ask_and(question, || {})
    }

    fn ask_and(&self, question: Question, meanwhile: impl FnOnce()) -> Result<(), Error> {
        self.stop.lock().allowed = true;
        let (id, answered) = self.asked.begin();
        meanwhile();
        // Only now: a cancel from before had no question to answer, and the word of one from here on is received below.
        self.check()?;
        let _ = self.tell.try_send(Event::Question(id, question));
        match answered.recv_blocking() {
            Ok(true) => self.check(),
            _ => Err(Error::Cancelled),
        }
    }

    /// Waits until this gives something, which it does once no other transaction runs.
    pub(crate) fn wait_for<T>(&self, mut turn: impl FnMut() -> Result<Option<T>, Error>) -> Result<T, Error> {
        let mut told = false;
        loop {
            if let Some(turn) = turn()? {
                return Ok(turn);
            }
            if !told {
                self.tell(Progress { offer: None, phase: Phase::Waiting, done: None, item: None, can_cancel: true });
                told = true;
            }
            self.check()?;
            thread::sleep(Duration::from_millis(100));
        }
    }

    /// The point of no return. A cancel is accepted before it or refused after it, and an accepted one is an error here. It
    /// can be ended again once [`Job::tell`] says so.
    pub fn commit(&self) -> Result<(), Error> {
        let mut state = self.stop.lock();
        if state.asked {
            return Err(Error::Cancelled);
        }
        state.allowed = false;
        Ok(())
    }

    /// Says how far a part of the work came. The one that came the least far is what [`Transaction::outcome`] tells.
    pub fn reached(&self, outcome: Outcome) {
        let mut least = self.reached.lock().unwrap_or_else(PoisonError::into_inner);
        *least = (*least).max(outcome);
    }

    pub(crate) fn has_reached(&self) -> Outcome {
        *self.reached.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Says which commit in the spec it became, by which it can be taken back.
    pub(crate) fn committed(&self, commit: Option<String>) {
        *self.commit.lock().unwrap_or_else(PoisonError::into_inner) = commit;
    }

    pub(crate) fn commit_made(&self) -> Option<String> {
        self.commit.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Says that a commit in the spec could not be published.
    pub(crate) fn unpushed(&self) {
        self.unpushed.store(true, Ordering::Release);
    }

    /// Says that what comes now fetches the lists of the repositories, so that all of them are read again at the end, however
    /// it ends.
    pub(crate) fn moves_lists(&self) {
        self.lists_moved.store(true, Ordering::Release);
    }

    pub(crate) fn has_moved_lists(&self) -> bool {
        self.lists_moved.load(Ordering::Acquire)
    }

    /// Says that a program runs from now on that can change the machine.
    pub(crate) fn begun(&self) {
        self.has_begun.store(true, Ordering::Release);
    }

    pub(crate) fn has_begun(&self) -> bool {
        self.has_begun.load(Ordering::Acquire)
    }

    /// Says what a package manager did to something, so that it is told apart from what somebody else changes at the same
    /// time. `is_certain` is whether it said so of its own work, and not only that it was about to.
    pub(crate) fn touches(&self, thing: Thing, step: Step, is_certain: bool) {
        self.touched.lock().unwrap_or_else(PoisonError::into_inner).push(Touched { thing, step, is_certain });
    }

    /// Whether this is a change that the transaction made, and whether that is certain. It is none if nothing says so.
    pub(crate) fn made(&self, change: &Change) -> Option<bool> {
        let step = match (&change.before, &change.after) {
            (None, _) => Step::Comes,
            (_, None) => Step::Goes,
            _ => Step::Moves,
        };
        // One that is replaced can go first and come then.
        let is_step = |it: &Touched| it.step == step || step == Step::Moves && it.step == Step::Comes;
        let touched = self.touched.lock().unwrap_or_else(PoisonError::into_inner);
        touched.iter().filter(|it| it.thing.is(&change.id) && is_step(it)).map(|it| it.is_certain).max()
    }

    /// Says that a part of the work is on the machine now, whatever becomes of the rest.
    pub fn changed(&self) {
        if let Some(how) = self.changed.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
            how();
        }
    }

    pub(crate) fn on_change(&self, how: impl FnMut() + Send + 'static) {
        *self.changed.lock().unwrap_or_else(PoisonError::into_inner) = Some(Box::new(how));
    }

    /// An error once the user has ended it.
    pub fn check(&self) -> Result<(), Error> {
        if self.stop.is_asked() { Err(Error::Cancelled) } else { Ok(()) }
    }

    /// Has a cancel do this from now on, until what is returned is dropped.
    pub(crate) fn on_cancel(&self, how: impl FnMut() + Send + 'static) -> Stoppable<'_> {
        let mut state = self.stop.lock();
        state.how = Some(Box::new(how));
        if state.asked {
            state.run();
        }
        drop(state);
        Stoppable(&self.stop)
    }
}

/// How a transaction is ended from outside.
#[derive(Clone, Default)]
struct Stop(Arc<Mutex<StopState>>);

#[derive(Default)]
struct StopState {
    asked: bool,
    allowed: bool,
    how: Option<Box<dyn FnMut() + Send>>,
}

impl StopState {
    fn run(&mut self) {
        if let Some(how) = &mut self.how {
            how();
        }
    }
}

impl std::fmt::Debug for Stop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Stop").field("asked", &self.is_asked()).finish()
    }
}

impl Stop {
    fn lock(&self) -> MutexGuard<'_, StopState> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn is_asked(&self) -> bool {
        self.lock().asked
    }

    fn ask(&self) -> bool {
        let mut state = self.lock();
        if state.allowed && !state.asked {
            state.asked = true;
            state.run();
        }
        state.asked
    }
}

/// While it is there, a cancel does something.
pub(crate) struct Stoppable<'a>(&'a Stop);

impl Drop for Stoppable<'_> {
    fn drop(&mut self) {
        self.0.lock().how = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job() -> (Transaction, Job) {
        let (tell, events) = async_channel::unbounded();
        let (asked, stop) = (Asked::default(), Stop::default());
        let job = Job {
            tell,
            asked: asked.clone(),
            stop: stop.clone(),
            changed: Mutex::default(),
            reached: Mutex::default(),
            commit: Mutex::default(),
            unpushed: Arc::default(),
            lists_moved: AtomicBool::default(),
            has_begun: AtomicBool::default(),
            touched: Mutex::default(),
        };
        let (outcome, unpushed) = (Arc::default(), Arc::default());
        (Transaction { events, asked, stop, engine: EngineKind::Direct, outcome, unpushed }, job)
    }

    /// How long anything here is waited for, so that a test that would wait for ever fails.
    const LIMIT: Duration = Duration::from_secs(10);

    fn next(transaction: &Transaction) -> Event {
        let began = std::time::Instant::now();
        loop {
            if let Ok(event) = transaction.events().try_recv() {
                return event;
            }
            assert!(began.elapsed() < LIMIT, "nothing more is told");
            thread::sleep(Duration::from_millis(1));
        }
    }

    /// Asks two questions on a thread of its own, and sends what became of each.
    fn asks_twice(job: Job) -> std::sync::mpsc::Receiver<Result<(), Error>> {
        let (tell, told) = std::sync::mpsc::channel();
        thread::spawn(move || {
            for question in [Question::Build(Vec::new()), Question::Built(Vec::new())] {
                let _ = tell.send(job.ask(question));
            }
        });
        told
    }

    #[test]
    fn a_late_answer_to_one_question_is_none_to_the_next() {
        let (transaction, job) = job();
        let told = asks_twice(job);
        let Event::Question(build, Question::Build(_)) = next(&transaction) else { unreachable!("it asks") };
        assert!(!transaction.answer(QuestionId::default(), true), "that is no question");
        assert!(transaction.answer(build, true) && !transaction.answer(build, true), "it is answered once");
        assert_eq!(told.recv_timeout(LIMIT), Ok(Ok(())));
        let Event::Question(built, Question::Built(_)) = next(&transaction) else { unreachable!("it asks again") };
        assert!(!transaction.answer(build, true), "that was the first one");
        assert!(told.recv_timeout(Duration::from_millis(200)).is_err(), "it still waits");
        assert!(transaction.answer(built, false));
        assert_eq!(told.recv_timeout(LIMIT), Ok(Err(Error::Cancelled)));
    }

    #[test]
    fn a_question_that_nobody_can_answer_any_more_is_a_no() {
        let (transaction, job) = job();
        let told = asks_twice(job);
        let _ = next(&transaction);
        drop(transaction);
        for _ in 0..2 {
            assert_eq!(told.recv_timeout(LIMIT), Ok(Err(Error::Cancelled)), "it would wait for ever");
        }
    }

    #[test]
    fn a_cancel_while_a_question_begins_is_not_lost() {
        let (transaction, job) = job();
        let (told, ended) = std::sync::mpsc::channel();
        thread::spawn(move || {
            let asked = job.ask_and(Question::Build(Vec::new()), || assert!(transaction.cancel()));
            let _ = told.send(asked);
        });
        assert_eq!(ended.recv_timeout(Duration::from_secs(5)), Ok(Err(Error::Cancelled)), "it would wait for ever");
    }

    #[test]
    fn a_cancel_is_accepted_before_the_point_of_no_return_or_refused_after_it() {
        let progress =
            |can_cancel| Progress { offer: None, phase: Phase::Downloading, done: None, item: None, can_cancel };
        let (transaction, before) = job();
        before.tell(progress(true));
        assert!(transaction.cancel() && transaction.cancel());
        assert_eq!(before.commit(), Err(Error::Cancelled));
        let (transaction, after) = job();
        after.tell(progress(true));
        assert_eq!(after.commit(), Ok(()));
        assert!(!transaction.cancel());
        assert_eq!(after.check(), Ok(()));
    }

    #[test]
    fn what_was_done_in_spite_of_a_cancel_is_done() {
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let transaction = Transaction::start(EngineKind::Direct, move |job| {
            job.tell(Progress { offer: None, phase: Phase::Downloading, done: None, item: None, can_cancel: true });
            let _ = wait.recv_timeout(LIMIT);
            Ok(())
        });
        assert!(matches!(next(&transaction), Event::Progress(_)));
        assert!(transaction.cancel());
        let _ = go.send(());
        assert_eq!(next(&transaction), Event::Ended(Ok(())));
        assert_eq!(transaction.outcome(), Some(Outcome::Applied));
    }

    #[test]
    fn a_script_with_a_part_that_can_not_be_shown_is_not_built() {
        let file = |name: &str, text: &str| (name.to_owned(), text.to_owned());
        let of = |files: Vec<_>, unreadable: &[&str]| {
            let unreadable = unreadable.iter().map(|&name| name.to_owned()).collect();
            let script = BuildScript { package: "a".into(), files, not_text: Vec::new(), unreadable };
            let refusal = script.refusal().map(|error| error.to_string());
            assert_eq!(script.is_shown(), refusal.is_none());
            refusal
        };
        // The summary does not say what the PKGBUILD has run, or is not there.
        let build = || file("PKGBUILD", "install=logo.png");
        let summary = file(".SRCINFO", "pkgbase = a\n");
        assert_eq!(of(vec![build(), summary.clone()], &[]), None);
        for files in [vec![build(), summary], vec![build()]] {
            let why = of(files, &["logo.png"]).unwrap_or_default();
            assert!(why.starts_with("a is not built: its file logo.png can not be shown"), "{why}");
        }
        assert!(of(vec![build()], &["b", "c", "d"]).is_some_and(|why| why.contains("its file b and 2 more")));
        assert!(of(Vec::new(), &["PKGBUILD"]).is_some() && of(Vec::new(), &[]).is_some());
    }

    #[test]
    fn what_is_not_seen_for_what_it_is_is_spelled_out() {
        // One of each sort: joiners, selectors, fillers, spaces, reordering, tags, and what has no picture.
        for hidden in [
            '\0',
            '\r',
            '\u{7f}',
            '\u{85}',
            '\u{a0}',
            '\u{ad}',
            '\u{34f}',
            '\u{61c}',
            '\u{115f}',
            '\u{17b4}',
            '\u{180b}',
            '\u{180e}',
            '\u{2003}',
            '\u{200b}',
            '\u{200d}',
            '\u{200f}',
            '\u{2028}',
            '\u{202e}',
            '\u{202f}',
            '\u{2060}',
            '\u{2066}',
            '\u{206f}',
            '\u{2800}',
            '\u{3000}',
            '\u{3164}',
            '\u{e000}',
            '\u{fe00}',
            '\u{fe0f}',
            '\u{feff}',
            '\u{ffa0}',
            '\u{fff9}',
            '\u{1d159}',
            '\u{1d173}',
            '\u{e0001}',
            '\u{e0100}',
            '\u{10fffd}',
        ] {
            assert_eq!(spelled(&format!("a{hidden}b"), &['\n', '\t']), format!("a\\u{{{:x}}}b", u32::from(hidden)));
        }
        let ends = (0..=0x10u32).flat_map(|plane| [plane << 16 | 0xfffe, plane << 16 | 0xffff]);
        let none: Vec<char> = ('\u{fdd0}'..='\u{fdef}').chain(ends.filter_map(char::from_u32)).collect();
        assert_eq!(none.len(), 66);
        for hidden in none {
            assert_eq!(spelled(&format!("a{hidden}z"), &[]), format!("a\\u{{{:x}}}z", u32::from(hidden)));
        }
        let plain = "a = \"$b\" \\\n\t'é 漢 🙂' \\n \\u202e \\\\";
        assert_eq!(spelled(plain, &['\n', '\t']), plain);
    }

    #[test]
    fn no_two_texts_look_the_same() {
        let alike = ["\u{202e}", r"\u{202e}", r"\\u{202e}", "\\\u{202e}", r"\u{5c}u{202e}", r"\u{5c}\u{202e}"];
        let shown: std::collections::BTreeSet<_> = alike.iter().map(|text| spelled(text, &[])).collect();
        assert_eq!(shown.len(), alike.len(), "{shown:?}");
        assert_eq!((&*spelled(alike[0], &[]), &*spelled(alike[1], &[])), (r"\u{202e}", r"\u{5c}u{202e}"));
    }
}
