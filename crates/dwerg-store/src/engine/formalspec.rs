//! FormalSpec: `fspec app` writes an app into the spec, applies that and publishes it. It says what it does on a socket of
//! its own, which is read here.

use std::{
    fs,
    io::{self, BufRead, BufReader, ErrorKind},
    os::unix::{fs::MetadataExt, net::UnixStream},
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use rustix::{
    net::{self, AddressFamily, SocketAddrUnix, SocketFlags, SocketType},
    process::{Pid, Signal, kill_process_group},
};
use serde::Deserialize;

use crate::{
    App, AppId, BuildScript, BuiltPackage, Engine, EngineKind, Environment, Error, Icon, Job, Kind, Listing, NotText,
    Offer, OfferId, Outcome, Phase, Place, Preferences, Progress, Question, Reach, Record, RemoteId, Removal, Scope,
    SourceId, SpecEntry, StoreList,
    environment::tail,
    program,
    sources::{
        alpm::is_name,
        aur::Aur,
        flatpak::{is_whole, is_word, remotes},
    },
};

/// The engine for a machine that has a spec.
pub struct FormalSpec {
    environment: Arc<Environment>,
    aur: Arc<Aur>,
    age: Arc<Age>,
    spec: PathBuf,
    file: Option<String>,
    list: StoreList,
}

/// Whether the `fspec` of the machine is new enough, or why nobody knows, and which file that was found of. Another file
/// there is asked anew.
#[derive(Default)]
pub struct Age(Mutex<Option<(FileId, Result<(), Error>)>>);

#[derive(PartialEq, Eq)]
struct FileId {
    path: PathBuf,
    device: u64,
    inode: u64,
    size: u64,
    /// Of the inode, which a program that is written over in its place can not keep, as it can the time of its content.
    changed: (i64, i64),
}

/// Its help comes from nothing but itself, so silence is no work.
const HELP: Duration = Duration::from_secs(10);

/// The newest thing that the store asks of `fspec app install`. One that has it has all the rest. One without it installs
/// what was built from the AUR and asks nobody.
const NEWEST: &str = "--approve-built";

/// Why a machine has no engine for a spec.
pub enum NoSpec {
    /// It has no spec, or no FormalSpec.
    None(Error),
    /// It has one that can not be used.
    Broken(Error),
}

/// A line of `fspec app managed --json`.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Managed {
    state: String,
    declared: Option<String>,
    file: Option<String>,
    list: Option<String>,
    reason: Option<String>,
}

/// What `fspec app where --json` says.
#[derive(Deserialize)]
struct Where {
    file: String,
    r#for: String,
    list: String,
    exists: bool,
    /// Whether an entry in that list reaches the machine.
    loaded: Option<bool>,
    reason: Option<String>,
}

impl Where {
    fn reach(&self) -> Result<Reach, Error> {
        match &*self.r#for {
            "machine" => Ok(Reach::Machine),
            "user" => Ok(Reach::User),
            other => Err(Error::failed("fspec", format!("it knows a list for {other:?}"))),
        }
    }
}

/// What `fspec app review --json` says.
#[derive(Deserialize)]
struct Review {
    review: String,
    listed: bool,
    changed: bool,
    packages: Vec<Reviewed>,
}

#[derive(Deserialize)]
struct Reviewed {
    base: String,
    names: Vec<String>,
    files: Vec<ReviewedFile>,
    /// What this machine built from them and did not install.
    #[serde(default)]
    built: Vec<ReviewedBuild>,
}

#[derive(Deserialize)]
struct ReviewedFile {
    path: String,
    text: Option<String>,
    size: Option<u64>,
    sha256: Option<String>,
}

#[derive(Clone, PartialEq, Deserialize)]
struct ReviewedBuild {
    /// What stands for a yes to it.
    approve: String,
    #[serde(flatten)]
    package: BuiltPackage,
}

/// What the user has said yes to in a transaction.
#[derive(Default)]
struct Approved {
    review: String,
    scripts: Vec<BuildScript>,
    built: Vec<ReviewedBuild>,
}

impl Approved {
    fn arguments(&self) -> Vec<String> {
        let built = self.built.iter().flat_map(|it| ["--approve-built".into(), it.approve.clone()]);
        ["--approve".into(), self.review.clone()].into_iter().chain(built).collect()
    }
}

/// Why a change was not made.
struct Refused {
    error: Error,
    lacks: Option<Lacks>,
}

/// What it lacks a yes to.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Lacks {
    Files,
    Built,
}

impl From<Error> for Refused {
    fn from(error: Error) -> Self {
        Self { error, lacks: None }
    }
}

impl From<Refused> for Error {
    fn from(refused: Refused) -> Self {
        refused.error
    }
}

/// A line of `fspec search --json`.
#[derive(Deserialize)]
struct Hit {
    id: String,
    name: String,
    version: Option<String>,
    icon: Option<PathBuf>,
    description: Option<String>,
    installable: bool,
}

/// How many it is asked for.
const FOUND: &str = "60";

/// What `--detach` answers.
#[derive(Deserialize)]
struct Started {
    op: String,
}

/// A line of the stream, and what `fspec app result --json` says.
#[derive(Deserialize)]
struct Line {
    v: u32,
    op: Option<Operation>,
}

/// An operation, of which each line has the whole.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
struct Operation {
    pid: i32,
    state: String,
    phase: String,
    scope: Option<String>,
    progress: Option<Share>,
    item: Option<String>,
    error: Option<String>,
    /// Whether a signal still ends it with nothing changed.
    cancellable: bool,
    outcome: Option<Ended>,
}

/// How it ended.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
struct Ended {
    state: String,
    commit: Option<String>,
    pushed: Option<bool>,
    code: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
struct Share {
    done: f64,
    total: f64,
}

impl FormalSpec {
    /// That of a machine, if it has one.
    pub fn new(
        environment: Arc<Environment>,
        aur: Arc<Aur>,
        age: Arc<Age>,
        preferences: &Preferences,
    ) -> Result<Self, NoSpec> {
        let none = || NoSpec::None(Error::Unsupported("this computer has no FormalSpec configuration".into()));
        let spec = environment.spec.clone().ok_or_else(none)?;
        environment.program("fspec").map_err(NoSpec::None)?;
        if !spec.is_file() {
            return Err(NoSpec::Broken(Error::Spec(format!("there is no spec at {}", spec.display()))));
        }
        Ok(Self { environment, aur, age, spec, file: preferences.spec_file.clone(), list: preferences.spec_list })
    }

    /// What `fspec` is given for a verb of `fspec app`.
    fn plain(&self, verb: &str) -> Vec<String> {
        vec!["--spec".into(), self.spec.to_string_lossy().into_owned(), "app".into(), verb.into()]
    }

    /// The same, with where the entry goes.
    fn arguments(&self, verb: &str) -> Vec<String> {
        self.arguments_for(verb, self.file.as_deref())
    }

    fn arguments_for(&self, verb: &str, file: Option<&str>) -> Vec<String> {
        let mut arguments = self.plain(verb);
        if let Some(file) = file {
            arguments.extend(["--file".into(), file.into()]);
        }
        let list = match self.list {
            StoreList::Automatic => None,
            StoreList::Machine => Some("machine"),
            StoreList::User => Some("user"),
        };
        if let Some(list) = list {
            arguments.extend(["--for".into(), list.into()]);
        }
        arguments
    }

    /// Refuses a program that is too old. Its help says it without a look at the spec. That it could not say it stays the
    /// answer too, until somebody asks `again`.
    fn new_enough(&self, again: bool) -> Result<(), Error> {
        let path = self.environment.program("fspec")?;
        let about = path.metadata().map_err(|error| Error::failed("fspec", error))?;
        let file = FileId {
            path,
            device: about.dev(),
            inode: about.ino(),
            size: about.size(),
            changed: (about.ctime(), about.ctime_nsec()),
        };
        // Kept for as long as it is asked: who comes meanwhile waits for the same answer.
        let mut kept = self.age.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((of, answer)) = &*kept
            && *of == file
            && (!again || matches!(answer, Ok(()) | Err(Error::OldFormalSpec)))
        {
            return answer.clone();
        }
        let mut arguments = self.plain("install");
        arguments.push("--help".into());
        let answer = match self.hear(None, &arguments, self.environment.patience.min(HELP)) {
            Ok(said) if said.code == Some(0) => {
                let has_it = said.stdout.contains(NEWEST) || said.stderr.contains(NEWEST);
                if has_it { Ok(()) } else { Err(Error::OldFormalSpec) }
            }
            Ok(said) if knows_no_such_thing(&said) => Err(Error::OldFormalSpec),
            Ok(said) => Err(in_its_words(Error::failed("fspec", tail(&said.stderr)))),
            Err(error) => Err(error),
        };
        *kept = Some((file, answer.clone()));
        answer
    }

    fn hear(&self, job: Option<&Job>, arguments: &[String], patience: Duration) -> Result<program::Answer, Error> {
        let mut command = self.environment.command("fspec")?;
        command.args(arguments);
        program::hear(job, "fspec", command, patience)
    }

    /// What it answers. An error still has its own words, but for the one that it is too old, which only all of them tell.
    fn answer(&self, job: Option<&Job>, arguments: &[String], patience: Duration) -> Result<String, Error> {
        let said = self.hear(job, arguments, patience)?;
        match said.code {
            Some(0) => Ok(said.stdout),
            _ if knows_no_such_thing(&said) => Err(Error::OldFormalSpec),
            _ => Err(Error::failed("fspec", tail(&said.stderr))),
        }
    }

    fn ask(&self, arguments: &[String]) -> Result<String, Error> {
        self.new_enough(false)?;
        self.answer(None, arguments, self.environment.patience).map_err(in_its_words)
    }

    /// Where an entry goes that is written into this file, or into the one that is chosen.
    fn asked_where(&self, file: Option<&str>) -> Result<Where, Error> {
        let mut arguments = self.arguments_for("where", file.or(self.file.as_deref()));
        arguments.push("--json".into());
        serde_json::from_str(self.ask(&arguments)?.trim()).map_err(|error| Error::failed("fspec", error))
    }

    /// What FormalSpec calls an offer, or why it can not have it. It installs Flatpaks for the whole machine.
    fn id(&self, offer: &OfferId) -> Result<String, Error> {
        let no = |why: String| Err(Error::Unsupported(why));
        match &offer.source {
            SourceId::Distro | SourceId::Aur if !is_name(&offer.reference) => {
                Err(Error::NotFound(offer.reference.clone()))
            }
            SourceId::Distro => Ok(format!("pacman:{}", offer.reference)),
            SourceId::Aur => Ok(format!("aur:{}", offer.reference)),
            SourceId::Flatpak(remote) => {
                if !is_whole(&offer.reference) || !is_word(&remote.name) {
                    return Err(Error::NotFound(offer.reference.clone()));
                }
                let Some(reference) = offer.reference.strip_prefix("app/") else {
                    return no(format!("{} is no app, and FormalSpec installs only apps of Flatpak", offer.name()));
                };
                if remote.name == "flathub" {
                    let usual = format!("{}/{}/stable", offer.name(), self.environment.arch);
                    return Ok(format!("flatpak:{}", if reference == usual { offer.name() } else { reference }));
                }
                // It adds a remote only from a file that names its key, and nobody here knows where that is.
                let of_machine =
                    |it: &crate::sources::flatpak::Remote| it.name == remote.name && it.reach == Reach::Machine;
                if !remotes(&self.environment)?.iter().any(of_machine) {
                    let name = &remote.name;
                    return no(format!("FormalSpec installs for everybody, and only this user has the remote {name}"));
                }
                Ok(format!("flatpak:{}:{reference}", remote.name))
            }
        }
    }

    /// Asks who manages these. There is an answer for each, in their order.
    fn managed(&self, ids: &[String]) -> Result<Vec<Managed>, Error> {
        let mut arguments = self.arguments("managed");
        arguments.extend(ids.iter().cloned());
        arguments.push("--json".into());
        let said = self.ask(&arguments)?;
        let lines: Result<Vec<Managed>, _> = said.lines().map(serde_json::from_str).collect();
        let lines = lines.map_err(|error| Error::failed("fspec", error))?;
        if lines.len() != ids.len() {
            return Err(Error::failed("fspec", "it did not say of every app who manages it"));
        }
        Ok(lines)
    }

    /// Who removes and updates an installed app, and what the spec calls it when FormalSpec does.
    fn owner(&self, offer: &OfferId, said: Managed) -> Result<(Removal, Option<String>), Error> {
        match (&*said.state, said.declared, said.file) {
            ("here", Some(declared), _) => {
                let there = offer_of(&declared, &self.environment.arch);
                if !there.is_some_and(|there| there.is_same(offer)) {
                    let why = format!("the spec has {declared}, which is another {}", offer.name());
                    return Err(Error::Unsupported(why));
                }
                Ok((Removal::FormalSpec, Some(declared)))
            }
            ("elsewhere", _, Some(file)) => {
                let list = said.list.map(|list| format!(" ({list})")).unwrap_or_default();
                Ok((Removal::Declared(format!("{file}{list}")), None))
            }
            ("unmanaged", ..) => Ok((Removal::Unmanaged, None)),
            _ => {
                let why = said.reason.unwrap_or_else(|| "fspec did not say who manages it".into());
                Err(Error::Spec(format!("{}: {why}", offer.name())))
            }
        }
    }

    /// The same for several, in their order, from one look at the spec.
    fn owners(&self, offers: &[OfferId]) -> Vec<Result<(Removal, Option<String>), Error>> {
        // It never touches the user's own installation, whatever the spec has for the machine.
        let is_own =
            |offer: &OfferId| matches!(&offer.source, SourceId::Flatpak(remote) if remote.reach == Reach::User);
        let ids: Vec<_> = offers.iter().map(|it| if is_own(it) { Ok(None) } else { self.id(it).map(Some) }).collect();
        let asked: Vec<_> = ids.iter().filter_map(|id| id.as_ref().ok()?.clone()).collect();
        let said = if asked.is_empty() { Ok(Vec::new()) } else { self.managed(&asked) };
        let mut said = said.map(Vec::into_iter);
        let owner = |(offer, id): (&OfferId, Result<Option<String>, Error>)| {
            if id?.is_none() {
                return Ok((Removal::Unmanaged, None));
            }
            let said = said.as_mut().map_err(|error| error.clone())?;
            self.owner(offer, said.next().unwrap_or_default())
        };
        offers.iter().zip(ids).map(owner).collect()
    }

    /// What these are called in the list that the store writes, or why they can not be changed there.
    fn listed(&self, offers: &[OfferId]) -> Vec<Result<String, Error>> {
        let name = |offer: &OfferId, owner| match owner {
            (Removal::FormalSpec, Some(id)) => Ok(id),
            (Removal::Declared(file), _) => {
                Err(Error::Unsupported(format!("{} is declared in {file}, and is changed there", offer.name())))
            }
            _ => Err(Error::Unsupported(format!(
                "{} was installed outside of the spec, and FormalSpec leaves it alone",
                offer.name()
            ))),
        };
        offers.iter().zip(self.owners(offers)).map(|(offer, owner)| name(offer, owner?)).collect()
    }

    /// Shows the user the scripts of a package of the AUR and what waits built, without what they have said yes to already, and
    /// returns whether there was any.
    fn approval(&self, job: &Job, offer: &OfferId, id: &str, approved: &mut Approved) -> Result<bool, Error> {
        job.tell(Progress {
            offer: Some(offer.clone()),
            phase: Phase::Preparing,
            done: None,
            item: Some(offer.name().to_owned()),
            can_cancel: true,
        });
        let mut arguments = self.arguments("review");
        arguments.extend([id.into(), "--json".into()]);
        // It fetches the scripts of everything that would be built, which can take long.
        let said = self.answer(Some(job), &arguments, self.environment.silence).map_err(in_its_words)?;
        let review: Review = serde_json::from_str(&said).map_err(|error| Error::failed("fspec", error))?;
        let mut built: Vec<ReviewedBuild> = Vec::new();
        for one in review.packages.iter().flat_map(|it| &it.built) {
            if !built.contains(one) {
                built.push(one.clone());
            }
        }
        if review.listed && !review.changed && built.is_empty() {
            return Err(Error::Spec(format!("the spec already has the newest {}", offer.name())));
        }
        let names: Vec<_> = review.packages.iter().flat_map(|it| it.names.clone()).collect();
        let script = |it: Reviewed| {
            let mut script =
                BuildScript { package: it.base, files: Vec::new(), not_text: Vec::new(), unreadable: Vec::new() };
            for ReviewedFile { path, text, size, sha256 } in it.files {
                let runs = path == "PKGBUILD" || path.ends_with(".install");
                match (text, size, sha256) {
                    (Some(text), ..) if !text.contains('\0') => script.files.push((path, text)),
                    (None, Some(size), Some(sha256)) if !runs => {
                        script.not_text.push(NotText { name: path, size, sha256 });
                    }
                    _ => script.unreadable.push(path),
                }
            }
            script
        };
        let mut scripts: Vec<BuildScript> = Vec::new();
        for script in review.packages.into_iter().map(script) {
            // Hosts of two distributions can build the same files with other needs, and the user reads files. It is the files
            // that are compared, not how they look.
            if !scripts.contains(&script) {
                scripts.push(script);
            }
        }
        if scripts.is_empty() {
            return Err(Error::failed("fspec", format!("it showed nothing of {}", offer.name())));
        }
        let shown_scripts: Vec<_> = scripts.iter().map(BuildScript::spelled).collect();
        if let Some(refusal) = shown_scripts.iter().find_map(BuildScript::refusal) {
            return Err(refusal);
        }
        let mut is_new = false;
        if approved.review != review.review || approved.scripts != scripts {
            job.ask(Question::Build(shown_scripts))?;
            is_new = true;
        }
        let unseen: Vec<_> =
            built.iter().filter(|it| !approved.built.contains(it)).map(|it| it.package.spelled()).collect();
        if !unseen.is_empty() {
            job.ask(Question::Built(unseen))?;
            is_new = true;
        }
        *approved = Approved { review: review.review, scripts, built };
        // Without it the package would look like one of the distribution until the next refresh.
        let names: Vec<_> = names.iter().map(String::as_str).collect();
        if let Err(error) = self.aur.info(&names).and_then(|infos| self.aur.remember(infos, true)) {
            tracing::warn!("{error}");
        }
        Ok(is_new)
    }

    /// Installs or updates an app. Without a yes to exactly these files fspec builds nothing of the AUR, also when the spec has
    /// had them before. What a build made that gets the rights of root needs one of its own, once it is there to be shown.
    fn bring(&self, job: &Job, offer: &OfferId, verb: &str, id: String) -> Result<(), Error> {
        let is_aur = offer.source == SourceId::Aur;
        let (mut approved, mut have_moved) = (Approved::default(), false);
        let mut last: Option<Refused> = None;
        loop {
            let mut arguments = self.arguments(verb);
            if is_aur {
                let is_new = self.approval(job, offer, &id, &mut approved)?;
                // It would only build and refuse the same again.
                if let Some(refused) = last.filter(|it| it.lacks == Some(Lacks::Built) && !is_new) {
                    return Err(refused.error);
                }
                arguments.extend(approved.arguments());
            }
            arguments.push(id.clone());
            match self.change(job, Some(offer), arguments, false) {
                Err(refused) if is_aur && refused.lacks == Some(Lacks::Built) => last = Some(refused),
                // The files, or what the spec has of them, moved between the yes and the build. The new ones are shown, once.
                Err(refused) if is_aur && refused.lacks == Some(Lacks::Files) && !have_moved => {
                    (have_moved, last) = (true, Some(refused));
                }
                result => return result.map_err(Error::from),
            }
        }
    }

    /// Starts a change, and returns what it is called. Its launcher waits for it only so long, and it goes on without: then
    /// nobody knows what it does.
    fn launch(&self, job: &Job, arguments: &[String]) -> Result<String, Error> {
        job.begun();
        let said = match self.answer(None, arguments, self.environment.patience) {
            Ok(said) => said,
            Err(Error::TimedOut(_)) => return Err(Error::Unknown("fspec did not say that it began".into())),
            Err(Error::Failed { said, .. }) if is_unheard(&said) || self.is_at_work() => {
                return Err(Error::Unknown(said));
            }
            Err(error) => return Err(in_its_words(error)),
        };
        let started = serde_json::from_str::<Started>(said.trim()).ok().map(|started| started.op);
        // It is the name of a file.
        let unnamed = || Error::Unknown("fspec did not say which operation it began".into());
        started.filter(|op| is_word(op)).ok_or_else(unnamed)
    }

    /// Follows an operation to its end.
    fn end_of(&self, job: &Job, folder: &Path, op: &str, mut told: impl FnMut(&Operation)) -> Result<Operation, Error> {
        let socket = folder.join(format!("{op}.sock"));
        let mut quiet = Quiet::new(self.environment.silence_of_a_build());
        while !quiet.is_over() {
            match connect(&socket) {
                Ok(stream) => {
                    if let Some(operation) = follow(job, stream, &mut quiet, &mut told) {
                        return Ok(operation);
                    }
                }
                Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused) => {}
                // Those who came before were not let in yet, and what it says of itself comes from there too.
                Err(error) if error.kind() == ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                }
                Err(error) => return Err(Error::failed("fspec", error)),
            }
            // It ended before anybody looked, died, or cut off who read too slowly. It wrote down which.
            let operation = self.result(op)?;
            if operation.state != "running" {
                return Ok(operation);
            }
            quiet.hears(&operation);
            std::thread::sleep(Duration::from_millis(100));
        }
        Err(Error::failed("fspec", "it says nothing new any more, and may still be at work"))
    }

    /// Starts a change and follows it to its end.
    fn change(
        &self,
        job: &Job,
        offer: Option<&OfferId>,
        mut arguments: Vec<String>,
        removes: bool,
    ) -> Result<(), Refused> {
        let tell = |phase, done, item, can_cancel| {
            job.tell(Progress { offer: offer.cloned(), phase, done, item, can_cancel });
        };
        tell(Phase::Preparing, None, None, true);
        // Known before it runs: afterwards there would be a change that nobody can follow.
        let folder = PathBuf::from(self.ask(&["activity".into(), "--dir".into()])?.trim());
        if !folder.is_absolute() {
            return Err(Error::failed("fspec", "it did not say where it tells what it does").into());
        }
        // Until it says who it is nobody can end it.
        job.commit()?;
        arguments.push("--detach".into());
        let op = self.launch(job, &arguments)?;
        let operation = self.end_of(job, &folder, &op, |operation| {
            let share = operation.progress.filter(|share| share.total > 0.);
            let done = share.map(|share| (share.done / share.total).clamp(0., 1.));
            tell(phase(operation, removes), done, operation.item.clone(), operation.cancellable);
        });
        // It was begun, so that nobody hears of its end is no word on what it did.
        let operation = operation.map_err(|error| Error::Unknown(error.to_string()))?;
        let said = operation.error.as_deref().unwrap_or("fspec did not say why it failed");
        let Some(outcome) = operation.outcome else {
            let error = match &*operation.state {
                "failed" => refusal(said),
                _ if operation.error.is_some() => refusal(said),
                _ => Error::Unknown("fspec ended without saying what came of it".into()),
            };
            return Err(error.into());
        };
        let is_unpushed = outcome.state == "pending-push" || outcome.commit.is_some() && outcome.pushed == Some(false);
        if is_unpushed {
            job.unpushed();
        }
        job.committed(outcome.commit);
        match &*outcome.state {
            "applied" if !is_unpushed => job.reached(Outcome::Applied),
            "applied" | "pending-push" => job.reached(Outcome::NotPushed),
            "recorded" => job.reached(Outcome::Recorded),
            // A state that is not known here is no success, and its words say more than this could.
            state if state == "failed" || operation.error.is_some() => {
                let lacks = match outcome.code.as_deref().filter(|_| state == "failed") {
                    Some("review") => Some(Lacks::Files),
                    Some("built") => Some(Lacks::Built),
                    _ => None,
                };
                return Err(match (refusal(said), lacks) {
                    (Error::Spec(why), Some(_)) => Refused { error: Error::Unapproved(why), lacks },
                    (error, _) => error.into(),
                });
            }
            _ => {
                let why = "fspec was ended while it changed the machine. The next apply repairs it";
                return Err(Error::Spec(why.into()).into());
            }
        }
        Ok(())
    }

    /// What came of an operation, or how far it is.
    fn result(&self, operation: &str) -> Result<Operation, Error> {
        let mut arguments = self.plain("result");
        arguments.extend([operation.into(), "--json".into()]);
        let said = self.ask(&arguments)?;
        let line = serde_json::from_str::<Line>(said.trim()).ok().filter(|line| line.v == 1).and_then(|line| line.op);
        line.ok_or_else(|| Error::failed("fspec", "it ended without saying what came of it"))
    }
}

/// How long an operation has said nothing new.
struct Quiet {
    limit: Duration,
    since: Instant,
    last: Option<Operation>,
}

impl Quiet {
    fn new(limit: Duration) -> Self {
        Self { limit, since: Instant::now(), last: None }
    }

    /// The stream and `fspec app result` say the same in different words, so it is what they say that counts. What comes
    /// when the wait is over does not begin it again.
    fn hears(&mut self, said: &Operation) {
        if !self.is_over() && self.last.as_ref() != Some(said) {
            self.since = Instant::now();
            self.last = Some(said.clone());
        }
    }

    fn left(&self) -> Duration {
        self.limit.saturating_sub(self.since.elapsed())
    }

    fn is_over(&self) -> bool {
        self.left().is_zero()
    }
}

/// Whether the launcher of an operation says that it does not know what became of it. Without a stream the operation does its
/// work all the same.
fn is_unheard(said: &str) -> bool {
    let is_silent = said.contains("ended before it published on the operation stream")
        && (said.contains("no activity stream") || said.contains("exit status: 0") || said.contains("signal: "));
    is_silent || said.contains("did not publish on the operation stream")
}

/// Connects to where an operation says what it does, or fails with [`ErrorKind::WouldBlock`] where that would have to wait.
fn connect(socket: &Path) -> io::Result<UnixStream> {
    let flags = SocketFlags::CLOEXEC | SocketFlags::NONBLOCK;
    let stream = net::socket_with(AddressFamily::UNIX, SocketType::STREAM, flags, None)?;
    net::connect(&stream, &SocketAddrUnix::new(socket)?)?;
    let stream = UnixStream::from(stream);
    stream.set_nonblocking(false)?;
    Ok(stream)
}

/// The next line, however slowly it comes, or none once the stream or the wait is over.
fn next_line(stream: &mut BufReader<UnixStream>, quiet: &Quiet) -> Option<String> {
    let mut line = Vec::new();
    while !quiet.is_over() {
        stream.get_ref().set_read_timeout(Some(quiet.left().max(Duration::from_millis(1)))).ok()?;
        let some = match stream.fill_buf() {
            Ok(some) => some,
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(_) => return None,
        };
        let end = some.iter().position(|byte| *byte == b'\n');
        let taken = end.map_or(some.len(), |at| at + 1);
        line.extend_from_slice(&some[..taken]);
        stream.consume(taken);
        if end.is_some() || taken == 0 {
            return (!line.is_empty()).then(|| String::from_utf8_lossy(&line).into_owned());
        }
    }
    None
}

/// Reads what an operation says until it closes or says nothing new for too long, and returns its last word if it has had it.
fn follow(job: &Job, stream: UnixStream, quiet: &mut Quiet, mut told: impl FnMut(&Operation)) -> Option<Operation> {
    let mut stoppable = None;
    let mut stream = BufReader::new(stream);
    while let Some(line) = next_line(&mut stream, quiet) {
        // A line that was cut off, or of a protocol to come.
        let Some(line) = serde_json::from_str::<Line>(&line).ok().filter(|line| line.v == 1) else { continue };
        let Some(operation) = line.op else { continue };
        if operation.state != "running" {
            return Some(operation);
        }
        quiet.hears(&operation);
        if stoppable.is_none() {
            // It began a session of its own, so its number is that of all that it starts. It ignores this once it can not be
            // ended any more, and then its outcome says what it did.
            let group = Pid::from_raw(operation.pid).filter(|pid| pid.as_raw_nonzero().get() > 1);
            stoppable = group.map(|group| {
                job.on_cancel(move || {
                    let _ = kill_process_group(group, Signal::TERM);
                })
            });
        }
        told(&operation);
    }
    None
}

/// What a phase is here.
fn phase(operation: &Operation, removes: bool) -> Phase {
    let changes = if removes { Phase::Removing } else { Phase::Installing };
    match &*operation.phase {
        "queued" => Phase::Waiting,
        "resolving" | "evaluating" | "planning" => Phase::Preparing,
        "preparing" => Phase::Downloading,
        // Without a scope it is the commit that is written.
        "committing" if operation.scope.is_none() => Phase::Recording,
        "pushing" => Phase::Recording,
        _ => changes,
    }
}

/// The offer that an id of FormalSpec is. It also finds programs of npm, crates.io and GitHub, which are no sources of a
/// machine.
fn offer_of(id: &str, arch: &str) -> Option<OfferId> {
    let (source, reference) = id.split_once(':')?;
    let named = |source| is_name(reference).then(|| OfferId { source, reference: reference.into() });
    match source {
        "pacman" => named(SourceId::Distro),
        "aur" => named(SourceId::Aur),
        "flatpak" => {
            let (remote, app) = reference.split_once(':').unwrap_or(("flathub", reference));
            let whole = if app.contains('/') { format!("app/{app}") } else { format!("app/{app}/{arch}/stable") };
            let source = SourceId::Flatpak(RemoteId::new(remote, Reach::Machine));
            (is_word(remote) && is_whole(&whole)).then_some(OfferId { source, reference: whole })
        }
        _ => None,
    }
}

/// Whether this can be a file of a spec, named from its folder on.
fn is_spec_file(file: &str) -> bool {
    file.ends_with(".star")
        && !file.starts_with('-')
        && !file.chars().any(char::is_control)
        && Path::new(file).components().all(|it| matches!(it, Component::Normal(_)))
}

fn listing(hit: Hit, arch: &str) -> Option<Listing> {
    let id = offer_of(&hit.id, arch).filter(|_| hit.installable)?;
    let is_package = !matches!(id.source, SourceId::Flatpak(_));
    let source_name = match &id.source {
        SourceId::Distro => "Packages".to_owned(),
        SourceId::Aur => "AUR".to_owned(),
        SourceId::Flatpak(remote) if remote.name == "flathub" => "Flathub".to_owned(),
        SourceId::Flatpak(remote) => remote.name.clone(),
    };
    let app = App {
        id: AppId(if is_package { format!("package:{}", id.reference) } else { id.name().to_owned() }),
        kind: if is_package { Kind::Package } else { Kind::Desktop },
        name: hit.name,
        summary: hit.description.unwrap_or_default(),
        icon: hit.icon.map(Icon::File),
        offers: vec![Offer {
            source_name,
            installation: None,
            id,
            repository: None,
            version: hit.version,
            download_size: None,
            installed_size: None,
            installed: None,
            aur: None,
            verified: false,
        }],
        ..App::default()
    };
    Some(Listing { app, aliases: Vec::new() })
}

/// Whether it was asked for something that it does not know. A program that it runs can say the same of its own arguments, but
/// not before anything else, with how to use fspec behind it and with this code.
fn knows_no_such_thing(said: &program::Answer) -> bool {
    let begins = ["error: unrecognized subcommand '", "error: unexpected argument '"];
    said.code == Some(2)
        && begins.iter().any(|it| said.stderr.trim_start().starts_with(it))
        && said.stderr.lines().any(|line| line.starts_with("Usage: fspec"))
}

fn in_its_words(error: Error) -> Error {
    match error {
        Error::Failed { said, .. } => refusal(&said),
        error => error,
    }
}

/// What it says when it does not do it.
fn refusal(said: &str) -> Error {
    if said.contains("authorisation cancelled") || said.contains("not authorised to change system software") {
        return Error::Denied;
    }
    if said.contains("unable to lock database") {
        return Error::Busy;
    }
    // The mirror has only the newest of a package. fspec looks at the file itself, and pacman when it fetches it.
    let is_gone = |line: &str| {
        line.contains("failed retrieving file") && line.contains("404")
            || line.contains(".pkg.tar.") && line.contains("HTTP 404")
    };
    if said.lines().any(is_gone) {
        return Error::Stale;
    }
    // A server that answers with an error is not this: then the machine is online, and its words say more.
    let no_network = ["failed to lookup address", "Could not resolve host", "Network is unreachable"];
    if let Some(line) = said.lines().find(|line| no_network.iter().any(|it| line.contains(it))) {
        return Error::Offline(crate::web::hosts_only(line.trim_start_matches("Error: ")));
    }
    let said = said.trim();
    // An error in the spec shows the line that it is about, and only its first words say what is wrong with it.
    if let Some((what, place)) = said.split_once("\n --> ") {
        let what = what.rsplit_once("rror: ").map_or(what, |(_, what)| what);
        return Error::Spec(format!("{what} ({})", place.lines().next().unwrap_or_default()));
    }
    Error::Spec(tail(said.strip_prefix("Error: ").or_else(|| said.strip_prefix("error: ")).unwrap_or(said)))
}

impl Engine for FormalSpec {
    fn kind(&self) -> EngineKind {
        EngineKind::FormalSpec
    }

    fn tells_what_it_changes(&self) -> bool {
        true
    }

    fn is_at_work(&self) -> bool {
        let is_ours = |line: Vec<u8>| {
            let words: Vec<_> = line.split(|byte| *byte == 0).collect();
            let spec = self.spec.as_os_str().as_encoded_bytes();
            words.iter().take(2).any(|word| word.ends_with(b"/fspec") || *word == b"fspec")
                && words.windows(2).any(|pair| pair == [b"--spec".as_slice(), spec])
                // Only one that was detached is told its number.
                && words.contains(&b"--op".as_slice())
        };
        let processes = fs::read_dir("/proc").into_iter().flatten().flatten();
        processes.filter_map(|process| fs::read(process.path().join("cmdline")).ok()).any(is_ours)
    }

    fn list(&self) -> Option<String> {
        // Which list `Automatic` means can change with the spec, and fspec looks at that itself when it undoes a commit.
        Some(format!("{} {:?}", self.file.as_deref().unwrap_or("apps.star"), self.list))
    }

    fn ready(&self) -> Result<(), Error> {
        self.new_enough(true)
    }

    fn refusal(&self, offer: &OfferId) -> Option<Error> {
        self.id(offer).and_then(|_| self.new_enough(false)).err()
    }

    fn scope(&self, offer: &OfferId) -> Result<Scope, Error> {
        self.id(offer)?;
        let said = self.asked_where(None)?;
        if !said.exists || said.loaded == Some(false) {
            let why = said.reason.unwrap_or_else(|| format!("the spec does not load {}", said.file));
            return Err(Error::Spec(why));
        }
        let list = match said.reach()? {
            Reach::Machine => StoreList::Machine,
            Reach::User => StoreList::User,
        };
        // Whose list it is says who decides on the app. The package managers that it is for here have one place for all.
        Ok(Scope { reach: Reach::Machine, entry: Some(SpecEntry { file: said.file, list, key: said.list }) })
    }

    fn update_refusals(&self, offers: &[OfferId]) -> Vec<(OfferId, Error)> {
        if let Err(error) = self.new_enough(false) {
            return offers.iter().map(|offer| (offer.clone(), error.clone())).collect();
        }
        let single: Vec<_> = offers.iter().filter(|offer| offer.source != SourceId::Distro).cloned().collect();
        let listed = self.listed(&single);
        single.into_iter().zip(listed).filter_map(|(offer, id)| Some((offer, id.err()?))).collect()
    }

    fn removal(&self, offer: &Offer) -> Result<Removal, Error> {
        self.owners(std::slice::from_ref(&offer.id)).pop().unwrap_or(Ok((Removal::Unmanaged, None))).map(|it| it.0)
    }

    fn place(&self, file: Option<&str>) -> Result<Place, Error> {
        if let Some(file) = file.filter(|file| !is_spec_file(file)) {
            return Err(Error::Unsupported(format!("{file} can not be a file of the spec")));
        }
        let said = self.asked_where(file)?;
        Ok(Place { reach: said.reach()?, exists: said.exists })
    }

    fn init(&self, file: &str) -> Result<(), Error> {
        if !is_spec_file(file) {
            return Err(Error::Unsupported(format!("{file} can not be a file of the spec")));
        }
        let mut arguments = self.plain("init");
        arguments.extend(["--file".into(), file.into()]);
        self.ask(&arguments).map(drop)
    }

    fn find(&self, query: &str) -> Result<Vec<Listing>, Error> {
        self.new_enough(false)?;
        let spec = self.spec.to_string_lossy();
        // Offline leaves out the catalogs of programs that are no source here. What is typed can begin with a dash.
        let arguments =
            ["--spec", &spec, "search", "--json", "--offline", "--limit", FOUND, "--", query].map(str::to_owned);
        let said = self.answer(None, &arguments, self.environment.patience)?;
        let hits = said.lines().filter_map(|line| serde_json::from_str::<Hit>(line).ok());
        Ok(hits.filter_map(|hit| listing(hit, &self.environment.arch)).collect())
    }

    fn install(&self, job: &Job, offer: &Offer) -> Result<(), Error> {
        let id = self.id(&offer.id)?;
        self.bring(job, &offer.id, "install", id)
    }

    fn remove(&self, job: &Job, offer: &Offer) -> Result<(), Error> {
        let mut arguments = self.arguments("uninstall");
        let listed = self.listed(std::slice::from_ref(&offer.id)).pop();
        arguments.push(listed.unwrap_or_else(|| Err(Error::NotFound(offer.id.name().to_owned())))?);
        Ok(self.change(job, Some(&offer.id), arguments, true)?)
    }

    fn undo(&self, job: &Job, offer: &Offer, record: &Record) -> Result<(), Error> {
        let commit = record.commit.as_ref();
        let commit =
            commit.filter(|it| (7..=64).contains(&it.len()) && it.bytes().all(|byte| byte.is_ascii_hexdigit()));
        let no = || Error::Unsupported(format!("{} can not be undone: its commit is not known", offer.id.name()));
        let mut arguments = self.arguments("undo");
        arguments.extend(["--commit".into(), commit.ok_or_else(no)?.clone()]);
        Ok(self.change(job, Some(&offer.id), arguments, record.went().next().is_none())?)
    }

    fn update(&self, job: &Job, offers: &[Offer]) -> Result<(), Error> {
        let ids = offers.iter().map(|offer| offer.id.clone());
        let (distro, others): (Vec<_>, Vec<_>) = ids.partition(|id| id.source == SourceId::Distro);
        // Looked at before anything changes. What the spec does not have is told of after the rest was updated.
        let listed = self.listed(&others);
        if !distro.is_empty() {
            job.moves_lists();
            // It refuses to update a single one of them, as that would leave the others old.
            self.change(job, None, self.plain("upgrade"), false)?;
            job.changed();
        }
        let mut refused = Ok(());
        for (offer, id) in others.iter().zip(listed) {
            job.check()?;
            let id = match id {
                Ok(id) => id,
                Err(error) => {
                    refused = refused.and(Err(error));
                    continue;
                }
            };
            self.bring(job, offer, "update", id)?;
            job.changed();
        }
        refused
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_commit_is_told_apart_from_the_changes_of_the_machine() {
        let of = |name: &str, scope: Option<&str>| {
            let scope = scope.map(str::to_owned);
            phase(&Operation { phase: name.into(), scope, ..Operation::default() }, false)
        };
        assert_eq!(of("resolving", None), Phase::Preparing);
        assert_eq!(of("committing", None), Phase::Recording);
        assert_eq!(of("preparing", Some("system")), Phase::Downloading);
        assert_eq!(of("committing", Some("system")), Phase::Installing);
        assert_eq!(of("something new", None), Phase::Installing);
    }

    #[test]
    fn an_id_of_fspec_says_the_remote_the_architecture_and_the_branch() {
        let of = |id: &str| offer_of(id, "x86_64").map(|it| it.to_string());
        assert_eq!(of("pacman:btop").as_deref(), Some("distro:btop"));
        assert_eq!(of("aur:yay").as_deref(), Some("aur:yay"));
        assert_eq!(of("flatpak:org.a.B").as_deref(), Some("flatpak-system/flathub:app/org.a.B/x86_64/stable"));
        assert_eq!(
            of("flatpak:org.a.B/x86_64/beta").as_deref(),
            Some("flatpak-system/flathub:app/org.a.B/x86_64/beta")
        );
        let other = of("flatpak:fedora:org.a.B/aarch64/stable");
        assert_eq!(other.as_deref(), Some("flatpak-system/fedora:app/org.a.B/aarch64/stable"));
        for none in ["npm:x", "pacman:-Rdd", "flatpak:a:b:c", "flatpak:../x", "btop"] {
            assert_eq!(of(none), None, "{none}");
        }
    }

    #[test]
    fn an_error_in_the_spec_says_what_and_where() {
        let said = "Error: error: Variable `module` not found\n --> //more.star:1:8\n  |\n1 | more = module()\n  |\n";
        assert_eq!(refusal(said), Error::Spec("Variable `module` not found (//more.star:1:8)".into()));
        assert_eq!(refusal("Error: the spec has no host desk\n"), Error::Spec("the spec has no host desk".into()));
        for gone in [
            "Error: resolving a (pacman:a): GET https://b/extra/os/x86_64/a-1-1-x86_64.pkg.tar.zst: HTTP 404",
            "Error: x\nerror: failed retrieving file 'a.pkg.tar.zst' from b : The requested URL returned error: 404",
        ] {
            assert_eq!(refusal(gone), Error::Stale);
        }
        let aur = "Error: GET https://aur.archlinux.org/cgit/aur.git/snapshot/a.tar.gz: HTTP 404";
        assert!(matches!(refusal(aur), Error::Spec(_)), "that is no matter of lists");
        let offline = "Error: resolving sl (pacman:sl): GET https://me:word@b.example/sl-5.05-6-x86_64.pkg.tar.zst: io: failed to lookup address information: Temporary failure in name resolution";
        let shown = "resolving sl (pacman:sl): GET b.example: io: failed to lookup";
        assert!(matches!(refusal(offline), Error::Offline(why) if why.starts_with(shown)));
    }

    #[test]
    fn a_file_of_the_spec_stays_in_it() {
        assert!(is_spec_file("apps.star") && is_spec_file("hosts/desk/apps.star"));
        for wrong in ["", "apps", "/etc/apps.star", "../apps.star", "a/../../b.star", "--x.star", "a\n.star"] {
            assert!(!is_spec_file(wrong), "{wrong:?}");
        }
    }
}
